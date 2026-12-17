// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The access record lane (`docs/architecture.md` section 11.5).
//!
//! Every access to patient data through FerroTASK, attended or unattended,
//! writes one access record of Regulation (EU) 2025/327 Annex II 3.2
//! through `ehds-logging`: who accessed (the process and the identity it
//! acts as, or the natural person), whose data, the categories classified
//! by the deployment's map from the template and archetype ids reached,
//! when, and the CDR the data came from. The same record carries the
//! content of a logged event NEN 7513:2024 §5 asks for: who, which
//! patient, what action, when and from where. The lane writes each record
//! as an IHE BALP `AuditEvent`, stores it in a spool on disk and sends it
//! from there over the ITI-20 ATX: FHIR Feed (ITI TF-2 §3.20.4.2) through
//! the `ihe-atna` forwarder.
//!
//! Every CDR call that reaches patient data goes through [`cdr::Recorded`],
//! and every operator step that changes what the engine may do (a halt, its
//! release, the lift of safe mode, an erasure and its decisions) writes its
//! record through [`step`]. Recording fails closed: the place of a record
//! is reserved in the spool before the access, so an access whose record
//! has no place is refused before it is made, and a read whose record
//! cannot be stored withholds its answer. No record carries a clinical
//! value, a query parameter value or a body. No specification governs where
//! the record is built: our own design, in FerroBRIDGE's shape.

pub mod cdr;
mod feed;
mod spool;
pub mod step;

use std::sync::Arc;

use ehds_logging::balp::BalpSink;
use ehds_logging::classify::Evidence;
use ehds_logging::label::LabelPolicy;
use ehds_logging::map::CategoryMap;
use ehds_logging::record::{
    AccessRecord, Accessor, Acting, Action, Binding, Correlation, DataSubject, Origin, Outcome,
    Professional, Purpose, Request,
};
use ehds_logging::regulatory::Regulatory;
use ehds_logging::retention::RetentionPolicy;
use ehds_logging::sink::{AccessSink, Reservation, SinkError};
use ferrohealth_smart::client::outbound::OutboundClient;
use ferrohealth_smart::config::ServerTls;
use ihe_atna::atna::forwarder::{Forwarder, Status};
use ihe_atna::atna::spool::{Content, Spool};
use ihe_atna::balp::{AuditRecorder, NetworkAddress, Observer, SOURCE_APPLICATION_SERVER};

use crate::config::audit::AuditSettings;
use spool::SpoolRecorder;

/// An access whose record could not be reserved or stored.
#[derive(Debug, thiserror::Error)]
#[error("the access record could not be stored")]
pub struct Unrecorded(#[source] pub SinkError);

/// What one access was, as the place that made it saw it; the lane adds the
/// classification, the retention, the labels and the regulatory basis.
#[derive(Clone)]
pub struct Access {
    /// Who accessed the data.
    pub accessor: Accessor,
    /// What the access did.
    pub action: Action,
    /// The operation, such as an ITS-REST operation id.
    pub operation: &'static str,
    /// How it ended.
    pub outcome: Outcome,
    /// Why it ended as it did, naming no value, when it failed.
    pub description: Option<String>,
    /// Whose data.
    pub subject: DataSubject,
    /// What it showed of the data, by model ids alone.
    pub evidence: Evidence,
    /// The rows or objects it delivered, when counted.
    pub delivered: Option<usize>,
    /// The CDR the data came from, by its base URL, when one was asked.
    pub origin: Option<String>,
    /// The resource it addressed, such as a version uid or a key id.
    pub resource: Option<String>,
    /// The stored query it ran, by its qualified name and version.
    pub stored_query: Option<String>,
    /// The request id sent to the CDR, when one was sent.
    pub request_id: Option<String>,
    /// The identifier the caller correlates the access by in its own log,
    /// such as a CDS Hooks `hookInstance`, when it sent one.
    pub correlation: Option<Correlation>,
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Access")
            .field("action", &self.action)
            .field("operation", &self.operation)
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

/// The lane's record policy and its sink, cheap to clone.
#[derive(Clone)]
pub struct AccessLog(Arc<Inner>);

/// What every record of one lane is classified, kept and labelled by.
struct Inner {
    sink: Arc<dyn AccessSink>,
    categories: CategoryMap,
    retention: RetentionPolicy,
    labels: LabelPolicy,
    regulatory: Regulatory,
}

impl std::fmt::Debug for AccessLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccessLog").finish_non_exhaustive()
    }
}

impl AccessLog {
    /// The log that classifies with `categories` and stores through `sink`,
    /// each record kept for the three years of Regulation (EU) 2025/327
    /// Art 9(2).
    #[must_use]
    pub fn new(sink: Arc<dyn AccessSink>, categories: CategoryMap) -> Self {
        Self(Arc::new(Inner {
            sink,
            categories,
            retention: RetentionPolicy::default(),
            labels: LabelPolicy::default(),
            regulatory: Regulatory::default(),
        }))
    }

    /// Takes the place of one record before the access it records is made.
    ///
    /// # Errors
    ///
    /// Returns [`Unrecorded`] when the sink has no room for one more record.
    pub async fn reserve(&self) -> Result<Place, Unrecorded> {
        let reservation = self.0.sink.reserve().await.map_err(Unrecorded)?;
        Ok(Place {
            reservation,
            log: self.clone(),
        })
    }

    /// Stores the record of `access` in a place of its own, for a step
    /// whose first record took the place reserved before it.
    ///
    /// # Errors
    ///
    /// Returns [`Unrecorded`] when the record cannot be stored.
    pub async fn store(&self, access: Access) -> Result<(), Unrecorded> {
        self.0
            .sink
            .store(self.record(access))
            .await
            .map_err(Unrecorded)
    }

    /// Returns the record of `access`.
    #[must_use]
    pub fn record(&self, access: Access) -> AccessRecord {
        let inner = &self.0;
        let categories = inner.categories.classify(&access.evidence);
        let recorded = jiff::Timestamp::now();
        let origins: Vec<&str> = access.origin.as_deref().into_iter().collect();
        let retention = inner
            .retention
            .retain(recorded, &categories, origins.iter().copied());
        let labels = inner.labels.label(&categories, origins.iter().copied());
        AccessRecord {
            action: access.action,
            recorded,
            outcome: access.outcome,
            outcome_description: access.description,
            accessor: access.accessor,
            subject: access.subject,
            delivered: access.delivered,
            origins: access
                .origin
                .map(|endpoint| Origin {
                    endpoint: Some(endpoint),
                    node: None,
                    system_id: None,
                    status: None,
                    rows: access.delivered,
                    version: None,
                    created_ehr: None,
                    categories: Some(categories.clone()),
                })
                .into_iter()
                .collect(),
            origin_count: None,
            categories,
            request: Request {
                id: access.request_id,
                operation: access.operation.to_owned(),
                operation_system: None,
                resource: access.resource,
                query: None,
                stored_query: access.stored_query,
                client_address: None,
                correlation: access.correlation,
            },
            retention,
            labels,
            emergency: None,
            inserted: None,
            transformations: Vec::new(),
            regulatory: inner.regulatory.clone(),
        }
    }
}

/// The place of one record, reserved before its access was made; dropped
/// unfilled, it gives the place back.
#[derive(Debug)]
pub struct Place {
    reservation: Box<dyn Reservation>,
    log: AccessLog,
}

impl Place {
    /// Stores the record of `access` in this place.
    ///
    /// # Errors
    ///
    /// Returns [`Unrecorded`] when the record cannot be stored even so.
    pub async fn store(self, access: Access) -> Result<(), Unrecorded> {
        let record = self.log.record(access);
        self.reservation.store(record).await.map_err(Unrecorded)
    }
}

/// Returns the accessor of a process acting as the client `client_id` for
/// nobody: FerroTASK's service identity, or the privacy role's own CDR
/// identity.
#[must_use]
pub fn system(client_id: &str) -> Accessor {
    Accessor {
        issuer: None,
        subject: client_id.to_owned(),
        client_id: Some(client_id.to_owned()),
        audience: None,
        provider: None,
        acting: Some(Acting::System),
        roles: Vec::new(),
        token_id: None,
        assurance: None,
        professional: Professional::default(),
        alt_id: None,
        purposes: Vec::new(),
        policies: Vec::new(),
        relayed: None,
        binding: Some(Binding::System),
        actors: Vec::new(),
        represents: None,
        acts_for: None,
        facilities: Vec::new(),
    }
}

/// Returns the accessor of the natural person `subject`, acting under
/// `roles` for the reason `reason`.
#[must_use]
pub fn person(
    subject: &str,
    roles: Vec<ehds_logging::record::Coded>,
    reason: Option<&str>,
) -> Accessor {
    Accessor {
        acting: Some(Acting::Person),
        roles,
        client_id: None,
        binding: None,
        // NOTE: HL7 v3 ActReason HOPERAT, "healthcare operations": an operator step is
        // taken to run the service, with the person's own words as its text.
        purposes: reason
            .map(|text| Purpose {
                system: Some(String::from(
                    "http://terminology.hl7.org/CodeSystem/v3-ActReason",
                )),
                code: String::from("HOPERAT"),
                text: Some(text.to_owned()),
            })
            .into_iter()
            .collect(),
        ..system(subject)
    }
}

/// The opened lane: the spool, its forwarder and the log over them.
pub struct Recording {
    forwarder: Arc<Forwarder<Spool>>,
    log: AccessLog,
}

impl std::fmt::Debug for Recording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recording")
            .field("forwarder", &self.forwarder)
            .finish_non_exhaustive()
    }
}

/// Why the lane could not open.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The repository's client does not build.
    #[error("audit.endpoint is refused")]
    Client(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The spool cannot be opened.
    #[error("the access record spool cannot be opened")]
    Spool(#[source] ihe_atna::atna::spool::SpoolError),
    /// The spool directory cannot be created, or the job spool's lock
    /// cannot be taken.
    #[error("the spool directory or the job spool's lock cannot be made")]
    Lock(#[source] std::io::Error),
    /// Another job holds the job spool.
    #[error("another job holds the access record spool")]
    Held,
}

/// The subdirectory of the spool directory `serve` spools in.
const SERVE: &str = "serve";

/// The subdirectory of the spool directory a command-line job spools in.
const JOBS: &str = "jobs";

/// Creates `directory` open to its owner alone, as an `ihe-atna` spool
/// asks of the directories it holds records in.
fn private_directory(directory: &std::path::Path) -> Result<(), OpenError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(directory).map_err(OpenError::Lock)
}

/// The file whose lock holds the job spool for one job.
const JOBS_LOCK: &str = "jobs.lock";

/// The lane of one command-line job: its own spool, held for the job.
///
/// The job delivers its records before it exits; a record the repository
/// did not take within the bound stays in the job spool, and the next job
/// delivers it first.
#[derive(Debug)]
pub struct Job {
    recording: Recording,
    _lock: std::fs::File,
}

impl Job {
    /// Returns the log every access of the job is recorded through.
    #[must_use]
    pub fn log(&self) -> &AccessLog {
        self.recording.log()
    }

    /// Delivers the spool until it is empty or `bound` has passed, and
    /// returns the records still waiting.
    pub async fn deliver(self, bound: std::time::Duration) -> usize {
        let forwarding = self.recording.spawn();
        let drained = tokio::time::timeout(bound, async {
            while self.recording.status().depth.waiting() > 0 {
                tokio::time::sleep(DELIVERY_CHECK).await;
            }
        })
        .await;
        self.recording.stop();
        forwarding.abort();
        if drained.is_err() {
            tracing::warn!("the job's access records were not all delivered within the bound");
        }
        self.recording.status().depth.waiting()
    }
}

/// Opens the job lane `audit` names, for a job that reaches patient data
/// or takes an operator step.
///
/// # Errors
///
/// Returns the refused configuration without `[audit]`, and a
/// [`ferrohealth_server::run::Failure`] when the lane does not open.
pub fn job(audit: Option<&AuditSettings>) -> Result<Job, ferrohealth_server::run::Failure> {
    use ferrohealth_server::run::Failure;
    let audit = audit.ok_or_else(|| {
        Failure::refused_configuration(crate::config::error::Error::Missing {
            key: String::from("audit"),
        })
    })?;
    Recording::open_job(audit)
        .map_err(|error| Failure::from(error).with_context("the access record lane does not open"))
}

/// Delivers `job`'s records within the bound `audit` gives, warning on
/// standard error about each record left for the next job.
#[expect(
    clippy::print_stderr,
    reason = "a command-line job warns its operator on standard error"
)]
pub async fn finish_job(job: Job, audit: Option<&AuditSettings>) {
    let bound = audit.map_or(std::time::Duration::ZERO, AuditSettings::delivery_bound);
    let waiting = job.deliver(bound).await;
    if waiting > 0 {
        eprintln!(
            "ferrotask: {waiting} access records wait in the job spool; the next job delivers them"
        );
    }
}

/// How often a job looks whether its spool is delivered.
const DELIVERY_CHECK: std::time::Duration = std::time::Duration::from_millis(100);

impl Recording {
    /// Opens the spool `serve` keeps under the spool directory and the
    /// repository `settings` name. Nothing is delivered until
    /// [`Recording::spawn`].
    ///
    /// # Errors
    ///
    /// Returns [`OpenError`] when the repository's client does not build or
    /// the spool cannot be opened.
    pub fn open(settings: &AuditSettings) -> Result<Self, OpenError> {
        private_directory(&settings.spool)?;
        Self::open_at(settings, &settings.spool.join(SERVE))
    }

    /// Opens the spool of a command-line job, `jobs` under the spool
    /// directory, held by this job alone, and the repository `settings`
    /// name.
    ///
    /// # Errors
    ///
    /// Returns [`OpenError`] when the repository's client does not build,
    /// the spool cannot be opened, or another job holds it.
    pub fn open_job(settings: &AuditSettings) -> Result<Job, OpenError> {
        private_directory(&settings.spool)?;
        let lock =
            std::fs::File::create(settings.spool.join(JOBS_LOCK)).map_err(OpenError::Lock)?;
        // NOTE: no specification governs this: our own design; an ihe-atna spool belongs to
        // one process, so a second job waits for none and is refused.
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => OpenError::Held,
            std::fs::TryLockError::Error(error) => OpenError::Lock(error),
        })?;
        Ok(Job {
            recording: Self::open_at(settings, &settings.spool.join(JOBS))?,
            _lock: lock,
        })
    }

    /// Opens the spool at `directory` and the repository `settings` name.
    fn open_at(settings: &AuditSettings, directory: &std::path::Path) -> Result<Self, OpenError> {
        let section = &settings.section;
        let client = OutboundClient::build(&section.endpoint, "audit.endpoint", &ServerTls)
            .map_err(|error| OpenError::Client(Box::new(error)))?;
        let feed = feed::repository(client, section.cleartext)
            .map_err(|error| OpenError::Client(Box::new(error)))?;
        let spool = Spool::open_for(directory, settings.bounds, Content::AuditEvents)
            .map_err(OpenError::Spool)?;
        let forwarder = Forwarder::fhir_feed(spool, feed);
        let host = NetworkAddress::host(&section.source_id);
        let observer = Observer {
            source_id: section.source_id.clone(),
            site: section.site.clone().filter(|site| !site.is_empty()),
            host: host.clone(),
            source_types: vec![SOURCE_APPLICATION_SERVER],
        };
        let recorder: Arc<dyn AuditRecorder> =
            Arc::new(SpoolRecorder::new(Arc::clone(&forwarder), observer));
        let sink: Arc<dyn AccessSink> = Arc::new(BalpSink::new(recorder, host));
        Ok(Self {
            forwarder,
            log: AccessLog::new(sink, settings.categories.clone()),
        })
    }

    /// Starts delivering the spool, oldest record first, until
    /// [`Recording::stop`].
    #[must_use]
    pub fn spawn(&self) -> tokio::task::JoinHandle<()> {
        tokio::spawn(Arc::clone(&self.forwarder).run())
    }

    /// Asks the delivery to end; a record not yet delivered stays in the
    /// spool for the next start.
    pub fn stop(&self) {
        self.forwarder.stop();
    }

    /// Returns what the spool holds and how its deliveries went.
    #[must_use]
    pub fn status(&self) -> Status {
        self.forwarder.status()
    }

    /// Returns the log every access is recorded through.
    #[must_use]
    pub fn log(&self) -> &AccessLog {
        &self.log
    }
}

/// Returns the outcome of an access that failed with `status`, when the
/// other side answered: `4xx` a minor failure, anything else serious.
#[must_use]
pub fn failed(status: Option<http::StatusCode>) -> Outcome {
    match status {
        Some(status) if status.is_client_error() => Outcome::MinorFailure,
        _ => Outcome::SeriousFailure,
    }
}

/// A sink that refuses every record, for a test whose lane records nothing.
#[cfg(test)]
struct Refusing;

#[cfg(test)]
#[async_trait::async_trait]
impl AccessSink for Refusing {
    async fn store(&self, _record: AccessRecord) -> Result<(), SinkError> {
        Err(SinkError("a test sink stores nothing".into()))
    }

    async fn reserve(&self) -> Result<Box<dyn Reservation>, SinkError> {
        Err(SinkError("a test sink stores nothing".into()))
    }
}

#[cfg(test)]
impl AccessLog {
    /// Returns a log whose sink refuses every record, for a test whose lane
    /// records nothing.
    pub(crate) fn refusing() -> Self {
        Self::new(Arc::new(Refusing), CategoryMap::default())
    }
}
