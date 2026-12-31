// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The published-head sink: the append-only store outside the database
//! that holds the signed aggregate heads and the control-plane journal
//! (`docs/architecture.md` section 8.5).
//!
//! The sink is written in segments. A segment opens with its own
//! [`SegmentRecord`], every later record goes to the newest segment, and
//! segments expire whole, oldest first. The sink is a directory of files on
//! a file system that enforces append-only ([`file::FileSink`]) or a bucket
//! with object lock in compliance mode ([`object_lock::ObjectLockSink`]).
//! Neither deletes: no FerroTASK role holds a delete on the sink. The
//! caller serialises its appends under [`SINK_LOCK`]. No specification
//! governs this: our own design.

pub mod file;
pub mod object_lock;
pub mod record;

use std::path::PathBuf;

use crate::signed_time::SignedTime;
use crate::sink::file::FileSink;
use crate::sink::object_lock::ObjectLockSink;
use crate::sink::record::{HeadRecord, JournalRecord, Record, SegmentRecord};

/// The transaction-level advisory lock every publisher holds while it
/// appends to the sink and marks what it appended, so one writer appends
/// at a time (`docs/architecture.md` section 8.5, "The publisher").
pub const SINK_LOCK: i64 = 0x4654_534e_4b4c_4f01;

/// A sink operation that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SinkError {
    /// A file of the sink could not be read or written.
    #[error("the sink file {} could not be read or written", path.display())]
    Io {
        /// The file or directory.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// The object store could not be reached, or its answer not read.
    #[error("the object store could not be reached")]
    Transport(#[source] reqwest::Error),
    /// A request could not be built.
    #[error("the {operation} request could not be built")]
    Request {
        /// The S3 operation.
        operation: &'static str,
        /// Why.
        #[source]
        source: http::Error,
    },
    /// A request could not be signed.
    #[error("the {operation} request could not be signed")]
    Sign {
        /// The S3 operation.
        operation: &'static str,
        /// Why.
        #[source]
        source: reqsign_core::Error,
    },
    /// The object store refused a request.
    #[error("the object store answered {status} to {operation}")]
    Status {
        /// The S3 operation.
        operation: &'static str,
        /// Its status.
        status: http::StatusCode,
    },
    /// An object listing did not read.
    #[error("the object store's listing does not read")]
    List(#[source] quick_xml::DeError),
    /// An object's lock headers did not read.
    #[error("the lock of {key} does not read")]
    Retention {
        /// The object.
        key: String,
    },
    /// The sink's configuration breaks a rule.
    #[error("the sink configuration is refused: {rule}")]
    Config {
        /// The rule.
        rule: &'static str,
    },
    /// A record could not be written as a line.
    #[error("a sink record could not be encoded")]
    Encode(#[source] serde_json::Error),
    /// A record's place in the sink is taken.
    #[error("the sink already holds {key}")]
    Exists {
        /// The object.
        key: String,
    },
    /// No segment is open.
    #[error("the sink has no open segment")]
    NoSegment,
    /// A segment record was appended; a segment opens through
    /// `open_segment`.
    #[error("a segment record is written only by opening a segment")]
    SegmentRecord,
    /// A segment would open at or before the newest one.
    #[error("a segment opening at {opened_at} is not after the newest, opened at {newest}")]
    SegmentOrder {
        /// The newest segment's opening.
        newest: SignedTime,
        /// The refused opening.
        opened_at: SignedTime,
    },
    /// A segment does not start with its segment record.
    #[error("the sink segment {segment} does not start with its segment record")]
    SegmentStart {
        /// The segment's file or first object.
        segment: String,
    },
}

/// A record line the reader skipped: one a crash cut short, or one that is
/// no record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TornLine {
    /// The segment's file or the object.
    pub segment: String,
    /// The line's place in its segment, the segment record at 0.
    pub line: usize,
}

/// Every record of a sink, oldest first, with the lines it skipped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Records {
    /// The journal records and heads, segment records left out.
    pub records: Vec<Record>,
    /// The lines that are no record.
    pub torn: Vec<TornLine>,
}

impl Records {
    /// Returns the journal records, in sink order.
    pub fn journal(&self) -> impl Iterator<Item = &JournalRecord> {
        self.records.iter().filter_map(|record| match record {
            Record::Journal(journal) => Some(journal),
            Record::Head(_) | Record::Segment(_) => None,
        })
    }

    /// Returns the heads, in sink order.
    pub fn heads(&self) -> impl Iterator<Item = &HeadRecord> {
        self.records.iter().filter_map(|record| match record {
            Record::Head(head) => Some(head),
            Record::Journal(_) | Record::Segment(_) => None,
        })
    }
}

/// The configured published-head sink.
#[derive(Debug)]
pub enum Sink {
    /// Files in a directory on an append-only file system.
    File(FileSink),
    /// Objects in a bucket with object lock in compliance mode.
    ObjectLock(Box<ObjectLockSink>),
}

impl Sink {
    /// Opens a segment.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::SegmentOrder`] for an opening not after the
    /// newest segment's, and the backend's failure.
    pub async fn open_segment(&self, segment: SegmentRecord) -> Result<(), SinkError> {
        match self {
            Self::File(sink) => sink.open_segment(segment).await,
            Self::ObjectLock(sink) => sink.open_segment(segment).await,
        }
    }

    /// Appends `record` to the newest segment.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::SegmentRecord`] for a segment record,
    /// [`SinkError::NoSegment`] while no segment is open, and the backend's
    /// failure.
    pub async fn append(&self, record: &Record) -> Result<(), SinkError> {
        match self {
            Self::File(sink) => sink.append(record).await,
            Self::ObjectLock(sink) => sink.append(record).await,
        }
    }

    /// Returns every segment's opening record, oldest first.
    ///
    /// # Errors
    ///
    /// Returns the backend's failure.
    pub async fn segments(&self) -> Result<Vec<SegmentRecord>, SinkError> {
        match self {
            Self::File(sink) => sink.segments().await,
            Self::ObjectLock(sink) => sink.segments().await,
        }
    }

    /// Reads every record, oldest first.
    ///
    /// # Errors
    ///
    /// Returns the backend's failure.
    pub async fn records(&self) -> Result<Records, SinkError> {
        match self {
            Self::File(sink) => sink.records().await,
            Self::ObjectLock(sink) => sink.records().await,
        }
    }

    /// Returns the last record, a journal entry or a head, or `None` when the
    /// sink holds neither. It reads no other record that is whole, however
    /// many the sink holds.
    ///
    /// # Errors
    ///
    /// Returns the backend's failure.
    pub async fn last(&self) -> Result<Option<Record>, SinkError> {
        match self {
            Self::File(sink) => sink.last().await,
            Self::ObjectLock(sink) => sink.last().await,
        }
    }

    /// Returns the highest journal entry's sequence and hash, or `None`
    /// when the sink holds no journal entry.
    ///
    /// # Errors
    ///
    /// Returns the backend's failure.
    pub async fn highest_journal(&self) -> Result<Option<(i64, [u8; 32])>, SinkError> {
        Ok(self
            .records()
            .await?
            .journal()
            .max_by_key(|journal| journal.seq)
            .map(|journal| (journal.seq, journal.entry_hash)))
    }

    /// Returns the journal entry at `seq`, or `None` when the sink holds
    /// none there.
    ///
    /// # Errors
    ///
    /// Returns the backend's failure.
    pub async fn journal_at(&self, seq: i64) -> Result<Option<JournalRecord>, SinkError> {
        Ok(self
            .records()
            .await?
            .journal()
            .find(|journal| journal.seq == seq)
            .cloned())
    }

    /// Returns the newest head, or `None` when the sink holds none.
    ///
    /// # Errors
    ///
    /// Returns the backend's failure.
    pub async fn latest_head(&self) -> Result<Option<HeadRecord>, SinkError> {
        Ok(self.records().await?.heads().last().cloned())
    }
}
