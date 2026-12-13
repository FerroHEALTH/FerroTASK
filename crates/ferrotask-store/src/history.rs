// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The append-only history (`docs/architecture.md` section 8.4).
//!
//! [`append`] writes one row of an instance's chain inside the caller's
//! transaction: it takes the instance's append lock, reads the chain head,
//! reads the database's clock, hashes the row with [`chain::hash`] and
//! inserts it, so the rows of one instance are gap-free and in commit order.
//! [`append_event`] writes one event of a work plan execution's history, the
//! PROC 2.0.0 draft's `EXECUTION_EVENT` as its canonical JSON: the row's
//! sequence number is the event's `sequence`, the event kind its class
//! name, an event that names an EHR is sealed under the subject's key, and
//! the `HISTORY_SEGMENT` records move with the appends. [`verify`] reads an
//! instance's chain and checks it from its origin or from the newest anchor.
//! No specification governs the row and its chain: our own design.

use ferrotask_engine::history::Pending;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::history_segment::HistorySegment;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::chain::{self, ChainError, HASH_LEN, HashAlgorithm, Link, ORIGIN, Start, StoredLink};
use crate::seal::{SEAL_ALGORITHM, SealError, SubjectKey};

/// The first key of the two-key advisory lock each instance's appends take;
/// the second is a hash of the instance id.
pub const APPEND_LOCK: i32 = 0x4654_4849;

/// The most events a `HISTORY_SEGMENT` holds (`Inv_size`).
// NOTE: PROC 2.0.0 draft, "History model, Rules" rule 2: a segment closes at the latest at 10,000 events.
pub const SEGMENT_EVENTS: i64 = 10_000;

/// The column a sealed history body is sealed for.
pub const BODY_COLUMN: &str = "history.body";

/// The kind of artefact an event belongs to (section 8.1), as the history
/// and the `retention` setting name it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ArtefactKind {
    /// A CDS 3.0.0 decision module.
    Cds,
    /// A Task Planning plan.
    Tp,
}

impl ArtefactKind {
    /// Returns the kind as the history names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cds => "cds",
            Self::Tp => "tp",
        }
    }
}

/// The event kind of a decision record's row (section 8.4), the one kind of
/// the `decision_record` table group.
pub const DECISION_RECORD: &str = "decision_record";

/// The event kinds of a work plan execution's history: the class name of
/// each concrete `EXECUTION_EVENT` of the PROC 2.0.0 draft.
pub const EVENT_KINDS: [&str; 11] = [
    "EXECUTION_STATUS_EVENT",
    "EXECUTION_UPDATED_EVENT",
    "WORK_PLAN_EXECUTION_CREATED_EVENT",
    "TASK_PLAN_EXECUTION_CREATED_EVENT",
    "TASK_TRANSITION_EVENT",
    "ITEM_EXECUTION_CREATED_EVENT",
    "ALLOCATION_EVENT",
    "DISPATCH_EVENT",
    "DECISION_EVENT",
    "CONTEXT_EVENT",
    "STRUCTURE_EVENT",
];

/// Returns the class name of `event`, the row's event kind.
#[must_use]
pub fn event_kind(event: &ExecutionEvent) -> &'static str {
    match event {
        ExecutionEvent::ExecutionStatusEvent(status) => match status.as_ref() {
            ExecutionStatusEvent::ExecutionStatusEvent(_) => "EXECUTION_STATUS_EVENT",
            ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(_) => {
                "WORK_PLAN_EXECUTION_CREATED_EVENT"
            }
            ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(_) => {
                "TASK_PLAN_EXECUTION_CREATED_EVENT"
            }
        },
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::TaskTransitionEvent(_) => "TASK_TRANSITION_EVENT",
            TaskTransitionEvent::ItemExecutionCreatedEvent(_) => "ITEM_EXECUTION_CREATED_EVENT",
        },
        ExecutionEvent::ExecutionUpdatedEvent(_) => "EXECUTION_UPDATED_EVENT",
        ExecutionEvent::AllocationEvent(_) => "ALLOCATION_EVENT",
        ExecutionEvent::DispatchEvent(_) => "DISPATCH_EVENT",
        ExecutionEvent::DecisionEvent(_) => "DECISION_EVENT",
        ExecutionEvent::ContextEvent(_) => "CONTEXT_EVENT",
        ExecutionEvent::StructureEvent(_) => "STRUCTURE_EVENT",
    }
}

/// Returns the `sequence` of `event`.
#[must_use]
pub fn sequence(event: &ExecutionEvent) -> i64 {
    match event {
        ExecutionEvent::ExecutionStatusEvent(status) => match status.as_ref() {
            ExecutionStatusEvent::ExecutionStatusEvent(data) => data.sequence,
            ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) => created.sequence,
            ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(created) => created.sequence,
        },
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::TaskTransitionEvent(data) => data.sequence,
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) => created.sequence,
        },
        ExecutionEvent::ExecutionUpdatedEvent(event) => event.sequence,
        ExecutionEvent::AllocationEvent(event) => event.sequence,
        ExecutionEvent::DispatchEvent(event) => event.sequence,
        ExecutionEvent::DecisionEvent(event) => event.sequence,
        ExecutionEvent::ContextEvent(event) => event.sequence,
        ExecutionEvent::StructureEvent(event) => event.sequence,
    }
}

/// Returns whether `event` names an EHR or the execution's subject.
///
/// Such an event is sealed under the subject's key (section 8.5): an
/// individual's work plan execution's creation (its `subject` and
/// `ehr_id`), an item execution's creation with an `ehr_id`,
/// a `focus` or `entries`, a transition with `entries` and a context change
/// with a `source_entry`, and an update of an execution's `based_on` or
/// `encounter`.
#[must_use]
pub fn names_a_subject(event: &ExecutionEvent) -> bool {
    match event {
        ExecutionEvent::ExecutionStatusEvent(status) => matches!(
            status.as_ref(),
            ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) if created.ehr_id.is_some()
        ),
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::TaskTransitionEvent(data) => data.entries.is_some(),
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) => {
                created.ehr_id.is_some() || created.focus.is_some() || created.entries.is_some()
            }
        },
        ExecutionEvent::ContextEvent(event) => event.source_entry.is_some(),
        ExecutionEvent::ExecutionUpdatedEvent(event) => {
            event.based_on.is_some() || event.encounter.is_some()
        }
        ExecutionEvent::AllocationEvent(_)
        | ExecutionEvent::DispatchEvent(_)
        | ExecutionEvent::DecisionEvent(_)
        | ExecutionEvent::StructureEvent(_) => false,
    }
}

/// Returns whether `event` ends the work plan execution `instance_id`: a
/// status event of that execution into a terminal `EXECUTION_STATUS`.
#[must_use]
pub fn ends_execution(event: &ExecutionEvent, instance_id: Uuid) -> bool {
    let ExecutionEvent::ExecutionStatusEvent(status) = event else {
        return false;
    };
    let (target, to) = match status.as_ref() {
        ExecutionStatusEvent::ExecutionStatusEvent(data) => (&data.target, &data.to_status),
        ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) => {
            (&created.target, &created.to_status)
        }
        ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(created) => {
            (&created.target, &created.to_status)
        }
    };
    target.value() == instance_id.to_string()
        && matches!(
            to,
            ExecutionStatus::Completed
                | ExecutionStatus::Cancelled
                | ExecutionStatus::Abandoned
                | ExecutionStatus::Failed
                | ExecutionStatus::EnteredInError
        )
}

/// Reads a clear body of the row kind `kind`: the event, or `None` for a
/// kind that is no `EXECUTION_EVENT`.
///
/// # Errors
///
/// Returns the decoding failure, which a body that is no event of its kind
/// gives.
pub fn decode(kind: &str, body: &[u8]) -> Result<Option<ExecutionEvent>, serde_json::Error> {
    if !EVENT_KINDS.contains(&kind) {
        return Ok(None);
    }
    let event: ExecutionEvent = serde_json::from_slice(body)?;
    if event_kind(&event) != kind {
        return Err(<serde_json::Error as serde::de::Error>::custom(
            "the body is an event of another kind than its row",
        ));
    }
    Ok(Some(event))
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
    /// The event's `sequence` is not the row's sequence number.
    #[error("an event with sequence {found} was built for row {expected}")]
    Sequence {
        /// The row's sequence number.
        expected: i64,
        /// The event's `sequence`.
        found: i64,
    },
    /// The event names an EHR or a subject and no subject key was given.
    #[error("an event that names a subject is never stored in the clear")]
    Unsealed,
    /// The event could not be sealed.
    #[error("the event could not be sealed")]
    Seal(#[from] SealError),
    /// The event could not be encoded.
    #[error("the event could not be encoded")]
    Encode(#[source] serde_json::Error),
    /// The chain holds rows outside the work plan execution's segments.
    #[error("history row {seq} has no history segment to go in")]
    Segment {
        /// The row's sequence number.
        seq: i64,
    },
}

/// How far before the last of `events` the first that `is` sits: appended
/// as one batch whose last event made a head, it takes the head's sequence
/// less this.
///
/// # Errors
///
/// Returns [`crate::execution::ExecutionError::Unrecorded`] when none of
/// `events` `is`.
pub(crate) fn from_end(
    events: &[Pending],
    is: impl Fn(&ExecutionEvent) -> bool,
) -> Result<i64, crate::execution::ExecutionError> {
    let at = events
        .iter()
        .position(|pending| is(pending.event()))
        .ok_or(crate::execution::ExecutionError::Unrecorded)?;
    let back = events.len().saturating_sub(at).saturating_sub(1);
    Ok(i64::try_from(back).unwrap_or(i64::MAX))
}

/// Whether `event` records a status move of the record `uid`.
pub(crate) fn moves_status_of(event: &ExecutionEvent, uid: Uuid) -> bool {
    matches!(event, ExecutionEvent::ExecutionStatusEvent(status)
        if matches!(status.as_ref(), ExecutionStatusEvent::ExecutionStatusEvent(data)
            if data.target.value() == uid.to_string()))
}

/// The newest row of `instance_id`'s history as a [`Head`], if it has one.
///
/// # Errors
///
/// Returns [`HistoryError`] when the read fails or the hash is malformed.
pub async fn last(tx: &mut PgConnection, instance_id: Uuid) -> Result<Option<Head>, HistoryError> {
    let last: Option<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT seq, chain_hash FROM history WHERE instance_id = $1 ORDER BY seq DESC LIMIT 1",
    )
    .bind(instance_id)
    .fetch_optional(&mut *tx)
    .await?;
    last.map(|(seq, hash)| {
        Ok(Head {
            seq,
            chain_hash: hash_of(&hash, seq)?,
        })
    })
    .transpose()
}

/// Takes the append lock of `instance_id` and returns the next row's
/// sequence number and the previous row's chain hash.
async fn next(
    tx: &mut PgConnection,
    instance_id: Uuid,
) -> Result<(i64, Option<[u8; HASH_LEN]>), HistoryError> {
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
    Ok(match last {
        Some((seq, hash)) => (
            seq.checked_add(1).ok_or(HistoryError::Exhausted)?,
            Some(hash_of(&hash, seq)?),
        ),
        None => (ORIGIN, None),
    })
}

/// Inserts `record` as row `seq` of `instance_id`'s chain after `prev_hash`.
async fn insert(
    tx: &mut PgConnection,
    instance_id: Uuid,
    seq: i64,
    prev_hash: Option<[u8; HASH_LEN]>,
    record: &Record,
) -> Result<Head, HistoryError> {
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
    let (seq, prev_hash) = next(tx, instance_id).await?;
    insert(tx, instance_id, seq, prev_hash, record).await
}

/// Where an event of a work plan execution goes.
#[derive(Clone, Copy)]
pub struct EventTarget<'a> {
    /// The work plan execution, whose id is the chain's instance id.
    pub instance_id: Uuid,
    /// The data category its retention follows.
    pub data_category: &'a str,
    /// The subject's key, which seals every event that names an EHR or the
    /// subject; `None` for a writer that holds no key, which then writes
    /// only events that name none.
    pub subject: Option<&'a SubjectKey>,
}

impl std::fmt::Debug for EventTarget<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventTarget")
            .field("instance_id", &self.instance_id)
            .field("data_category", &self.data_category)
            .field("sealed", &self.subject.is_some())
            .finish()
    }
}

/// Appends one event of the work plan execution `target.instance_id` inside
/// `tx`: `build` makes the event for the row's sequence number, which is
/// its `sequence`.
///
/// The event is sealed under `target.subject` when it names an EHR or the
/// subject ([`names_a_subject`]) and stored in the clear otherwise. The
/// segment that holds it is opened, or closed and its successor opened at
/// [`SEGMENT_EVENTS`], and an event that ends the execution closes it.
///
/// # Errors
///
/// Returns [`HistoryError::Sequence`] when the built event's `sequence` is
/// not the row's, [`HistoryError::Unsealed`] for an event that names a
/// subject with no key, [`HistoryError::Segment`] for a chain whose rows
/// lie outside its segments, and another [`HistoryError`] when a statement
/// fails; the caller's transaction then fails and nothing is stored.
pub async fn append_event<F>(
    tx: &mut PgConnection,
    target: EventTarget<'_>,
    build: F,
) -> Result<(Head, ExecutionEvent), HistoryError>
where
    F: FnOnce(i64) -> ExecutionEvent,
{
    let instance_id = target.instance_id;
    let (seq, prev_hash) = next(tx, instance_id).await?;
    let event = build(seq);
    let found = sequence(&event);
    if found != seq {
        return Err(HistoryError::Sequence {
            expected: seq,
            found,
        });
    }
    let clear = serde_json::to_vec(&event).map_err(HistoryError::Encode)?;
    let body = if names_a_subject(&event) {
        let subject = target.subject.ok_or(HistoryError::Unsealed)?;
        Body::Sealed {
            key_id: subject.key_id(),
            seal_algorithm: SEAL_ALGORITHM,
            ciphertext: subject.seal(BODY_COLUMN, &clear)?,
        }
    } else {
        Body::Clear(clear)
    };
    let record = Record {
        event_kind: event_kind(&event).to_owned(),
        artefact_kind: ArtefactKind::Tp,
        data_category: target.data_category.to_owned(),
        body,
    };
    let head = insert(tx, instance_id, seq, prev_hash, &record).await?;
    segment(tx, instance_id, seq, ends_execution(&event, instance_id)).await?;
    Ok((head, event))
}

/// Puts row `seq` of `instance_id` in its segment, opening and closing
/// segments as the draft's rule 2 says.
async fn segment(
    tx: &mut PgConnection,
    instance_id: Uuid,
    seq: i64,
    ends: bool,
) -> Result<(), HistoryError> {
    let open: Option<(Uuid, i64)> = sqlx::query_as(
        "SELECT segment_id, first_seq FROM history_segment \
         WHERE instance_id = $1 AND last_seq IS NULL",
    )
    .bind(instance_id)
    .fetch_optional(&mut *tx)
    .await?;
    let current = match open {
        Some((segment_id, first_seq)) if seq.checked_sub(first_seq) == Some(SEGMENT_EVENTS) => {
            close(tx, segment_id, seq - 1, false).await?;
            open_segment(tx, instance_id, seq, Some(segment_id)).await?
        }
        Some((segment_id, first_seq)) if first_seq <= seq => segment_id,
        Some(_) => return Err(HistoryError::Segment { seq }),
        None => {
            let last: Option<(Uuid, i64)> = sqlx::query_as(
                "SELECT segment_id, last_seq FROM history_segment \
                 WHERE instance_id = $1 ORDER BY first_seq DESC LIMIT 1",
            )
            .bind(instance_id)
            .fetch_optional(&mut *tx)
            .await?;
            match last {
                None if seq == ORIGIN => open_segment(tx, instance_id, seq, None).await?,
                Some((segment_id, last_seq)) if last_seq.checked_add(1) == Some(seq) => {
                    open_segment(tx, instance_id, seq, Some(segment_id)).await?
                }
                _ => return Err(HistoryError::Segment { seq }),
            }
        }
    };
    if ends {
        close(tx, current, seq, true).await?;
    }
    Ok(())
}

async fn open_segment(
    tx: &mut PgConnection,
    instance_id: Uuid,
    first_seq: i64,
    previous: Option<Uuid>,
) -> Result<Uuid, HistoryError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO history_segment (segment_id, instance_id, first_seq, previous_segment) \
         VALUES (gen_random_uuid(), $1, $2, $3) RETURNING segment_id",
    )
    .bind(instance_id)
    .bind(first_seq)
    .bind(previous)
    .fetch_one(&mut *tx)
    .await?)
}

async fn close(
    tx: &mut PgConnection,
    segment_id: Uuid,
    last_seq: i64,
    ends: bool,
) -> Result<(), HistoryError> {
    sqlx::query(
        "UPDATE history_segment SET last_seq = $2, ends_execution = $3 WHERE segment_id = $1",
    )
    .bind(segment_id)
    .bind(last_seq)
    .bind(ends)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Returns the `HISTORY_SEGMENT` records of the work plan execution
/// `instance_id` in sequence order, without their events, which [`rows`]
/// reads.
///
/// # Errors
///
/// Returns [`HistoryError::Store`] when the read fails.
pub async fn segments(
    pool: &PgPool,
    instance_id: Uuid,
) -> Result<Vec<HistorySegment>, HistoryError> {
    let raw: Vec<(Uuid, i64, Option<i64>, Option<Uuid>)> = sqlx::query_as(
        "SELECT segment_id, first_seq, last_seq, previous_segment FROM history_segment \
         WHERE instance_id = $1 ORDER BY first_seq",
    )
    .bind(instance_id)
    .fetch_all(pool)
    .await?;
    Ok(raw
        .into_iter()
        .map(
            |(uid, first_sequence, last_sequence, previous)| HistorySegment {
                uid: uid.into(),
                work_plan_execution: instance_id.into(),
                first_sequence,
                last_sequence,
                previous_segment: previous.map(Into::into),
                events: None,
            },
        )
        .collect())
}

/// The columns of a `history_segment` row.
type SegmentRow = (Uuid, Uuid, i64, Option<i64>, Option<Uuid>);

/// Reads the `HISTORY_SEGMENT` `segment_id` without its events, `None`
/// when there is none.
///
/// # Errors
///
/// Returns [`HistoryError::Store`] when the read fails.
pub async fn segment_of(
    pool: &PgPool,
    segment_id: Uuid,
) -> Result<Option<HistorySegment>, HistoryError> {
    let raw: Option<SegmentRow> = sqlx::query_as(
        "SELECT segment_id, instance_id, first_seq, last_seq, previous_segment \
         FROM history_segment WHERE segment_id = $1",
    )
    .bind(segment_id)
    .fetch_optional(pool)
    .await?;
    Ok(raw.map(
        |(uid, instance_id, first_sequence, last_sequence, previous)| HistorySegment {
            uid: uid.into(),
            work_plan_execution: instance_id.into(),
            first_sequence,
            last_sequence,
            previous_segment: previous.map(Into::into),
            events: None,
        },
    ))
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
    slice(pool, &Slice::all(instance_id)).await
}

/// A part of one instance's history: its rows from `first` to `last`, of
/// `kind` when one is named, in the clear or sealed under one of `keys`
/// when they are named, past `offset` and `fetch` at most.
#[derive(Debug, Clone, Copy)]
pub struct Slice<'a> {
    /// The instance.
    pub instance_id: Uuid,
    /// The first sequence.
    pub first: i64,
    /// The last sequence.
    pub last: i64,
    /// The event kind, any when `None`.
    pub kind: Option<&'a str>,
    /// The keys a sealed row is read under, every row when `None`.
    pub keys: Option<&'a [Uuid]>,
    /// The rows skipped.
    pub offset: i64,
    /// The rows returned at most, all when `None`.
    pub fetch: Option<i64>,
}

impl<'a> Slice<'a> {
    /// The rows of `instance_id` after the sequence `after` of `kind`.
    #[must_use]
    pub fn after(instance_id: Uuid, after: i64, kind: &'a str) -> Self {
        Self {
            first: after.saturating_add(1),
            kind: Some(kind),
            ..Self::all(instance_id)
        }
    }

    /// The rows of `instance_id` from `first` to `last` readable under
    /// `keys`, `offset` and `fetch` a page of them.
    #[must_use]
    pub fn page(
        instance_id: Uuid,
        (first, last): (i64, i64),
        keys: &'a [Uuid],
        (offset, fetch): (usize, Option<usize>),
    ) -> Self {
        let count = |rows: usize| i64::try_from(rows).unwrap_or(i64::MAX);
        Self {
            first,
            last,
            keys: Some(keys),
            offset: count(offset),
            fetch: fetch.map(count),
            ..Self::all(instance_id)
        }
    }

    /// Every row of `instance_id`.
    #[must_use]
    pub fn all(instance_id: Uuid) -> Self {
        Self {
            instance_id,
            first: i64::MIN,
            last: i64::MAX,
            kind: None,
            keys: None,
            offset: 0,
            fetch: None,
        }
    }
}

/// Returns the rows of `slice` in sequence order.
///
/// # Errors
///
/// Returns [`HistoryError`] when the read fails or a column is malformed.
pub async fn slice(pool: &PgPool, slice: &Slice<'_>) -> Result<Vec<Row>, HistoryError> {
    let raw: Vec<RawRow> = sqlx::query_as(
        "SELECT instance_id, seq, event_kind, \
         (extract(epoch FROM recorded_at) * 1000000)::bigint, artefact_kind, data_category, \
         key_id, seal_algorithm, body, prev_hash, chain_hash, hash_algorithm \
         FROM history WHERE instance_id = $1 AND seq BETWEEN $2 AND $3 \
         AND ($4::text IS NULL OR event_kind = $4) \
         AND ($5::uuid[] IS NULL OR key_id IS NULL OR key_id = ANY($5)) \
         ORDER BY seq OFFSET $6 LIMIT $7",
    )
    .bind(slice.instance_id)
    .bind(slice.first)
    .bind(slice.last)
    .bind(slice.kind)
    .bind(slice.keys)
    .bind(slice.offset)
    .bind(slice.fetch)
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

/// Returns the newest sequence of the history of `instance_id`, `0` for
/// none.
///
/// # Errors
///
/// Returns [`HistoryError`] when the read fails.
pub async fn newest(pool: &PgPool, instance_id: Uuid) -> Result<i64, HistoryError> {
    let mut conn = pool.acquire().await?;
    Ok(last(&mut conn, instance_id)
        .await?
        .map_or(0, |head| head.seq))
}

/// Returns the keys the sealed rows of `instance_id` are sealed under.
///
/// # Errors
///
/// Returns [`HistoryError`] when the read fails.
pub async fn key_ids(pool: &PgPool, instance_id: Uuid) -> Result<Vec<Uuid>, HistoryError> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT key_id FROM history WHERE instance_id = $1 AND key_id IS NOT NULL \
         ORDER BY key_id",
    )
    .bind(instance_id)
    .fetch_all(pool)
    .await?)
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
