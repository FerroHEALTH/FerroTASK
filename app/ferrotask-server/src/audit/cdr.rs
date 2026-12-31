// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR port and the change feed with an access record for every call
//! that reaches patient data (`docs/architecture.md` sections 9.1 and 11.5).
//!
//! [`Recorded`] wraps a port and reserves the record's place before each
//! such call: an EHR resolution, an EHR read, a stored query, a composition
//! read, a commit and a change feed read. A call whose record has no place
//! is refused with [`CdrError::Unrecorded`] and never reaches the CDR. A
//! read whose record cannot then be stored withholds its answer with the
//! same error; a commit's answer stands, since the CDR holds it, and the
//! loss is logged. The registration of a stored query, a template fetch and
//! a feed acknowledgement reach no patient data and record nothing. The
//! record names the EHR ids and the model ids of what the call reached,
//! never a value, a query parameter or a body. No specification governs
//! this: our own design.

use std::collections::BTreeSet;
use std::sync::Arc;

use ehds_logging::classify::{Basis, Evidence, ResourceKind, RootObject, Unreadable};
use ehds_logging::record::{
    Accessor, Action, Correlation, DataSubject, EhrAt, Outcome, PatientIdentifier, PatientLookup,
    Population, PopulationReason,
};
use ferrotask_cdr::adapter::{ItsRestCdr, Location};
use ferrotask_cdr::error::{CdrError, Operation};
use ferrotask_cdr::existence::ExistenceAnswer;
use ferrotask_engine::cdr::{
    CdrPort, Commit, CompositionVersion, ContributionUid, EhrId, QueryRequest, Rows, StoredQuery,
    StoredVersion, Subject, Template, TemplateId, VersionAt, VersionContent, VersionUid,
};
use ferrotask_engine::change::{ChangeFeed, FeedDomain, FeedRead};
use openehr_rm::v1_2::composition::composition::Composition;
use secrecy::SecretString;
use serde_json::value::RawValue;

use crate::audit::{Access, AccessLog, Place, failed};

/// What every recorded call of one identity names: the log, who acts and
/// the CDR the data come from. Cheap to clone.
#[derive(Clone)]
pub struct Recorder {
    log: AccessLog,
    accessor: Accessor,
    origin: Arc<dyn Location>,
    correlation: Option<Correlation>,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder").finish_non_exhaustive()
    }
}

impl Recorder {
    /// Returns the recorder of calls `accessor` makes to the CDR `origin`
    /// names, each recorded in `log`.
    pub fn new(log: AccessLog, accessor: Accessor, origin: impl Location + 'static) -> Self {
        Self {
            log,
            accessor,
            origin: Arc::new(origin),
            correlation: None,
        }
    }

    /// Returns this recorder with every record naming `correlation`, the
    /// identifier the caller correlates its call by, such as a CDS Hooks
    /// `hookInstance` (`docs/architecture.md` section 11.5).
    #[must_use]
    pub fn with_correlation(mut self, correlation: Correlation) -> Self {
        self.correlation = Some(correlation);
        self
    }

    /// Returns `port` with each of its calls recorded.
    pub fn wrap<P>(&self, port: P) -> Recorded<P> {
        Recorded {
            port,
            recorder: self.clone(),
        }
    }
}

impl Recorder {
    /// Asks the existence check of `cdr` about `ids`, recorded as one query
    /// naming each EHR id (`docs/architecture.md` section 8.5).
    ///
    /// # Errors
    ///
    /// Returns the check's [`CdrError`], or [`CdrError::Unrecorded`] when
    /// its record has no place or cannot be stored.
    pub async fn ehr_existence(
        &self,
        cdr: &ItsRestCdr,
        ids: &[EhrId],
    ) -> Result<ExistenceAnswer, CdrError> {
        let recorded = self.wrap(cdr);
        let place = recorded.reserve(Operation::EhrExistence).await?;
        let ended = cdr.ehr_existence(ids).await;
        let delivered = match &ended {
            Ok(ExistenceAnswer::Answered(answers)) => Some(answers.len()),
            _ => None,
        };
        let call = Call {
            operation: Operation::EhrExistence,
            action: Action::Query,
            name: "ehr_existence",
            subject: DataSubject {
                ehrs: recorded.ehrs(ids),
                ..DataSubject::default()
            },
            resource: None,
            stored_query: None,
        };
        recorded
            .read_recorded(
                place,
                call,
                ended,
                Evidence::resource(ResourceKind::Ehr),
                delivered,
            )
            .await
    }
}

/// A port whose every call that reaches patient data is recorded.
#[derive(Clone)]
pub struct Recorded<P> {
    port: P,
    recorder: Recorder,
}

impl<P> std::fmt::Debug for Recorded<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorded").finish_non_exhaustive()
    }
}

/// What one call reached, before its outcome is known.
struct Call {
    operation: Operation,
    action: Action,
    name: &'static str,
    subject: DataSubject,
    resource: Option<String>,
    stored_query: Option<String>,
}

impl<P> Recorded<P> {
    /// Returns the port inside.
    pub const fn inner(&self) -> &P {
        &self.port
    }

    /// Returns the recorder of this port's calls.
    pub const fn recorder(&self) -> &Recorder {
        &self.recorder
    }

    /// Returns the CDR's base URL, the origin of every record.
    fn origin(&self) -> Option<String> {
        self.recorder.origin.base_url().map(String::from)
    }

    /// Returns `ehrs` as the record's EHR list at this port's CDR.
    fn ehrs<'a>(&self, ehrs: impl IntoIterator<Item = &'a EhrId>) -> Vec<EhrAt> {
        let endpoint = self.origin().unwrap_or_default();
        ehrs.into_iter()
            .map(EhrId::as_str)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|ehr| EhrAt {
                endpoint: endpoint.clone(),
                ehr_id: ehr.to_owned(),
                // NOTE: docs/architecture.md section 11.5; FerroTASK holds no identity service,
                // so the record names the EHR id the CDR resolves to the person.
                patient: PatientLookup::Unsupported,
            })
            .collect()
    }

    /// Reserves the place of `call`'s record before the call is made.
    async fn reserve(&self, operation: Operation) -> Result<Place, CdrError> {
        self.recorder
            .log
            .reserve()
            .await
            .map_err(|error| CdrError::Unrecorded {
                operation,
                source: Box::new(error),
            })
    }

    /// Stores the record of `call`, which ended as `ended` showing
    /// `evidence` and delivering `delivered`.
    async fn store<T>(
        &self,
        place: Place,
        call: Call,
        ended: &Result<T, CdrError>,
        evidence: Evidence,
        delivered: Option<usize>,
    ) -> Result<(), CdrError> {
        let (outcome, description, request_id) = match ended {
            Ok(_) => (Outcome::Success, None, None),
            Err(error) => (
                failed(error.status()),
                Some(error.to_string()),
                error.request_id().map(|id| id.as_str().to_owned()),
            ),
        };
        let access = Access {
            accessor: self.recorder.accessor.clone(),
            action: call.action,
            operation: call.name,
            outcome,
            description,
            subject: call.subject,
            evidence,
            delivered,
            origin: self.origin(),
            resource: call.resource,
            stored_query: call.stored_query,
            request_id,
            correlation: self.recorder.correlation.clone(),
        };
        place
            .store(access)
            .await
            .map_err(|error| CdrError::Unrecorded {
                operation: call.operation,
                source: Box::new(error),
            })
    }

    /// Stores the record of a read `call` that ended as `ended`, and
    /// withholds its answer when the record cannot be stored.
    async fn read_recorded<T>(
        &self,
        place: Place,
        call: Call,
        ended: Result<T, CdrError>,
        evidence: Evidence,
        delivered: Option<usize>,
    ) -> Result<T, CdrError> {
        self.store(place, call, &ended, evidence, delivered).await?;
        ended
    }
}

/// Returns the root object `composition` is, by its model ids.
fn root(composition: &Composition, version: Option<&str>) -> RootObject {
    let details = composition.archetype_details.as_ref();
    RootObject {
        template_id: details
            .and_then(|details| details.template_id.as_ref())
            .map(|id| id.value.clone()),
        archetype_id: details.map(|details| details.archetype_id.value.clone()),
        version_uid: version.map(str::to_owned),
        kind: None,
    }
}

/// The model ids of a composition's root, read from its canonical JSON.
#[derive(serde::Deserialize)]
struct Head {
    archetype_details: Option<HeadDetails>,
}

/// A composition root's `ARCHETYPED`.
#[derive(serde::Deserialize)]
struct HeadDetails {
    archetype_id: HeadId,
    template_id: Option<HeadId>,
}

/// An id's `value`.
#[derive(serde::Deserialize)]
struct HeadId {
    value: String,
}

/// Returns the root object the canonical JSON `composition` is, by its
/// model ids, read without building the composition.
fn written(composition: &RawValue) -> RootObject {
    // NOTE: the commit carries the CDR's body as it was stored (#891); a root that does not read is recorded with no ids.
    let details = serde_json::from_str::<Head>(composition.get())
        .ok()
        .and_then(|head| head.archetype_details);
    RootObject {
        template_id: details
            .as_ref()
            .and_then(|details| details.template_id.as_ref())
            .map(|id| id.value.clone()),
        archetype_id: details.map(|details| details.archetype_id.value),
        version_uid: None,
        kind: None,
    }
}

/// Returns the record's subject of a query `request`: its EHR, or for a
/// query over many EHRs the population its rows name none of.
fn query_subject<P>(port: &Recorded<P>, request: &QueryRequest) -> DataSubject {
    match &request.ehr {
        Some(ehr) => DataSubject {
            ehrs: port.ehrs([ehr]),
            ..DataSubject::default()
        },
        None => DataSubject {
            population: Some(Population {
                // NOTE: Regulation (EU) 2025/327 Art 9(1); FerroTASK's population queries
                // project no row's EHR for the record, so the record states the scope.
                reason: PopulationReason::NotProjected,
                ehrs: None,
                limit: 0,
                templates: BTreeSet::new(),
                archetypes: BTreeSet::new(),
            }),
            ..DataSubject::default()
        },
    }
}

impl<P> CdrPort for Recorded<P>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    type Error = CdrError;

    async fn ehr_of(&self, subject: &Subject) -> Result<Option<EhrId>, CdrError> {
        let place = self.reserve(Operation::ResolveEhr).await?;
        let ended = self.port.ehr_of(subject).await;
        let found: Vec<&EhrId> = ended
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .into_iter()
            .collect();
        let call = Call {
            operation: Operation::ResolveEhr,
            action: Action::Read,
            name: "ehr_get_by_subject",
            subject: DataSubject {
                patient: Some(PatientIdentifier {
                    namespace: Some(subject.namespace().to_owned()),
                    value: SecretString::from(subject.id().to_owned()),
                }),
                ehrs: self.ehrs(found.iter().copied()),
                population: None,
            },
            resource: None,
            stored_query: None,
        };
        let delivered = Some(found.len());
        self.read_recorded(
            place,
            call,
            ended,
            Evidence::resource(ResourceKind::Ehr),
            delivered,
        )
        .await
    }

    async fn reads_ehr(&self, ehr: &EhrId) -> Result<bool, CdrError> {
        let place = self.reserve(Operation::ReadEhr).await?;
        let ended = self.port.reads_ehr(ehr).await;
        let delivered = ended.as_ref().ok().map(|read| usize::from(*read));
        let call = Call {
            operation: Operation::ReadEhr,
            action: Action::Read,
            name: "ehr_get",
            subject: DataSubject {
                ehrs: self.ehrs([ehr]),
                ..DataSubject::default()
            },
            resource: None,
            stored_query: None,
        };
        self.read_recorded(
            place,
            call,
            ended,
            Evidence::resource(ResourceKind::Ehr),
            delivered,
        )
        .await
    }

    async fn register_query(&self, query: &StoredQuery) -> Result<(), CdrError> {
        self.port.register_query(query).await
    }

    async fn query(&self, request: &QueryRequest) -> Result<Rows, CdrError> {
        let place = self.reserve(Operation::StoredQuery).await?;
        let ended = self.port.query(request).await;
        let delivered = ended.as_ref().ok().map(|rows| rows.rows.len());
        let call = Call {
            operation: Operation::StoredQuery,
            action: Action::Query,
            name: "query_execute_stored",
            subject: query_subject(self, request),
            resource: None,
            stored_query: Some(format!(
                "{}/{}",
                request.query.name(),
                request.query.version()
            )),
        };
        // NOTE: ehds-logging Unreadable::Operation; a stored query's rows are no root
        // objects FerroTASK reads for their ids, so the record says so.
        let evidence = Evidence::unreadable(Unreadable::Operation);
        self.read_recorded(place, call, ended, evidence, delivered)
            .await
    }

    async fn composition(
        &self,
        ehr: &EhrId,
        version: &VersionUid,
    ) -> Result<Option<CompositionVersion>, CdrError> {
        let place = self.reserve(Operation::ReadComposition).await?;
        let ended = self.port.composition(ehr, version).await;
        let evidence = match &ended {
            Ok(Some(read)) => Evidence::reached(
                Basis::Returned,
                vec![root(read.composition(), Some(version.as_str()))],
            ),
            _ => Evidence::unreadable(Unreadable::NoObject),
        };
        let delivered = ended.as_ref().ok().map(|read| usize::from(read.is_some()));
        let call = Call {
            operation: Operation::ReadComposition,
            action: Action::Read,
            name: "composition_get_by_version_uid",
            subject: DataSubject {
                ehrs: self.ehrs([ehr]),
                ..DataSubject::default()
            },
            resource: Some(version.as_str().to_owned()),
            stored_query: None,
        };
        self.read_recorded(place, call, ended, evidence, delivered)
            .await
    }

    async fn version(
        &self,
        ehr: &EhrId,
        at: &VersionAt,
    ) -> Result<Option<StoredVersion>, CdrError> {
        let place = self.reserve(Operation::ReadVersion).await?;
        let ended = self.port.version(ehr, at).await;
        let found = ended.as_ref().ok().and_then(Option::as_ref);
        let read = found.and_then(|found| {
            let held = match &found.content {
                VersionContent::Composition(read) => root(read.composition(), None),
                VersionContent::Partial(raw) => written(raw),
                VersionContent::Nothing => return None,
            };
            Some(RootObject {
                version_uid: Some(found.uid.as_str().to_owned()),
                ..held
            })
        });
        let delivered = ended.as_ref().ok().map(|_| usize::from(read.is_some()));
        let (name, asked) = match at {
            VersionAt::Uid(version) => {
                ("versioned_composition_version_get_by_id", version.as_str())
            }
            VersionAt::LatestOf(version) => (
                "versioned_composition_version_get_at_time",
                version.object(),
            ),
        };
        let evidence = match read {
            Some(held) => Evidence::reached(Basis::Returned, vec![held]),
            None => Evidence::unreadable(Unreadable::NoObject),
        };
        let call = Call {
            operation: Operation::ReadVersion,
            action: Action::Read,
            name,
            subject: DataSubject {
                ehrs: self.ehrs([ehr]),
                ..DataSubject::default()
            },
            resource: Some(found.map_or(asked, |found| found.uid.as_str()).to_owned()),
            stored_query: None,
        };
        self.read_recorded(place, call, ended, evidence, delivered)
            .await
    }

    async fn template(&self, id: &TemplateId) -> Result<Template, CdrError> {
        self.port.template(id).await
    }

    async fn commit(&self, ehr: &EhrId, commit: &Commit) -> Result<ContributionUid, CdrError> {
        let place = self.reserve(Operation::Commit).await?;
        let ended = self.port.commit(ehr, commit).await;
        let written = commit
            .compositions
            .iter()
            .map(|composition| written(composition))
            .collect();
        let call = Call {
            operation: Operation::Commit,
            action: Action::Create,
            name: "contribution_create",
            subject: DataSubject {
                ehrs: self.ehrs([ehr]),
                ..DataSubject::default()
            },
            resource: ended
                .as_ref()
                .ok()
                .map(|contribution| contribution.as_str().to_owned()),
            stored_query: None,
        };
        let delivered = Some(commit.compositions.len());
        let evidence = Evidence::reached(Basis::Written, written);
        if let Err(error) = self.store(place, call, &ended, evidence, delivered).await {
            // NOTE: Regulation (EU) 2025/327 Annex II 3.2; the CDR holds the commit, so its
            // answer stands and the lost record is logged for the operator.
            tracing::error!(error = %error, "the access record of a commit could not be stored");
        }
        ended
    }
}

impl<F> ChangeFeed for Recorded<F>
where
    F: ChangeFeed<Error = CdrError> + Sync,
{
    type Error = CdrError;

    async fn read(
        &self,
        domain: FeedDomain,
        after: Option<u64>,
        limit: u32,
    ) -> Result<FeedRead, CdrError> {
        let place = self.reserve(Operation::FeedRead).await?;
        let ended = self.port.read(domain, after, limit).await;
        let events = match &ended {
            Ok(FeedRead::Page(events)) => events.as_slice(),
            _ => &[],
        };
        let objects: Vec<RootObject> = events
            .iter()
            .flat_map(|event| &event.versions)
            .filter(|version| version.template_id.is_some())
            .map(|version| RootObject {
                template_id: version.template_id.clone(),
                archetype_id: None,
                version_uid: None,
                kind: None,
            })
            .collect();
        let evidence = if objects.is_empty() {
            Evidence::unreadable(Unreadable::NoObject)
        } else {
            Evidence::reached(Basis::Returned, objects)
        };
        let call = Call {
            operation: Operation::FeedRead,
            action: Action::Query,
            name: "outbox_read",
            subject: DataSubject {
                ehrs: self.ehrs(events.iter().filter_map(|event| event.ehr_id.as_ref())),
                ..DataSubject::default()
            },
            resource: None,
            stored_query: None,
        };
        let delivered = Some(events.len());
        self.read_recorded(place, call, ended, evidence, delivered)
            .await
    }

    async fn acknowledge(&self, domain: FeedDomain, last_seq: u64) -> Result<(), CdrError> {
        self.port.acknowledge(domain, last_seq).await
    }
}
