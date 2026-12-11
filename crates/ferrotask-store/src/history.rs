// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The append-only history (`docs/architecture.md` section 8.4).
//!
//! [`append`] writes one row of an instance's chain inside the caller's
//! transaction: it takes the instance's append lock, reads the chain head,
//! reads the database's clock, hashes the row with [`chain::hash`] and
//! inserts it, so the rows of one instance are gap-free and in commit order.
//! [`verify`] reads an instance's chain and checks it from its origin or
//! from the newest anchor. A task event's body is the canonical JSON of TP's
//! `TASK_EVENT_RECORD`, a plan event's that of `TASK_PLAN_EVENT_RECORD`
//! (TP §10.2), and an allocation's that of the PROC 2.0.0 draft's
//! `ALLOCATION_EVENT`. No specification governs the store: our own design.

use openehr_proc::draft::proc_2_0::history::allocation_event::AllocationEvent;
use openehr_proc::v1_7::task_planning::history::task_event_record::TaskEventRecord;
use openehr_proc::v1_7::task_planning::history::task_plan_event_record::TaskPlanEventRecord;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::chain::{self, ChainError, HASH_LEN, HashAlgorithm, Link, Start, StoredLink};

/// The first key of the two-key advisory lock each instance's appends take;
/// the second is a hash of the instance id.
pub const APPEND_LOCK: i32 = 0x4654_4849;

/// The kind of artefact an event belongs to (section 8.1), as the history
/// and the `retention` setting name it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ArtefactKind {
    /// A GDL2 guideline.
    Gdl2,
    /// A Task Planning plan.
    Tp,
}

impl ArtefactKind {
    /// Returns the kind as the history names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Gdl2 => "gdl2",
            Self::Tp => "tp",
        }
    }
}

/// A TP history event (TP §10.2).
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A `TASK_EVENT_RECORD`.
    Task(TaskEventRecord),
    /// A `TASK_PLAN_EVENT_RECORD`.
    Plan(TaskPlanEventRecord),
    /// An `ALLOCATION_EVENT` of the PROC 2.0.0 draft.
    Allocation(AllocationEvent),
}

/// The event kind of a task event's row.
pub const TASK_EVENT: &str = "task_event";
/// The event kind of a plan event's row.
pub const TASK_PLAN_EVENT: &str = "task_plan_event";
/// The event kind of an allocation's row.
pub const ALLOCATION_EVENT: &str = "allocation_event";
/// The event kind of a decision record's row (section 8.4), the one kind of
/// the `decision_record` table group.
pub const DECISION_RECORD: &str = "decision_record";

impl Event {
    /// Returns the row's event kind.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Task(_) => TASK_EVENT,
            Self::Plan(_) => TASK_PLAN_EVENT,
            Self::Allocation(_) => ALLOCATION_EVENT,
        }
    }

    /// Returns the canonical JSON of the record, the row's clear body.
    ///
    /// # Errors
    ///
    /// Returns the encoding failure.
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        match self {
            Self::Task(record) => serde_json::to_vec(record),
            Self::Plan(record) => serde_json::to_vec(record),
            Self::Allocation(event) => serde_json::to_vec(event),
        }
    }

    /// Reads a clear body of the row kind `kind`, or `None` for a kind that
    /// is no TP event.
    ///
    /// # Errors
    ///
    /// Returns the decoding failure.
    pub fn decode(kind: &str, body: &[u8]) -> Result<Option<Self>, serde_json::Error> {
        Ok(match kind {
            TASK_EVENT => Some(Self::Task(serde_json::from_slice(body)?)),
            TASK_PLAN_EVENT => Some(Self::Plan(serde_json::from_slice(body)?)),
            ALLOCATION_EVENT => Some(Self::Allocation(serde_json::from_slice(body)?)),
            _ => None,
        })
    }
}

/// A row's body as stored.
#[derive(Clone, PartialEq, Eq)]
pub enum Body {
    /// A body that resolves to no subject.
    Clear(Vec<u8>),
    /// A body sealed under an EHR's key (section 8.5); the store never sees
    /// the key.
    Sealed {
        /// The random id of the EHR's `subject_key` row.
        key_id: Uuid,
        /// The seal's algorithm id.
        seal_algorithm: &'static str,
        /// The sealed bytes.
        ciphertext: Vec<u8>,
    },
}

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Clear(bytes) => f.debug_struct("Clear").field("len", &bytes.len()).finish(),
            Self::Sealed {
                key_id,
                seal_algorithm,
                ciphertext,
            } => f
                .debug_struct("Sealed")
                .field("key_id", key_id)
                .field("seal_algorithm", seal_algorithm)
                .field("len", &ciphertext.len())
                .finish(),
        }
    }
}

/// One row to append.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The event kind.
    pub event_kind: String,
    /// The kind of artefact the event belongs to.
    pub artefact_kind: ArtefactKind,
    /// The data category its retention follows.
    pub data_category: String,
    /// The body.
    pub body: Body,
}

/// The head a row extends: its sequence number and chain hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    /// The sequence number.
    pub seq: i64,
    /// The chain hash.
    pub chain_hash: [u8; HASH_LEN],
}

/// A history write or check that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum HistoryError {
    /// A statement failed.
    #[error("a history statement failed")]
    Store(#[from] sqlx::Error),
    /// The chain does not verify, or a row cannot be hashed.
    #[error(transparent)]
    Chain(#[from] ChainError),
    /// A stored hash, key id or instance id has the wrong length.
    #[error("history row {seq} holds a malformed column")]
    Malformed {
        /// The row's sequence number.
        seq: i64,
        /// The length that is not a hash's.
        #[source]
        source: std::array::TryFromSliceError,
    },
    /// The instance's chain is at the largest sequence number.
    #[error("the history sequence is exhausted")]
    Exhausted,
}

/// Appends `record` to the chain of `instance_id` inside `tx`, and returns
/// the new head.
///
/// # Errors
///
/// Returns [`HistoryError`] when a statement fails, the row cannot be
/// hashed or the sequence is exhausted; the caller's transaction then
/// fails and nothing is stored.
pub async fn append(
    tx: &mut PgConnection,
    instance_id: Uuid,
    record: &Record,
) -> Result<Head, HistoryError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
        .bind(APPEND_LOCK)
        .bind(instance_id)
        .execute(&mut *tx)
        .await?;
    let last: Option<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT seq, chain_hash FROM history WHERE instance_id = $1 ORDER BY seq DESC LIMIT 1",
    )
    .bind(instance_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (seq, prev_hash) = match last {
        Some((seq, hash)) => (
            seq.checked_add(1).ok_or(HistoryError::Exhausted)?,
            Some(hash_of(&hash, seq)?),
        ),
        None => (0, None),
    };
    let recorded_at_micros: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM date_trunc('microseconds', clock_timestamp())) * 1000000)::bigint",
    )
    .fetch_one(&mut *tx)
    .await?;
    let (key_id, seal_algorithm, body) = match &record.body {
        Body::Clear(bytes) => (None, None, bytes.as_slice()),
        Body::Sealed {
            key_id,
            seal_algorithm,
            ciphertext,
        } => (Some(*key_id), Some(*seal_algorithm), ciphertext.as_slice()),
    };
    let algorithm = HashAlgorithm::Sha256.id();
    let link = Link {
        hash_algorithm: algorithm,
        instance_id: *instance_id.as_bytes(),
        seq,
        prev_hash,
        event_kind: &record.event_kind,
        recorded_at_micros,
        artefact_kind: record.artefact_kind.name(),
        data_category: &record.data_category,
        key_id: key_id.map(|key| *key.as_bytes()),
        seal_algorithm,
        body,
    };
    let chain_hash = chain::hash(&link)?;
    sqlx::query(
        "INSERT INTO history (instance_id, seq, event_kind, recorded_at, artefact_kind, \
         data_category, key_id, seal_algorithm, body, prev_hash, chain_hash, hash_algorithm) \
         VALUES ($1, $2, $3, 'epoch'::timestamptz + $4 * interval '1 microsecond', \
         $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(instance_id)
    .bind(seq)
    .bind(&record.event_kind)
    .bind(recorded_at_micros)
    .bind(record.artefact_kind.name())
    .bind(&record.data_category)
    .bind(key_id)
    .bind(seal_algorithm)
    .bind(body)
    .bind(prev_hash.as_ref().map(<[u8; HASH_LEN]>::as_slice))
    .bind(chain_hash.as_slice())
    .bind(algorithm)
    .execute(&mut *tx)
    .await?;
    Ok(Head { seq, chain_hash })
}

/// One stored row, as [`rows`] reads it.
#[derive(Clone, PartialEq, Eq)]
pub struct Row {
    /// The instance.
    pub instance_id: Uuid,
    /// The sequence number.
    pub seq: i64,
    /// The event kind.
    pub event_kind: String,
    /// The recording instant, in microseconds since the Unix epoch.
    pub recorded_at_micros: i64,
    /// The artefact kind as stored.
    pub artefact_kind: String,
    /// The data category.
    pub data_category: String,
    /// The EHR key id of a sealed body.
    pub key_id: Option<Uuid>,
    /// The seal algorithm of a sealed body.
    pub seal_algorithm: Option<String>,
    /// The body as stored.
    pub body: Vec<u8>,
    /// The previous row's chain hash.
    pub prev_hash: Option<[u8; HASH_LEN]>,
    /// The chain hash.
    pub chain_hash: [u8; HASH_LEN],
    /// The hash algorithm id.
    pub hash_algorithm: String,
}

impl std::fmt::Debug for Row {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Row")
            .field("instance_id", &self.instance_id)
            .field("seq", &self.seq)
            .field("event_kind", &self.event_kind)
            .field("hash_algorithm", &self.hash_algorithm)
            .finish_non_exhaustive()
    }
}

impl Row {
    /// Returns the row as its chain hashes it.
    #[must_use]
    pub fn link(&self) -> StoredLink<'_> {
        StoredLink {
            link: Link {
                hash_algorithm: &self.hash_algorithm,
                instance_id: *self.instance_id.as_bytes(),
                seq: self.seq,
                prev_hash: self.prev_hash,
                event_kind: &self.event_kind,
                recorded_at_micros: self.recorded_at_micros,
                artefact_kind: &self.artefact_kind,
                data_category: &self.data_category,
                key_id: self.key_id.map(|key| *key.as_bytes()),
                seal_algorithm: self.seal_algorithm.as_deref(),
                body: &self.body,
            },
            chain_hash: self.chain_hash,
        }
    }
}

type RawRow = (
    Uuid,
    i64,
    String,
    i64,
    String,
    String,
    Option<Uuid>,
    Option<String>,
    Vec<u8>,
    Option<Vec<u8>>,
    Vec<u8>,
    String,
);

fn hash_of(bytes: &[u8], seq: i64) -> Result<[u8; HASH_LEN], HistoryError> {
    <[u8; HASH_LEN]>::try_from(bytes).map_err(|source| HistoryError::Malformed { seq, source })
}

/// Returns the rows of the chain of `instance_id` in sequence order.
///
/// # Errors
///
/// Returns [`HistoryError`] when the read fails or a column is malformed.
pub async fn rows(pool: &PgPool, instance_id: Uuid) -> Result<Vec<Row>, HistoryError> {
    let raw: Vec<RawRow> = sqlx::query_as(
        "SELECT instance_id, seq, event_kind, \
         (extract(epoch FROM recorded_at) * 1000000)::bigint, artefact_kind, data_category, \
         key_id, seal_algorithm, body, prev_hash, chain_hash, hash_algorithm \
         FROM history WHERE instance_id = $1 ORDER BY seq",
    )
    .bind(instance_id)
    .fetch_all(pool)
    .await?;
    raw.into_iter()
        .map(
            |(
                instance_id,
                seq,
                event_kind,
                recorded_at_micros,
                artefact_kind,
                data_category,
                key_id,
                seal_algorithm,
                body,
                prev_hash,
                chain_hash,
                hash_algorithm,
            )| {
                Ok(Row {
                    instance_id,
                    seq,
                    event_kind,
                    recorded_at_micros,
                    artefact_kind,
                    data_category,
                    key_id,
                    seal_algorithm,
                    body,
                    prev_hash: prev_hash.map(|hash| hash_of(&hash, seq)).transpose()?,
                    chain_hash: hash_of(&chain_hash, seq)?,
                    hash_algorithm,
                })
            },
        )
        .collect()
}

/// Returns where the chain of `instance_id` starts: after the newest anchor
/// that covers its rows, or at its origin.
///
/// The anchor's signature is the signer's verifier's to check (section
/// 8.5); this reads its range and head hash.
///
/// # Errors
///
/// Returns [`HistoryError`] when the read fails or a column is malformed.
pub async fn start(pool: &PgPool, instance_id: Uuid) -> Result<Start, HistoryError> {
    let anchor: Option<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT last_seq, head_hash FROM history_anchor WHERE instance_id = $1 \
         ORDER BY last_seq DESC LIMIT 1",
    )
    .bind(instance_id)
    .fetch_optional(pool)
    .await?;
    Ok(match anchor {
        Some((last_seq, head_hash)) => Start::After {
            last_seq,
            head_hash: hash_of(&head_hash, last_seq)?,
        },
        None => Start::Origin,
    })
}

/// Verifies the chain of `instance_id` from where it starts, and returns
/// its head, or `None` for an instance with no rows and no anchor.
///
/// # Errors
///
/// Returns [`HistoryError::Chain`] when the chain does not verify, and
/// another [`HistoryError`] when the read fails.
pub async fn verify(pool: &PgPool, instance_id: Uuid) -> Result<Option<Head>, HistoryError> {
    let start = start(pool, instance_id).await?;
    let rows = rows(pool, instance_id).await?;
    let links: Vec<StoredLink<'_>> = rows.iter().map(Row::link).collect();
    Ok(chain::verify(&links, start)?.map(|(seq, chain_hash)| Head { seq, chain_hash }))
}
