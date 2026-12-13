// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's commit points, from intent to outcome
//! (`docs/architecture.md` section 9.4).
//!
//! [`intend`] builds a composition through its commit template, stamped
//! with the key, and writes the intent before any CDR call. [`Committer`]
//! claims the points in `intent` by lease in a short transaction, and for
//! each, side by side and with no transaction open, asks the CDR for the
//! key, adopts a composition the CDR holds or writes once; it then records
//! the outcome, or the failed attempt with the CDR status, the refusal
//! class and the request id, in a transaction of the point's own that holds
//! the lease. A process killed during an attempt leaves the point to the
//! next claim once its lease ends, and that claim asks the CDR for the key
//! before it writes. Every engine commit runs under the
//! service identity (section 9.5). No specification governs this: our own
//! design.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::Duration;

use ferrohealth_smart::client::ClientCredentials;
use ferrohealth_smart::scope::{ScopeError, ScopeSet};
use ferrotask_cdr::adapter::{Config as CdrConfig, ItsRestCdr};
use ferrotask_cdr::credentials::ServiceToken;
use tokio::sync::watch;

use crate::audit::AccessLog;
use crate::audit::cdr::{Recorded, Recorder};
use crate::config::credentials::{CredentialsSettings, PrivacyCdr};
use crate::declaration::CdrDeclaration;
use crate::journal::Lane;
use crate::settings::rights::{Person, Role};
use crate::settings::snapshot::SettingsCache;

use ferrotask_cdr::commit::compose::{CommitTemplate, ComposeError, FlatDocument, Origin};
use ferrotask_cdr::commit::key::{CommitKey, KeyError};
use ferrotask_cdr::commit::point::{self, Attempt, AttemptError, Outcome};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::automation::class::A2bAction;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort, EhrId, EngineAudit, VersionUid};
use ferrotask_store::commit::{
    self as store, Claimed, CommitPointError, Decision, Failure, Lease, NewPoint, Next, Opened,
    PointDecision, State,
};
use ferrotask_store::halt::{HaltError, in_force};
use ferrotask_store::journal::JournalError;
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::store::Store;
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId;
use openehr_cds::draft::cds_3_0::result::unattended_act_record::UnattendedActRecord;
use openehr_rm::v1_2::common::generic::party_identified::{PartyIdentified, PartyIdentifiedData};
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::composition::composition::Composition;
use uuid::Uuid;

/// The most points one pass attempts, so a backlog never starves the tick.
pub const ATTEMPTS_PER_PASS: usize = 64;

/// The points a committer attempts side by side unless told otherwise.
pub const IN_FLIGHT: usize = 8;

/// How long a claim holds a point unless told otherwise: longer than an
/// attempt's CDR calls take, so only a replica that died loses it.
pub const LEASE: Duration = Duration::from_secs(120);

/// A commit point that could not be written or attempted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CommitError {
    /// The composition is refused before the CDR sees it.
    #[error(transparent)]
    Compose(#[from] ComposeError),
    /// The store refused a statement or a sealed value.
    #[error(transparent)]
    Store(#[from] CommitPointError),
    /// A transaction could not begin or commit.
    #[error("a commit point transaction failed")]
    Transaction(#[from] sqlx::Error),
    /// A composition could not be written as canonical JSON or read back.
    #[error("a commit point's composition is no canonical JSON")]
    Json(#[from] serde_json::Error),
    /// A stored commit key does not read.
    #[error("a stored commit key does not read")]
    Key(#[source] KeyError),
    /// The halts in force could not be read.
    #[error(transparent)]
    Halt(#[from] HaltError),
    /// A sealed EHR id is no text.
    #[error("a commit point's EHR id is no text")]
    EhrId,
    /// A committed score's act record could not be completed.
    #[error("a committed score's act record could not be completed")]
    Act(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A committed score's act record could not join its decision record.
    #[error(transparent)]
    Decision(#[from] ferrotask_store::decision::DecisionError),
}

/// An engine commit to make.
#[derive(Clone, Copy)]
pub struct Intent<'a> {
    /// The work plan execution it belongs to.
    pub execution: Uuid,
    /// The content hash of the artefact that generates the commit, whose
    /// halt holds it (section 25.10).
    pub artefact_hash: &'a [u8; 32],
    /// The key every entry carries.
    pub key: &'a CommitKey,
    /// What produced the content.
    pub origin: &'a Origin,
    /// The EHR it goes to.
    pub ehr: &'a EhrId,
    /// The template the composition is built through.
    pub template: &'a CommitTemplate,
    /// The content, as a FLAT document of the template.
    pub flat: &'a FlatDocument,
    /// What the commit's audit description names (section 9.5).
    pub audit: &'a EngineAudit,
}

impl std::fmt::Debug for Intent<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Intent")
            .field("execution", &self.execution)
            .field("key", self.key)
            .finish_non_exhaustive()
    }
}

/// Builds the composition of `intent` at `now`, checks it and writes its
/// intent under `subject`, the EHR's key, and returns the point's id.
///
/// # Errors
///
/// Returns [`CommitError::Compose`] for a composition refused before the
/// CDR sees it, with its path, and [`CommitError`] when the intent cannot
/// be written.
pub async fn intend(
    store: &Store,
    subject: &SubjectKey,
    intent: &Intent<'_>,
    now: Timestamp,
) -> Result<Uuid, CommitError> {
    let composed = Composed::of(intent, now)?;
    let mut tx = store.pool().begin().await?;
    let id = store::record(&mut tx, subject, &composed.point()).await?;
    tx.commit().await?;
    Ok(id)
}

/// An intent's composition, built and checked, ready to be written as its
/// point in a caller's transaction.
#[derive(Clone)]
pub struct Composed {
    owner: Owned,
    artefact_hash: [u8; 32],
    key: String,
    template_id: String,
    ehr_id: String,
    composition: Vec<u8>,
    description: String,
}

impl std::fmt::Debug for Composed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Composed")
            .field("owner", &self.owner)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl Composed {
    /// Builds the composition of `intent` at `now` and checks it.
    ///
    /// # Errors
    ///
    /// Returns [`CommitError::Compose`] for a composition refused before
    /// the CDR sees it, with its path, and [`CommitError::Json`] when it
    /// does not encode.
    pub fn of(intent: &Intent<'_>, now: Timestamp) -> Result<Self, CommitError> {
        let composition = intent
            .template
            .compose(intent.flat, intent.key, intent.origin, now)?;
        Ok(Self {
            owner: Owned::Execution(intent.execution),
            artefact_hash: *intent.artefact_hash,
            key: intent.key.value(),
            template_id: intent.template.template_id().to_owned(),
            ehr_id: intent.ehr.as_str().to_owned(),
            composition: serde_json::to_vec(&composition)?,
            description: intent.audit.description(),
        })
    }

    /// Takes the checked composition of an unattended `score` act, keyed
    /// to its decision record (CDS 3.0.0 draft master03).
    ///
    /// # Errors
    ///
    /// Returns [`CommitError::Json`] when the composition does not encode.
    pub fn scored(scored: &Scored<'_>) -> Result<Self, CommitError> {
        Ok(Self {
            owner: Owned::Decision {
                uid: scored.decision,
                act: scored.act.to_vec(),
            },
            artefact_hash: *scored.artefact_hash,
            key: scored.key.value(),
            template_id: scored.template_id.to_owned(),
            ehr_id: scored.ehr.as_str().to_owned(),
            composition: serde_json::to_vec(scored.composition)?,
            description: scored.audit.description(),
        })
    }

    /// Returns the point to write.
    #[must_use]
    pub fn point(&self) -> NewPoint<'_> {
        NewPoint {
            owner: match &self.owner {
                Owned::Execution(execution) => store::Owner::Execution(*execution),
                Owned::Decision { uid, act } => store::Owner::Decision { uid: *uid, act },
            },
            artefact_hash: &self.artefact_hash,
            key: &self.key,
            template_id: &self.template_id,
            ehr_id: &self.ehr_id,
            composition: &self.composition,
            description: Some(&self.description),
        }
    }
}

/// What an engine commit belongs to, as [`Composed`] holds it.
#[derive(Clone)]
enum Owned {
    Execution(Uuid),
    Decision { uid: Uuid, act: Vec<u8> },
}

impl std::fmt::Debug for Owned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Execution(execution) => f.debug_tuple("Execution").field(execution).finish(),
            Self::Decision { uid, .. } => f
                .debug_struct("Decision")
                .field("uid", uid)
                .finish_non_exhaustive(),
        }
    }
}

/// The checked composition of an unattended `score` act.
pub struct Scored<'a> {
    /// The decision record's `uid`.
    pub decision: Uuid,
    /// The act's `UNATTENDED_ACT_RECORD`, as canonical JSON.
    pub act: &'a [u8],
    /// The module's content hash.
    pub artefact_hash: &'a [u8; 32],
    /// The commit key.
    pub key: &'a CommitKey,
    /// The template id.
    pub template_id: &'a str,
    /// The EHR.
    pub ehr: &'a EhrId,
    /// The composition, built and checked.
    pub composition: &'a Composition,
    /// What the commit's audit description names.
    pub audit: &'a EngineAudit,
}

impl std::fmt::Debug for Scored<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scored")
            .field("decision", &self.decision)
            .field("key", self.key)
            .finish_non_exhaustive()
    }
}

/// What one attempt at a point ended in.
#[derive(Debug)]
pub struct Attempted {
    /// The point.
    pub commit_id: Uuid,
    /// The outcome, or why the attempt failed.
    pub result: Result<Ended, AttemptError>,
}

/// How an attempt that did not fail ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// The CDR holds the composition under the key: adopted or written.
    Commit(Outcome),
    /// A halt holds the point's artefact, and the CDR does not hold its key
    /// or could not be asked: the point is `held` and nothing was written
    /// (section 25.10).
    Held,
}

/// Makes the attempts of the engine's commit points against the CDR under
/// the service identity.
pub struct Committer<P> {
    store: Store,
    cdr: P,
    audit_party: PartyProxy,
    kek: Arc<Kek>,
    backoff: Backoff,
    draw: fn() -> f64,
    registered: AtomicBool,
    authority: Option<crate::priority::Priorities>,
    claimant: String,
    lease: Duration,
    in_flight: usize,
}

impl<P> std::fmt::Debug for Committer<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Committer").finish_non_exhaustive()
    }
}

impl<P: CdrPort<Error = CdrError> + Sync> Committer<P> {
    /// Takes the store, the CDR adapter acting for the service identity,
    /// that identity's OAuth 2.0 `client_id`, the key-encryption key the
    /// points' keys are wrapped under and the backoff a failed attempt waits
    /// by.
    #[must_use]
    pub fn new(store: Store, cdr: P, client_id: &str, kek: Arc<Kek>, backoff: Backoff) -> Self {
        Self {
            store,
            cdr,
            audit_party: service(client_id),
            kek,
            backoff,
            draw: jitter,
            registered: AtomicBool::new(false),
            authority: None,
            claimant: crate::scheduler::claimant(),
            lease: LEASE,
            in_flight: IN_FLIGHT,
        }
    }

    /// Returns this committer attempting up to `in_flight` points side by
    /// side, at least one.
    #[must_use]
    pub fn with_in_flight(mut self, in_flight: usize) -> Self {
        self.in_flight = in_flight.max(1);
        self
    }

    /// Returns this committer claiming each point for `lease`, the longest
    /// a replica that dies mid-attempt keeps the point from the others.
    #[must_use]
    pub fn with_lease(mut self, lease: Duration) -> Self {
        self.lease = lease;
        self
    }

    /// Returns this committer re-running, through `authority`, the run-time
    /// checks of an unattended score before each write of a point keyed to
    /// its decision record (`docs/architecture.md` section 10.3). Without
    /// it, such a point is held and never written.
    #[must_use]
    pub fn with_authority(mut self, authority: crate::priority::Priorities) -> Self {
        self.authority = Some(authority);
        self
    }

    /// Returns this committer with `draw` as the source of the backoff's
    /// uniform draw, for a test that fixes it.
    #[must_use]
    pub fn with_draw(mut self, draw: fn() -> f64) -> Self {
        self.draw = draw;
        self
    }

    /// Attempts every due point in `intent` or `commit pending` once, at
    /// most [`ATTEMPTS_PER_PASS`], up to the committer's in-flight bound
    /// side by side, and returns what each attempt ended in.
    ///
    /// Whenever fewer points than the bound are in flight, a short
    /// transaction claims more by lease; each attempt calls the CDR with no
    /// transaction open and records its outcome in a transaction of its own
    /// that holds the lease. Each attempt asks the
    /// CDR for the key before it writes, so a point is reconciled before
    /// every new attempt. A failed point waits by the backoff; once its
    /// budget runs out it moves to `commit pending` and is attempted again
    /// after the backoff's cap, never dropped (`docs/architecture.md`
    /// section 25.8).
    ///
    /// # Errors
    ///
    /// Returns [`CommitError`] when the points cannot be claimed or
    /// opened, or an outcome cannot be recorded; the points it did not
    /// record stay for a later pass once their lease ends.
    pub async fn pass(&self) -> Result<Vec<Attempted>, CommitError> {
        let mut attempted: Vec<Attempted> = Vec::new();
        let mut ids: Vec<Uuid> = Vec::new();
        let mut running: Vec<Pin<Box<dyn Future<Output = Step> + Send + '_>>> = Vec::new();
        let (mut attempting, mut claiming, mut exhausted) = (0_usize, false, false);
        let mut failed = None;
        loop {
            let room = self
                .in_flight
                .saturating_sub(attempting)
                .min(ATTEMPTS_PER_PASS.saturating_sub(attempted.len() + attempting));
            if !claiming && !exhausted && failed.is_none() && room > 0 {
                claiming = true;
                let seen = ids.clone();
                running.push(Box::pin(async move {
                    Step::Claimed(room, self.claim(&seen, room).await)
                }));
            }
            let Some(step) = next(&mut running).await else {
                break;
            };
            match step {
                Step::Claimed(room, Ok((ready, until))) => {
                    claiming = false;
                    exhausted |= ready.len() < room;
                    ids.extend(ready.iter().map(|point| point.claimed.commit_id));
                    for point in ready {
                        attempting += 1;
                        running.push(Box::pin(async move {
                            let lease = Lease {
                                claimant: &self.claimant,
                                until,
                            };
                            Step::Attempted(self.attempt(point, lease).await)
                        }));
                    }
                }
                Step::Claimed(_, Err(error)) => {
                    claiming = false;
                    failed.get_or_insert(error);
                }
                Step::Attempted(Ok(one)) => {
                    attempting -= 1;
                    attempted.push(one);
                }
                Step::Attempted(Err(error)) => {
                    attempting -= 1;
                    failed.get_or_insert(error);
                }
            }
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(attempted),
        }
    }

    /// Registers the key query once per committer; a failed registration
    /// fails the attempt that needed it.
    async fn register(&self) -> Result<(), CdrError> {
        if self.registered.load(Ordering::Acquire) {
            return Ok(());
        }
        self.cdr.register_query(&point::key_query()).await?;
        self.registered.store(true, Ordering::Release);
        Ok(())
    }

    /// Claims up to `limit` points not in `attempted` by lease in one short
    /// transaction, opens each and reads whether a halt holds it and
    /// whether its write is authorised, and commits; returns the points and
    /// the instant their lease ends.
    async fn claim(
        &self,
        attempted: &[Uuid],
        limit: usize,
    ) -> Result<(Vec<Ready>, i64), CommitError> {
        let mut tx = self.store.pool().begin().await?;
        let halts = in_force(&mut tx).await?;
        let (points, until) = store::claim(
            &mut tx,
            (&self.claimant, self.lease),
            limit,
            attempted,
            &halts,
        )
        .await?;
        let mut ready = Vec::with_capacity(points.len());
        for claimed in points {
            let opened = claimed.open(&mut tx, &self.kek).await?;
            let ehr = EhrId::new(
                std::str::from_utf8(&opened.ehr_id).map_err(|_not_text| CommitError::EhrId)?,
            );
            let key = CommitKey::parse(&claimed.key).map_err(CommitError::Key)?;
            let authorised = match claimed.decision {
                Some(_) => self.authorised(&mut tx, &claimed.artefact_hash).await?,
                None => true,
            };
            ready.push(Ready {
                halted: halts.halts(&claimed.artefact_hash),
                authorised,
                claimed,
                opened,
                ehr,
                key,
            });
        }
        tx.commit().await?;
        Ok((ready, until))
    }

    /// Attempts the claimed point `ready` against the CDR with no
    /// transaction open, then records what it ended in under `lease`.
    ///
    /// A point whose artefact a halt holds is only reconciled by key: a
    /// composition the CDR holds is recorded as committed, and otherwise the
    /// point moves to `held`. Nothing is written while the halt holds. A
    /// point whose lease ended before the record is left to the replica
    /// that claimed it again, which reconciles it by key.
    async fn attempt(&self, ready: Ready, lease: Lease<'_>) -> Result<Attempted, CommitError> {
        let Ready {
            claimed,
            opened,
            ehr,
            key,
            halted,
            authorised,
        } = ready;
        let made = u32::try_from(claimed.attempts)
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let (result, kept) = if halted {
            self.reconcile(&ehr, &key).await
        } else if !authorised {
            let (result, mut kept) = self.reconcile(&ehr, &key).await;
            if matches!(result, Ok(Ended::Held)) {
                kept.class = Some(UNAUTHORISED);
            }
            (result, kept)
        } else {
            let composition: Composition = serde_json::from_slice(&opened.composition)?;
            let result = self
                .write(&ehr, &key, &composition, claimed.description.as_deref())
                .await;
            let kept = result.as_ref().err().map(Kept::of).unwrap_or_default();
            (result.map(Ended::Commit), kept)
        };
        let mut tx = self.store.pool().begin().await?;
        if !store::leased(&mut tx, claimed.commit_id, lease).await? {
            tracing::warn!(commit_id = %claimed.commit_id, "a commit point's lease ended before its outcome was recorded; the next claim reconciles it");
            tx.rollback().await?;
            return Ok(Attempted {
                commit_id: claimed.commit_id,
                result,
            });
        }
        let record = AttemptRecord {
            attempt: made,
            outcome: match &result {
                Ok(Ended::Commit(Outcome::Adopted(_))) => "adopted",
                Ok(Ended::Commit(Outcome::Committed { .. })) => "committed",
                Ok(Ended::Held) => "held",
                Err(_) => "failed",
            },
            status: kept.status,
            class: kept.class,
            request_id: kept.request_id.as_deref(),
        };
        store::record_attempt(
            &mut tx,
            &opened.subject,
            claimed.commit_id,
            &serde_json::to_vec(&record)?,
        )
        .await?;
        match &result {
            Ok(Ended::Commit(outcome)) => {
                store::committed(
                    &mut tx,
                    &opened.subject,
                    claimed.commit_id,
                    outcome.version().as_str(),
                )
                .await?;
                if let (Some(uid), Some(act)) = (claimed.decision, opened.act.as_deref()) {
                    // NOTE: CDS 3.0.0 draft master10, UNATTENDED_ACT_RECORD: a commit names the version it committed.
                    let body = committed_act(act, outcome.version().as_str())?;
                    ferrotask_store::decision::append(
                        &mut tx,
                        uid,
                        ferrotask_store::decision::UNATTENDED_ACT,
                        &body,
                        &self.kek,
                    )
                    .await?;
                }
            }
            Ok(Ended::Held) => store::hold(&mut tx, claimed.commit_id, &kept.as_failure()).await?,
            Err(_) => {
                let next = if claimed.state == State::CommitPending || self.backoff.exhausted(made)
                {
                    Next::Pending(self.backoff.cap())
                } else {
                    Next::Retry(self.backoff.delay(made, (self.draw)()))
                };
                store::failed(&mut tx, claimed.commit_id, &kept.as_failure(), next).await?;
            }
        }
        tx.commit().await?;
        Ok(Attempted {
            commit_id: claimed.commit_id,
            result,
        })
    }
}

/// A point claimed by lease, opened, with what its attempt needs.
struct Ready {
    claimed: Claimed,
    opened: Opened,
    ehr: EhrId,
    key: CommitKey,
    halted: bool,
    authorised: bool,
}

/// One step of a pass: a claim of up to its room, or an attempt.
enum Step {
    Claimed(usize, Result<(Vec<Ready>, i64), CommitError>),
    Attempted(Result<Attempted, CommitError>),
}

/// Polls `running` side by side on the caller's task until one ends,
/// removes it and returns its output; `None` once none runs.
async fn next<T>(running: &mut Vec<Pin<Box<dyn Future<Output = T> + Send + '_>>>) -> Option<T> {
    if running.is_empty() {
        return None;
    }
    std::future::poll_fn(|cx| {
        for index in 0..running.len() {
            if let Some(future) = running.get_mut(index)
                && let Poll::Ready(output) = future.as_mut().poll(cx)
            {
                drop(running.swap_remove(index));
                return Poll::Ready(Some(output));
            }
        }
        Poll::Pending
    })
    .await
}

impl<P: CdrPort<Error = CdrError> + Sync> Committer<P> {
    /// Re-runs, inside `tx`, the run-time checks of an unattended score on
    /// the program `artefact` was last approved with; `false` without an
    /// authority or when a check fails (CDS 3.0.0 draft master03).
    async fn authorised(
        &self,
        tx: &mut sqlx::PgConnection,
        artefact: &[u8; 32],
    ) -> Result<bool, CommitError> {
        let Some(authority) = &self.authority else {
            return Ok(false);
        };
        let templates = ferrotask_store::artefact::approved_templates(&mut *tx, artefact)
            .await
            .map_err(|error| CommitError::Act(Box::new(error)))?;
        let standing = authority
            .standing(tx, A2bAction::Score, (artefact, &templates), true)
            .await
            .map_err(|error| CommitError::Act(Box::new(error)))?;
        Ok(standing.is_ok())
    }

    /// Asks the CDR for `key` and writes `composition` once when it holds
    /// none (section 9.4).
    async fn write(
        &self,
        ehr: &EhrId,
        key: &CommitKey,
        composition: &Composition,
        description: Option<&str>,
    ) -> Result<Outcome, AttemptError> {
        self.register().await?;
        point::attempt(
            &self.cdr,
            Attempt {
                ehr,
                key,
                composition,
                committer: &self.audit_party,
                description,
            },
        )
        .await
    }

    /// Asks the CDR for `key` only, for a point a halt holds: a composition
    /// found is adopted, and otherwise the point is held, keeping the
    /// failure when the CDR could not be asked (section 25.10).
    async fn reconcile(&self, ehr: &EhrId, key: &CommitKey) -> (Result<Ended, AttemptError>, Kept) {
        let found = match self.register().await {
            Ok(()) => point::lookup(&self.cdr, ehr, key).await,
            Err(error) => Err(AttemptError::Cdr(error)),
        };
        match found {
            Ok(Some(version)) => (
                Ok(Ended::Commit(Outcome::Adopted(version))),
                Kept::default(),
            ),
            Ok(None) => (Ok(Ended::Held), Kept::default()),
            Err(error) => (Ok(Ended::Held), Kept::of(&error)),
        }
    }
}

/// What a failed call keeps: never an error body.
#[derive(Debug, Clone, Default)]
struct Kept {
    status: Option<u16>,
    class: Option<&'static str>,
    request_id: Option<String>,
}

impl Kept {
    /// Returns what `error` keeps.
    fn of(error: &AttemptError) -> Self {
        match error {
            AttemptError::Cdr(cdr) => Self {
                status: cdr.status().map(|status| status.as_u16()),
                class: cdr.class().map(ferrotask_cdr::error::Refusal::as_str),
                request_id: cdr.request_id().map(|id| id.as_str().to_owned()),
            },
            _ => Self::default(),
        }
    }

    /// Returns it as the store keeps it.
    fn as_failure(&self) -> Failure<'_> {
        Failure {
            status: self.status,
            class: self.class,
            request_id: self.request_id.as_deref(),
        }
    }
}

/// One attempt as the point's history keeps it: no value and no error body.
#[derive(serde::Serialize)]
struct AttemptRecord<'a> {
    attempt: u32,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<&'a str>,
}

/// Returns the act record `act` with `version` as its committed version,
/// as canonical JSON (RFC 8785).
fn committed_act(act: &[u8], version: &str) -> Result<Vec<u8>, CommitError> {
    let boxed = |error: Box<dyn std::error::Error + Send + Sync>| CommitError::Act(error);
    let mut record: UnattendedActRecord = serde_json::from_slice(act)?;
    record.committed_version =
        Some(ObjectVersionId::new(version).map_err(|error| boxed(Box::new(error)))?);
    crate::reevaluate::canonical_act(&record).map_err(boxed)
}

/// The refusal class of a decision-keyed point held because its
/// authorisation no longer holds at the write.
pub const UNAUTHORISED: &str = "unauthorised";

/// Returns a uniform draw in `[0, 1)` for the backoff's jitter.
fn jitter() -> f64 {
    rand::random::<f64>()
}

/// Returns the committer an engine commit's audit names: the service
/// identity's `client_id` as its name, which is all the CDR's own committer
/// for that client states beside its identifier and its `AGENT` (section 9.5).
// NOTE: FerroEHR book, "Who is the committer": a stated committer is refused 403 unless it states nothing the server's does not.
fn service(client_id: &str) -> PartyProxy {
    PartyProxy::from(PartyIdentified::from(PartyIdentifiedData {
        external_ref: None,
        name: Some(client_id.to_owned()),
        identifiers: None,
    }))
}

/// The engine's commit lane of `serve`.
///
/// Every tick it attempts the due commit points under the service identity, whose token asks for the key
/// query and the create scope of each waiting point's template, renewed
/// whenever that set changes (`docs/architecture.md` sections 9.4, 9.5 and
/// 25.8). No specification governs this: our own design.
pub struct CommitLane {
    store: Store,
    settings: Arc<SettingsCache>,
    grant: ClientCredentials,
    config: CdrConfig,
    kek: Arc<Kek>,
    recorder: Recorder,
    authority: crate::priority::Priorities,
    cached: tokio::sync::Mutex<Option<(ScopeSet, Arc<RecordedCommitter>)>>,
}

impl std::fmt::Debug for CommitLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitLane").finish_non_exhaustive()
    }
}

/// The committer of the commit lane, whose every CDR call is recorded.
type RecordedCommitter = Committer<Recorded<ItsRestCdr>>;

/// A commit lane tick that failed; the points stay for the next one.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LaneError {
    /// The waiting templates could not be read.
    #[error(transparent)]
    Store(#[from] CommitPointError),
    /// A template id is no scope token.
    #[error("a waiting template id is no scope token")]
    Scope(#[source] ScopeError),
    /// The service identity's token source does not build.
    #[error("the service identity's token source does not build")]
    Token(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The CDR client does not build.
    #[error("the CDR client does not build")]
    Client(#[source] ferrotask_cdr::adapter::BuildError),
    /// A pass failed.
    #[error(transparent)]
    Pass(#[from] CommitError),
}

impl CommitLane {
    /// The lane over `store` under the service identity `identity`, the
    /// points' keys unwrapped under `kek`, each commit and key query
    /// recorded in `access` (`docs/architecture.md` section 11.5), an
    /// unattended score's authorisation re-checked with the CDR's
    /// `declaration` before its write (section 10.3).
    #[must_use]
    pub fn new(
        store: Store,
        settings: Arc<SettingsCache>,
        (identity, declaration): (PrivacyCdr, CdrDeclaration),
        kek: Arc<Kek>,
        access: AccessLog,
    ) -> Self {
        let recorder = Recorder::new(
            access,
            crate::audit::system(&identity.grant.client_id),
            crate::cdr::location(Arc::clone(&settings)),
        );
        let authority = crate::priority::Priorities::new(
            store.clone(),
            Arc::clone(&kek),
            &identity.grant.client_id,
            declaration,
        );
        Self {
            store,
            settings,
            grant: identity.grant,
            config: CdrConfig::new(*identity.tls),
            kek,
            recorder,
            authority,
            cached: tokio::sync::Mutex::new(None),
        }
    }

    /// Returns the scopes a commit of `templates` asks for: the key query
    /// and the create scope of each template, with read for the key's
    /// answer.
    #[must_use]
    pub fn scopes(templates: &BTreeSet<String>) -> String {
        let mut scopes = vec![format!(
            "system/aql-{}.s",
            point::key_query().query().name()
        )];
        scopes.extend(
            templates
                .iter()
                .map(|template| format!("system/composition-{template}.cr")),
        );
        scopes.join(" ")
    }

    /// The backoff the current `cdr` runtime setting names; the defaults
    /// while no snapshot is read.
    fn backoff(&self) -> Backoff {
        let Ok(snapshot) = self.settings.current() else {
            return Backoff::default();
        };
        let cdr = &snapshot.groups().cdr;
        // NOTE: settings::validate refuses a zero and a cap below the initial delay, so a stored setting always forms a backoff.
        Backoff::new(
            Duration::from_secs(u64::from(cdr.commit_retry_initial_seconds)),
            Duration::from_secs(u64::from(cdr.commit_retry_cap_seconds)),
            cdr.commit_attempts,
        )
        .unwrap_or_default()
    }

    /// The points one replica attempts side by side, as the current `cdr`
    /// runtime setting names them; the default while no snapshot is read.
    fn in_flight(&self) -> usize {
        self.settings.current().map_or(IN_FLIGHT, |snapshot| {
            usize::try_from(snapshot.groups().cdr.commit_in_flight).unwrap_or(IN_FLIGHT)
        })
    }

    /// Attempts the due points once.
    ///
    /// # Errors
    ///
    /// Returns [`LaneError`] when the waiting templates do not read, the
    /// token or client does not build, or the pass fails.
    pub async fn tick(&self) -> Result<Vec<Attempted>, LaneError> {
        let templates = store::waiting_templates(self.store.pool()).await?;
        if templates.is_empty() {
            return Ok(Vec::new());
        }
        let scopes = ScopeSet::parse(&Self::scopes(&templates)).map_err(LaneError::Scope)?;
        let backoff = self.backoff();
        let in_flight = self.in_flight();
        let committer = {
            let mut cached = self.cached.lock().await;
            match cached.as_ref() {
                Some((held, committer))
                    if *held == scopes
                        && committer.backoff == backoff
                        && committer.in_flight == in_flight =>
                {
                    Arc::clone(committer)
                }
                _ => {
                    let mut grant = self.grant.clone();
                    grant.scope = Some(scopes.clone());
                    let token = ServiceToken::new(grant)
                        .map_err(|error| LaneError::Token(Box::new(error)))?;
                    let cdr = ItsRestCdr::new(
                        &self.config,
                        crate::cdr::location(Arc::clone(&self.settings)),
                        token,
                    )
                    .map_err(LaneError::Client)?;
                    let committer = Arc::new(
                        Committer::new(
                            self.store.clone(),
                            self.recorder.wrap(cdr),
                            &self.grant.client_id,
                            Arc::clone(&self.kek),
                            backoff,
                        )
                        .with_authority(self.authority.clone())
                        .with_in_flight(in_flight),
                    );
                    *cached = Some((scopes, Arc::clone(&committer)));
                    committer
                }
            }
        };
        Ok(committer.pass().await?)
    }

    /// Runs a tick every [`crate::scheduler::TICK`] until `stop` is set.
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        loop {
            tokio::select! {
                () = tokio::time::sleep(crate::scheduler::TICK) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
            if *stop.borrow() {
                return;
            }
            match self.tick().await {
                Ok(attempted) => {
                    for one in &attempted {
                        if let Err(error) = &one.result {
                            tracing::warn!(commit_id = %one.commit_id, error = %error, "a commit attempt failed");
                        }
                    }
                }
                Err(error) => tracing::warn!(error = %error, "the commit lane's tick failed"),
            }
        }
    }
}

/// Starts the commit lane under the service identity, when `serve` has one
/// and a key-encryption key, recording in `access`.
#[must_use]
pub fn start(
    store: &Store,
    settings: &Arc<SettingsCache>,
    (credentials, declaration): (&CredentialsSettings, &CdrDeclaration),
    kek: Option<Arc<Kek>>,
    access: Option<AccessLog>,
    stop: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    let (identity, kek, access) = (credentials.service_cdr.clone()?, kek?, access?);
    let lane = CommitLane::new(
        store.clone(),
        Arc::clone(settings),
        (identity, declaration.clone()),
        kek,
        access,
    );
    Some(tokio::spawn(lane.run(stop)))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ferrotask_cdr::commit::point;

    use super::CommitLane;

    #[test]
    fn a_commit_token_asks_for_the_key_query_and_each_template_s_create_scope() {
        let templates: BTreeSet<String> = ["b.v1", "a.v1"].map(str::to_owned).into();
        assert_eq!(
            format!(
                "system/aql-{}.s system/composition-a.v1.cr system/composition-b.v1.cr",
                point::key_query().query().name()
            ),
            CommitLane::scopes(&templates)
        );
    }
}

/// An operator's decision on a held point that is refused; nothing was
/// stored.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecisionRefusal {
    /// Only a clinical approver or an administrator decides (`403`).
    #[error("only a clinical approver or an administrator decides a held commit point")]
    Forbidden,
    /// A decision records why it is taken.
    #[error("a commit point decision records why it is taken")]
    NoReason,
    /// No point has that id.
    #[error("no commit point has that id")]
    Unknown,
    /// The point is not held.
    #[error("the commit point is not held")]
    NotHeld,
    /// A halt still holds the point's artefact; decide after the lift.
    #[error("a halt still holds the commit point's artefact")]
    Halted,
    /// The store is in safe mode, which takes no decision (`503`).
    #[error("the store is in safe mode")]
    SafeMode,
    /// The CDR could not be asked for the point's key, which a discard
    /// needs first.
    #[error("the CDR could not be asked for the commit point's key")]
    Cdr(#[source] AttemptError),
    /// The store did not commit.
    #[error("the commit point decision could not be committed")]
    Store(#[source] CommitError),
}

impl From<CommitPointError> for DecisionRefusal {
    fn from(error: CommitPointError) -> Self {
        match error {
            CommitPointError::NoReason => Self::NoReason,
            CommitPointError::Unknown => Self::Unknown,
            CommitPointError::NotHeld => Self::NotHeld,
            CommitPointError::Halted => Self::Halted,
            CommitPointError::Journal(JournalError::SafeMode) => Self::SafeMode,
            other => Self::Store(CommitError::Store(other)),
        }
    }
}

impl From<sqlx::Error> for DecisionRefusal {
    fn from(error: sqlx::Error) -> Self {
        Self::Store(CommitError::Transaction(error))
    }
}

/// How a discard ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discarded {
    /// The point is `discarded`, under the journal entry at this sequence.
    Discarded(i64),
    /// The CDR already held the key, so the point is recorded as committed
    /// at that version and never discarded (section 25.10).
    Committed(VersionUid),
}

/// The operator's decisions on the commit points a halt held, taken only
/// after the lift (`docs/architecture.md` section 25.10).
///
/// A release puts the point back in `intent`, and the commit lane commits
/// it after the reconciliation by key of section 9.4. A discard asks the
/// CDR for the key first: a composition found is recorded as committed and
/// never discarded. Each decision is a journal entry and a history record
/// naming who took it and why. Lifting a halt decides nothing. No
/// specification governs this: our own design.
pub struct HeldPoints<P> {
    store: Store,
    lane: Arc<Lane>,
    cdr: P,
    kek: Arc<Kek>,
}

impl<P> std::fmt::Debug for HeldPoints<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldPoints").finish_non_exhaustive()
    }
}

impl<P: CdrPort<Error = CdrError> + Sync> HeldPoints<P> {
    /// Takes the store, the journal lane, the CDR adapter acting for the
    /// service identity and the key-encryption key.
    #[must_use]
    pub fn new(store: Store, lane: Arc<Lane>, cdr: P, kek: Arc<Kek>) -> Self {
        Self {
            store,
            lane,
            cdr,
            kek,
        }
    }

    /// Releases the held point `commit_id` for `person`, recording
    /// `reason`, and returns the journal entry's sequence.
    ///
    /// # Errors
    ///
    /// Returns [`DecisionRefusal`]: another role, an empty reason, an
    /// unknown point, a point that is not held, a halt still in force, safe
    /// mode, or a failed commit.
    pub async fn release(
        &self,
        person: &Person,
        commit_id: Uuid,
        reason: &str,
    ) -> Result<i64, DecisionRefusal> {
        Self::admit(person, reason)?;
        let mut tx = self.store.pool().begin().await?;
        let appended = store::decide(
            &mut tx,
            self.lane.signer(),
            self.lane.view(),
            PointDecision {
                commit_id,
                decision: Decision::Release,
                decided_by: person.subject(),
                reason,
            },
        )
        .await?;
        tx.commit().await?;
        self.lane.committed();
        Ok(appended.seq)
    }

    /// Discards the held point `commit_id` for `person`, recording
    /// `reason`, once the CDR answers that it holds no composition with the
    /// point's key.
    ///
    /// # Errors
    ///
    /// As [`HeldPoints::release`], and [`DecisionRefusal::Cdr`] when the
    /// CDR cannot be asked for the key.
    pub async fn discard(
        &self,
        person: &Person,
        commit_id: Uuid,
        reason: &str,
    ) -> Result<Discarded, DecisionRefusal> {
        Self::admit(person, reason)?;
        let mut tx = self.store.pool().begin().await?;
        let point = store::lock(&mut tx, commit_id)
            .await?
            .ok_or(DecisionRefusal::Unknown)?;
        if point.state != State::Held {
            return Err(DecisionRefusal::NotHeld);
        }
        if in_force(&mut tx)
            .await
            .map_err(|error| DecisionRefusal::Store(error.into()))?
            .halts(&point.artefact_hash)
        {
            return Err(DecisionRefusal::Halted);
        }
        let opened = point.open(&mut tx, &self.kek).await?;
        let ehr = EhrId::new(
            std::str::from_utf8(&opened.ehr_id)
                .map_err(|_not_text| DecisionRefusal::Store(CommitError::EhrId))?,
        );
        let key = CommitKey::parse(&point.key)
            .map_err(|error| DecisionRefusal::Store(CommitError::Key(error)))?;
        self.cdr
            .register_query(&point::key_query())
            .await
            .map_err(|error| DecisionRefusal::Cdr(AttemptError::Cdr(error)))?;
        let found = point::lookup(&self.cdr, &ehr, &key)
            .await
            .map_err(DecisionRefusal::Cdr)?;
        if let Some(version) = found {
            store::committed(&mut tx, &opened.subject, commit_id, version.as_str()).await?;
            tx.commit().await?;
            return Ok(Discarded::Committed(version));
        }
        let appended = store::decide(
            &mut tx,
            self.lane.signer(),
            self.lane.view(),
            PointDecision {
                commit_id,
                decision: Decision::Discard,
                decided_by: person.subject(),
                reason,
            },
        )
        .await?;
        tx.commit().await?;
        self.lane.committed();
        Ok(Discarded::Discarded(appended.seq))
    }

    /// Refuses another role and an empty reason.
    fn admit(person: &Person, reason: &str) -> Result<(), DecisionRefusal> {
        if !(person.holds(Role::ClinicalApprover) || person.holds(Role::Administrator)) {
            return Err(DecisionRefusal::Forbidden);
        }
        if reason.trim().is_empty() {
            return Err(DecisionRefusal::NoReason);
        }
        Ok(())
    }
}
