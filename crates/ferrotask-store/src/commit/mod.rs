// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's commit points (`docs/architecture.md` sections 9.4 and
//! 25.8).
//!
//! An engine commit's intent is written with its deterministic key before
//! any CDR call: the EHR it goes to and the composition, each sealed under
//! the EHR's own key, so an erasure shreds them with the key. One key holds
//! one row, so writing an intent twice keeps the first. A point is claimed
//! by a lease ([`lease::claim`]): a short transaction names the claimant and the
//! instant the lease ends under `FOR UPDATE SKIP LOCKED` and commits, so
//! two replicas never attempt one point at once and no transaction is open
//! while the CDR is called. The outcome is recorded in a second
//! transaction that holds the lease ([`lease::leased`]) and ends it. A process
//! killed during the attempt leaves the point claimable once its lease
//! ends, and the next claim asks the CDR for the key first. A failed attempt keeps the CDR
//! status, the typed refusal class and the request id, never the CDR's
//! error body, and the instant of the next attempt the caller's backoff
//! chose; a point whose budget runs out moves to `commit pending`, which is
//! still claimed when its next attempt is due, and is never dropped. Every
//! attempt is a row of the point's own history chain, sealed under the
//! EHR's key. No specification governs this: our own design.

#[macro_use]
mod category;
#[macro_use]
mod claim;
pub mod decision;
pub mod erased;
pub mod lease;
pub mod waiting;

use category::{known, owner_kind};
use claim::claimed;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::halt::HaltError;
use crate::history::{self, BODY_COLUMN, Body, HistoryError, Record};
use crate::journal::JournalError;
use crate::seal::{SEAL_ALGORITHM, SealError, SubjectKey, random_id};

/// The event kind of a commit attempt in the point's history chain.
pub const COMMIT_ATTEMPT: &str = "commit_attempt";

/// The event kind of an operator's release or discard in the point's
/// history chain.
pub const COMMIT_DECISION: &str = "commit_decision";

/// The column the EHR id is sealed in.
pub const EHR_COLUMN: &str = "commit_point.ehr_id_sealed";

/// The column the composition is sealed in.
pub const COMPOSITION_COLUMN: &str = "commit_point.composition_sealed";

/// The column the committed version uid is sealed in.
pub const VERSION_COLUMN: &str = "commit_point.composition_uid_sealed";

/// The column the `UNATTENDED_ACT_RECORD` of a point keyed to a decision
/// record is sealed in.
pub const ACT_COLUMN: &str = "commit_point.act_sealed";

/// A commit point operation that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CommitPointError {
    /// A statement failed.
    #[error("a commit point statement failed")]
    Store(#[from] sqlx::Error),
    /// A value could not be sealed or opened.
    #[error("a commit point value could not be sealed or opened")]
    Seal(#[from] SealError),
    /// The point's subject key is gone, after an erasure.
    #[error("the commit point's subject key {0} is not available")]
    KeyUnavailable(Uuid),
    /// The point's subject key is wrapped under another key-encryption key
    /// than this replica holds.
    #[error("the commit point's subject key {0} is wrapped under another key-encryption key")]
    OtherKek(Uuid),
    /// The point's subject key does not unwrap: its row is damaged, or the
    /// key-encryption key has the right id and other bytes.
    #[error("the commit point's subject key {key_id} does not unwrap")]
    KeyUnopened {
        /// The subject key.
        key_id: Uuid,
        /// Why.
        #[source]
        source: SealError,
    },
    /// The key is held by a point of another execution.
    #[error("the commit key is held by a point of another execution")]
    OtherExecution,
    /// No point has that id.
    #[error("no commit point has that id")]
    Unknown,
    /// The attempt's history row was refused.
    #[error(transparent)]
    History(#[from] HistoryError),
    /// A delay does not fit an interval.
    #[error("a retry delay does not fit an interval")]
    Delay,
    /// A stored artefact hash is not 32 bytes.
    #[error("a stored artefact hash is not 32 bytes")]
    Hash,
    /// The point is not held, so no operator decides it.
    #[error("the commit point is not held")]
    NotHeld,
    /// A halt still holds the point's artefact: a decision waits for the
    /// lift (section 25.10).
    #[error("a halt still holds the commit point's artefact")]
    Halted,
    /// A decision records why it is taken.
    #[error("a commit point decision records why it is taken")]
    NoReason,
    /// The halts could not be read.
    #[error(transparent)]
    Halt(#[from] HaltError),
    /// The journal refused the decision.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// A decision entry could not be written or read.
    #[error("a commit point decision entry could not be written or read")]
    Entry(#[source] serde_json::Error),
    /// A stored state is none this build knows.
    #[error("a commit point holds an unknown state")]
    UnknownState,
    /// The decision record that owns the point is not held, so its data
    /// category is not known.
    #[error("the decision record of the commit point is not held")]
    NoDecision,
}

/// The state of a commit point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Written, and no attempt has reached an outcome.
    Intent,
    /// The CDR holds the composition under the key.
    Committed,
    /// The attempts ran out; the point waits for the next schedule or an
    /// operator (section 25.8).
    CommitPending,
    /// A halt holds the point (section 25.10).
    Held,
    /// An operator discarded the point after a halt.
    Discarded,
}

impl State {
    /// Returns the stored name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Intent => "intent",
            Self::Committed => "committed",
            Self::CommitPending => "commit pending",
            Self::Held => "held",
            Self::Discarded => "discarded",
        }
    }

    fn parse(stored: &str) -> Result<Self, CommitPointError> {
        Ok(match stored {
            "intent" => Self::Intent,
            "committed" => Self::Committed,
            "commit pending" => Self::CommitPending,
            "held" => Self::Held,
            "discarded" => Self::Discarded,
            _ => return Err(CommitPointError::UnknownState),
        })
    }
}

/// What an engine commit belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Owner<'a> {
    /// A work plan execution: a system task's output or a termination
    /// record.
    Execution(Uuid),
    /// The decision record of an unattended A2b `score` act, with the act's
    /// `UNATTENDED_ACT_RECORD` as canonical JSON, which joins the record's
    /// chain with its committed version once the CDR holds the composition
    /// (CDS 3.0.0 draft master03 and master10).
    Decision {
        /// The decision record's `uid`.
        uid: Uuid,
        /// The act record, its `committed_version` not yet set.
        act: &'a [u8],
        /// When the newest version the decision rests on was committed to
        /// the CDR; `None` when that is not known.
        caused_at: Option<jiff::Timestamp>,
    },
}

impl std::fmt::Debug for Owner<'_> {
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

/// An engine commit's intent.
#[derive(Clone, Copy)]
pub struct NewPoint<'a> {
    /// What it belongs to.
    pub owner: Owner<'a>,
    /// The content hash of the artefact that generated it: the decision
    /// module of an output, or the plan of a system task's output or a
    /// termination record, whose halt holds it (section 25.10).
    pub artefact_hash: &'a [u8; 32],
    /// The commit key, as `ENTRY.workflow_id` carries it.
    pub key: &'a str,
    /// The template the composition is built from.
    pub template_id: &'a str,
    /// The EHR the composition goes to.
    pub ehr_id: &'a str,
    /// The composition, as canonical JSON.
    pub composition: &'a [u8],
    /// The audit description: the decision record and the artefact hash
    /// (section 9.5).
    pub description: Option<&'a str>,
}

impl std::fmt::Debug for NewPoint<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewPoint")
            .field("owner", &self.owner)
            .field("key", &self.key)
            .field("composition_len", &self.composition.len())
            .finish_non_exhaustive()
    }
}

/// The foreign key that refuses a point under a destroyed subject key.
const KEY_HELD: &str = "commit_point_key_id_fkey";

/// Writes the intent `point` inside `tx`, sealed under `subject`, and
/// returns its id. An intent already written under the key keeps its row,
/// and its id is returned.
///
/// # Errors
///
/// Returns [`CommitPointError::OtherExecution`] when the key is held by a
/// point of another execution, [`CommitPointError::KeyUnavailable`] once an
/// erasure destroyed the key, [`CommitPointError::Seal`] when sealing fails
/// or no id can be drawn and [`CommitPointError::Store`] when a
/// statement fails.
pub async fn record(
    tx: &mut PgConnection,
    subject: &SubjectKey,
    point: &NewPoint<'_>,
) -> Result<Uuid, CommitPointError> {
    let (execution, decision, act, caused_at) = match point.owner {
        Owner::Execution(execution) => (Some(execution), None, None, None),
        Owner::Decision {
            uid,
            act,
            caused_at,
        } => (
            None,
            Some(uid),
            Some(subject.seal(ACT_COLUMN, act)?),
            caused_at.map(jiff::Timestamp::as_microsecond),
        ),
    };
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO commit_point (commit_id, execution_id, decision_uid, act_sealed, commit_key, \
         template_id, key_id, ehr_id_sealed, composition_sealed, description, commit_state, \
         seal_algorithm, artefact_hash, caused_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'intent', $11, $12, \
           timestamptz 'epoch' + $13 * interval '1 microsecond') \
         ON CONFLICT (commit_key) DO NOTHING RETURNING commit_id",
    )
    .bind(random_id()?)
    .bind(execution)
    .bind(decision)
    .bind(act)
    .bind(point.key)
    .bind(point.template_id)
    .bind(subject.key_id())
    .bind(subject.seal(EHR_COLUMN, point.ehr_id.as_bytes())?)
    .bind(subject.seal(COMPOSITION_COLUMN, point.composition)?)
    .bind(point.description)
    .bind(SEAL_ALGORITHM)
    .bind(point.artefact_hash.as_slice())
    .bind(caused_at)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(refused) if refused.constraint() == Some(KEY_HELD) => {
            CommitPointError::KeyUnavailable(subject.key_id())
        }
        _ => error.into(),
    })?;
    if let Some(id) = inserted {
        return Ok(id);
    }
    let (id, held_execution, held_decision): (Uuid, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT commit_id, execution_id, decision_uid FROM commit_point WHERE commit_key = $1",
    )
    .bind(point.key)
    .fetch_one(&mut *tx)
    .await?;
    if (held_execution, held_decision) != (execution, decision) {
        return Err(CommitPointError::OtherExecution);
    }
    Ok(id)
}

/// Returns whether a point holds the commit key `key`, in any state.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails.
pub async fn key_held(pool: &PgPool, key: &str) -> Result<bool, CommitPointError> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM commit_point WHERE commit_key = $1)")
            .bind(key)
            .fetch_one(pool)
            .await?,
    )
}

/// A point claimed for an attempt, locked by the claiming transaction.
pub struct Claimed {
    /// The point's id.
    pub commit_id: Uuid,
    /// The work plan execution, for a point of one.
    pub execution: Option<Uuid>,
    /// The decision record's `uid`, for a point of an unattended act.
    pub decision: Option<Uuid>,
    /// The commit key.
    pub key: String,
    /// The template the composition is built from.
    pub template_id: String,
    /// The content hash of the artefact that generated it.
    pub artefact_hash: [u8; 32],
    /// The state it was claimed in.
    pub state: State,
    /// The attempts made before this one.
    pub attempts: i32,
    /// The audit description.
    pub description: Option<String>,
    key_id: Uuid,
    seal_algorithm: String,
    ehr_id_sealed: Vec<u8>,
    composition_sealed: Vec<u8>,
    act_sealed: Option<Vec<u8>>,
    data_category: Option<String>,
    /// Whether the CDR's silence on the key proves nothing: the point, its
    /// execution or the newest version its decision rests on is older than a
    /// restore, and no operator has released the point since that restore.
    ///
    /// The lost window may have committed under the key (`docs/architecture.md`
    /// section 9.4).
    pub restored: bool,
}

impl std::fmt::Debug for Claimed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Claimed")
            .field("commit_id", &self.commit_id)
            .field("key", &self.key)
            .field("state", &self.state)
            .field("attempts", &self.attempts)
            .finish_non_exhaustive()
    }
}

/// A claimed point's sealed values, opened.
pub struct Opened {
    /// The key the point is sealed under, which seals its outcome.
    pub subject: SubjectKey,
    /// The EHR id.
    pub ehr_id: Zeroizing<Vec<u8>>,
    /// The composition, as canonical JSON.
    pub composition: Zeroizing<Vec<u8>>,
    /// The `UNATTENDED_ACT_RECORD` of a point keyed to a decision record.
    pub act: Option<Zeroizing<Vec<u8>>>,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened").finish_non_exhaustive()
    }
}

/// The columns a claim reads.
type ClaimRow = (
    Uuid,
    Option<Uuid>,
    Option<Uuid>,
    Vec<u8>,
    String,
    String,
    String,
    i32,
    Option<String>,
    Uuid,
    String,
    Vec<u8>,
    Vec<u8>,
    Option<Vec<u8>>,
    Option<String>,
    bool,
);

/// Locks the point `commit_id` inside `tx`, whatever its state, for an
/// operator's decision.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails and
/// [`CommitPointError::UnknownState`] for a state this build does not know.
pub async fn lock(
    tx: &mut PgConnection,
    commit_id: Uuid,
) -> Result<Option<Claimed>, CommitPointError> {
    let row: Option<ClaimRow> = sqlx::query_as(concat!(
        "SELECT commit_id, execution_id, decision_uid, artefact_hash, commit_key, template_id, \
         commit_state, attempts, description, key_id, seal_algorithm, ehr_id_sealed, \
         composition_sealed, act_sealed, ",
        category_column!("2"),
        ", ",
        restored_column!(),
        " FROM commit_point WHERE commit_id = $1 FOR UPDATE"
    ))
    .bind(commit_id)
    .bind(history::DECISION_RECORD)
    .fetch_optional(&mut *tx)
    .await?;
    row.map(claimed).transpose()
}

/// Records inside `tx` that the CDR holds the point's composition at
/// `version`, sealed under `subject`.
///
/// # Errors
///
/// Returns [`CommitPointError::Unknown`] when no point has the id,
/// [`CommitPointError::Seal`] when sealing fails and
/// [`CommitPointError::Store`] when a statement fails.
pub async fn committed(
    tx: &mut PgConnection,
    subject: &SubjectKey,
    commit_id: Uuid,
    version: &str,
) -> Result<(), CommitPointError> {
    let updated = sqlx::query(
        "UPDATE commit_point SET commit_state = 'committed', composition_uid_sealed = $2, \
         attempts = attempts + 1, cdr_status = NULL, refusal_class = NULL, request_id = NULL, \
         claimed_by = NULL, claimed_until = NULL, \
         updated_at = clock_timestamp() WHERE commit_id = $1",
    )
    .bind(commit_id)
    .bind(subject.seal(VERSION_COLUMN, version.as_bytes())?)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(CommitPointError::Unknown);
    }
    Ok(())
}

/// What a failed attempt kept: never the CDR's error body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Failure<'a> {
    /// The status the CDR answered, when it answered.
    pub status: Option<u16>,
    /// The typed refusal class, for a refusal.
    pub class: Option<&'a str>,
    /// The request id sent, when a request was sent.
    pub request_id: Option<&'a str>,
}

/// When a failed point is attempted again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Within its budget, after the delay: it stays in its state.
    Retry(std::time::Duration),
    /// Its budget ran out: it moves to `commit pending` and is attempted
    /// again after the delay, on the next schedule.
    Pending(std::time::Duration),
}

/// Records inside `tx` a failed attempt of the point and when it is
/// attempted again.
///
/// # Errors
///
/// Returns [`CommitPointError::Unknown`] when no point has the id,
/// [`CommitPointError::Delay`] for a delay no interval holds and
/// [`CommitPointError::Store`] when a statement fails.
pub async fn failed(
    tx: &mut PgConnection,
    commit_id: Uuid,
    failure: &Failure<'_>,
    next: Next,
) -> Result<(), CommitPointError> {
    let (pending, delay) = match next {
        Next::Retry(delay) => (false, delay),
        Next::Pending(delay) => (true, delay),
    };
    let micros = i64::try_from(delay.as_micros()).map_err(|_overflow| CommitPointError::Delay)?;
    let updated = sqlx::query(
        "UPDATE commit_point SET attempts = attempts + 1, cdr_status = $2, refusal_class = $3, \
         request_id = $4, updated_at = clock_timestamp(), claimed_by = NULL, claimed_until = NULL, \
         next_attempt_at = clock_timestamp() + make_interval(secs => $5::double precision / 1e6), \
         commit_state = CASE WHEN $6 THEN 'commit pending' ELSE commit_state END \
         WHERE commit_id = $1",
    )
    .bind(commit_id)
    .bind(failure.status.and_then(|status| i16::try_from(status).ok()))
    .bind(failure.class)
    .bind(failure.request_id)
    .bind(micros)
    .bind(pending)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(CommitPointError::Unknown);
    }
    Ok(())
}

/// Returns `stored` as an artefact hash.
fn hash32(stored: &[u8]) -> Result<[u8; 32], CommitPointError> {
    stored.try_into().map_err(|_not_32| CommitPointError::Hash)
}

/// Records inside `tx` that a halt holds the point `commit_id`: it moves to
/// `held`, keeping `failure` when its reconciliation by key could not run.
///
/// # Errors
///
/// Returns [`CommitPointError::Unknown`] when no point has the id and
/// [`CommitPointError::Store`] when the statement fails.
pub async fn hold(
    tx: &mut PgConnection,
    commit_id: Uuid,
    failure: &Failure<'_>,
) -> Result<(), CommitPointError> {
    let updated = sqlx::query(
        "UPDATE commit_point SET commit_state = 'held', cdr_status = $2, refusal_class = $3, \
         request_id = $4, claimed_by = NULL, claimed_until = NULL, \
         updated_at = clock_timestamp() WHERE commit_id = $1",
    )
    .bind(commit_id)
    .bind(failure.status.and_then(|status| i16::try_from(status).ok()))
    .bind(failure.class)
    .bind(failure.request_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(CommitPointError::Unknown);
    }
    Ok(())
}

/// Appends one attempt of the point `claimed` to its own history chain
/// inside `tx`: `record`, the attempt's canonical JSON, sealed under
/// `subject` and retained as the point's data category.
///
/// # Errors
///
/// Returns [`CommitPointError::NoDecision`] when the decision record that
/// owns the point is not held, [`CommitPointError::Seal`] when sealing
/// fails and [`CommitPointError::History`] when the row is refused.
pub async fn record_attempt(
    tx: &mut PgConnection,
    subject: &SubjectKey,
    claimed: &Claimed,
    record: &[u8],
) -> Result<(), CommitPointError> {
    let data_category = known(claimed.data_category.as_deref())?;
    // NOTE: docs/architecture.md section 25.8: every attempt is in the history; a point's attempts chain under its id, as a decision record does.
    history::append(
        tx,
        claimed.commit_id,
        &Record {
            event_kind: COMMIT_ATTEMPT.to_owned(),
            artefact_kind: owner_kind(claimed.decision),
            data_category,
            body: Body::Sealed {
                key_id: subject.key_id(),
                seal_algorithm: SEAL_ALGORITHM,
                ciphertext: subject.seal(BODY_COLUMN, record)?,
            },
        },
    )
    .await?;
    Ok(())
}

/// Makes the point `commit_id`, in `intent` or `commit pending`, due now:
/// an operator's retry (section 25.8). Returns whether a point waited.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails.
pub async fn retry_now(pool: &PgPool, commit_id: Uuid) -> Result<bool, CommitPointError> {
    let updated = sqlx::query(
        "UPDATE commit_point SET next_attempt_at = clock_timestamp(), \
         updated_at = clock_timestamp() WHERE commit_id = $1 \
         AND commit_state IN ('intent', 'commit pending')",
    )
    .bind(commit_id)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

/// Returns the templates of the points in `intent` or `commit pending`,
/// whose create scopes the committing token asks for.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the read fails.
pub async fn waiting_templates(
    pool: &PgPool,
) -> Result<std::collections::BTreeSet<String>, CommitPointError> {
    let templates: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT template_id FROM commit_point \
         WHERE commit_state IN ('intent', 'commit pending')",
    )
    .fetch_all(pool)
    .await?;
    Ok(templates.into_iter().collect())
}

/// A point as the operator sees it: no sealed value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    /// The point's id.
    pub commit_id: Uuid,
    /// The work plan execution, for a point of one.
    pub execution: Option<Uuid>,
    /// The decision record's `uid`, for a point of an unattended act.
    pub decision: Option<Uuid>,
    /// The commit key.
    pub key: String,
    /// The template the composition is built from.
    pub template_id: String,
    /// The state.
    pub state: State,
    /// The attempts made.
    pub attempts: i32,
    /// The status of the last failed attempt.
    pub cdr_status: Option<i16>,
    /// The refusal class of the last failed attempt.
    pub refusal_class: Option<String>,
    /// The request id of the last failed attempt.
    pub request_id: Option<String>,
    /// Whether the outcome's version is recorded.
    pub has_version: bool,
}

/// The columns a point read reads.
type PointRow = (
    Uuid,
    Option<Uuid>,
    Option<Uuid>,
    String,
    String,
    String,
    i32,
    Option<i16>,
    Option<String>,
    Option<String>,
    bool,
);

/// Reads the point `commit_id`.
///
/// # Errors
///
/// Returns [`CommitPointError::Unknown`] when no point has the id and
/// [`CommitPointError::Store`] when the read fails.
pub async fn point(pool: &PgPool, commit_id: Uuid) -> Result<Point, CommitPointError> {
    let row: Option<PointRow> = sqlx::query_as(
        "SELECT commit_id, execution_id, decision_uid, commit_key, template_id, commit_state, \
         attempts, cdr_status, refusal_class, request_id, composition_uid_sealed IS NOT NULL \
         FROM commit_point WHERE commit_id = $1",
    )
    .bind(commit_id)
    .fetch_optional(pool)
    .await?;
    let (
        commit_id,
        execution,
        decision,
        key,
        template_id,
        state,
        attempts,
        cdr_status,
        refusal_class,
        request_id,
        has_version,
    ) = row.ok_or(CommitPointError::Unknown)?;
    Ok(Point {
        commit_id,
        execution,
        decision,
        key,
        template_id,
        state: State::parse(&state)?,
        attempts,
        cdr_status,
        refusal_class,
        request_id,
        has_version,
    })
}

/// Reads the version uid the point `commit_id` committed, opened under
/// `subject`.
///
/// # Errors
///
/// Returns [`CommitPointError::Unknown`] when no point has the id or none
/// is recorded, [`CommitPointError::Seal`] when it does not open and
/// [`CommitPointError::Store`] when the read fails.
pub async fn version(
    pool: &PgPool,
    subject: &SubjectKey,
    commit_id: Uuid,
) -> Result<Zeroizing<Vec<u8>>, CommitPointError> {
    let row: Option<(Option<Vec<u8>>, String)> = sqlx::query_as(
        "SELECT composition_uid_sealed, seal_algorithm FROM commit_point WHERE commit_id = $1",
    )
    .bind(commit_id)
    .fetch_optional(pool)
    .await?;
    let Some((Some(sealed), algorithm)) = row else {
        return Err(CommitPointError::Unknown);
    };
    Ok(subject.open(VERSION_COLUMN, &algorithm, &sealed)?)
}
