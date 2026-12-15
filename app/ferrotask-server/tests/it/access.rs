// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The access record sinks the suite records through: one that keeps every
//! record in memory, and one with no room, which refuses every access.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ehds_logging::map::CategoryMap;
use ehds_logging::record::AccessRecord;
use ehds_logging::sink::{AccessSink, Reservation, SinkError};
use ferrotask_server::audit::AccessLog;
use ferrotask_server::audit::cdr::Recorder;

/// The CDR base URL every suite record names as its origin.
pub(crate) const ORIGIN: &str = "https://cdr.example.org/rest/openehr/v1/";

/// The client id every suite record names as the accessor.
pub(crate) const CLIENT: &str = "ferrotask-suite";

/// A sink that keeps every record it stores.
#[derive(Debug, Default)]
pub(crate) struct Memory(Arc<Mutex<Vec<AccessRecord>>>);

impl Memory {
    /// Returns the records stored so far.
    pub(crate) fn records(&self) -> Vec<AccessRecord> {
        self.0.lock().unwrap().clone()
    }
}

#[derive(Debug)]
struct Place(Arc<Mutex<Vec<AccessRecord>>>);

#[async_trait::async_trait]
impl Reservation for Place {
    async fn store(self: Box<Self>, record: AccessRecord) -> Result<(), SinkError> {
        self.0.lock().unwrap().push(record);
        Ok(())
    }
}

#[async_trait::async_trait]
impl AccessSink for Memory {
    async fn store(&self, record: AccessRecord) -> Result<(), SinkError> {
        self.0.lock().unwrap().push(record);
        Ok(())
    }

    async fn reserve(&self) -> Result<Box<dyn Reservation>, SinkError> {
        Ok(Box::new(Place(Arc::clone(&self.0))))
    }
}

/// A sink with no room for a record.
#[derive(Debug, Default)]
pub(crate) struct Full;

#[async_trait::async_trait]
impl AccessSink for Full {
    async fn store(&self, _record: AccessRecord) -> Result<(), SinkError> {
        Err(SinkError("the sink is full".into()))
    }

    async fn reserve(&self) -> Result<Box<dyn Reservation>, SinkError> {
        Err(SinkError("the sink is full".into()))
    }
}

/// Returns a log over a memory sink, and the sink.
pub(crate) fn memory() -> (AccessLog, Arc<Memory>) {
    let sink = Arc::new(Memory::default());
    let stored: Arc<dyn AccessSink> = Arc::<Memory>::clone(&sink);
    let log = AccessLog::new(
        stored,
        CategoryMap::declare(&[], &BTreeMap::new(), &BTreeMap::new()).unwrap(),
    );
    (log, sink)
}

/// Returns a log whose sink has no room.
pub(crate) fn full() -> AccessLog {
    AccessLog::new(
        Arc::new(Full),
        CategoryMap::declare(&[], &BTreeMap::new(), &BTreeMap::new()).unwrap(),
    )
}

/// Returns the recorder of the suite's service identity over `log`.
pub(crate) fn recorder(log: &AccessLog) -> Recorder {
    Recorder::new(log.clone(), ferrotask_server::audit::system(CLIENT), || {
        Some(url::Url::parse(ORIGIN).unwrap())
    })
}

/// A job spool directory and the `[audit]` table that names it, with an
/// audit record repository nothing listens at, so every record stays in
/// the spool for the suite to count.
pub(crate) struct Spool {
    directory: tempfile::TempDir,
}

impl Spool {
    /// Makes an empty spool directory.
    pub(crate) fn new() -> Self {
        Self {
            directory: tempfile::tempdir().unwrap(),
        }
    }

    /// The `[audit]` table, which goes before `[journal.sink]`.
    pub(crate) fn table(&self) -> String {
        format!(
            "[audit]\nspool_dir = {:?}\n[audit.endpoint]\nurl = \"https://127.0.0.1:9/fhir\"\n\
             timeout = \"1s\"\n[audit.endpoint.retry]\nmax_backoff = \"1s\"\n",
            self.directory.path().join("spool").display().to_string()
        )
    }

    /// The records a job left waiting in the job spool.
    pub(crate) fn waiting(&self) -> usize {
        ihe_atna::atna::spool::Spool::open_for(
            &self.directory.path().join("spool").join("jobs"),
            ihe_atna::atna::spool::Bounds {
                max_messages: 100,
                max_bytes: 1 << 20,
                write_timeout: std::time::Duration::from_secs(1),
            },
            ihe_atna::atna::spool::Content::AuditEvents,
        )
        .unwrap()
        .depth()
        .waiting()
    }
}

/// Returns `record` as the BALP `AuditEvent` the lane writes, as text.
pub(crate) fn written(record: &AccessRecord) -> String {
    use ihe_atna::balp::{NetworkAddress, Observer, SOURCE_APPLICATION_SERVER};
    use secrecy::ExposeSecret;
    let observer = Observer {
        source_id: String::from("ferrotask"),
        site: None,
        host: NetworkAddress::host("ferrotask"),
        source_types: vec![SOURCE_APPLICATION_SERVER],
    };
    let bytes = ehds_logging::balp::exchange(record, &NetworkAddress::host("ferrotask"))
        .audit_event(&observer)
        .unwrap()
        .into_bytes();
    String::from_utf8(bytes.expose_secret().to_vec()).unwrap()
}

/// A sink that reserves a place and then loses every record stored in it.
#[derive(Debug, Default)]
pub(crate) struct Lost;

#[derive(Debug)]
struct Vanishing;

#[async_trait::async_trait]
impl Reservation for Vanishing {
    async fn store(self: Box<Self>, _record: AccessRecord) -> Result<(), SinkError> {
        Err(SinkError("the record was lost".into()))
    }
}

#[async_trait::async_trait]
impl AccessSink for Lost {
    async fn store(&self, _record: AccessRecord) -> Result<(), SinkError> {
        Err(SinkError("the record was lost".into()))
    }

    async fn reserve(&self) -> Result<Box<dyn Reservation>, SinkError> {
        Ok(Box::new(Vanishing))
    }
}

/// Returns a log whose sink reserves a place and loses the record.
pub(crate) fn lost() -> AccessLog {
    AccessLog::new(
        Arc::new(Lost),
        CategoryMap::declare(&[], &BTreeMap::new(), &BTreeMap::new()).unwrap(),
    )
}
