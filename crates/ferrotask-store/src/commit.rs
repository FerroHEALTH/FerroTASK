// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's commit points (`docs/architecture.md` sections 9.4 and
//! 25.8).
//!
//! An engine commit's intent is written with its deterministic key before
//! any CDR call: the EHR it goes to and the composition, each sealed under
//! the EHR's own key, so an erasure shreds them with the key. One key holds
//! one row, so writing an intent twice keeps the first. A point is claimed
//! by a lease ([`claim`]): a short transaction names the claimant and the
//! instant the lease ends under `FOR UPDATE SKIP LOCKED` and commits, so
//! two replicas never attempt one point at once and no transaction is open
//! while the CDR is called. The outcome is recorded in a second
//! transaction that holds the lease ([`leased`]) and ends it. A process
//! killed during the attempt leaves the point claimable once its lease
//! ends, and the next claim asks the CDR for the key first. A failed attempt keeps the CDR
//! status, the typed refusal class and the request id, never the CDR's
//! error body, and the instant of the next attempt the caller's backoff
//! chose; a point whose budget runs out moves to `commit pending`, which is
//! still claimed when its next attempt is due, and is never dropped. Every
//! attempt is a row of the point's own history chain, sealed under the
//! EHR's key. No specification governs this: our own design.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use zeroize::Zeroizing;

use serde_json::value::RawValue;
use sqlx::{Postgres, Transaction};

use crate::halt::{HaltError, Halts, in_force};
use crate::history::{self, ArtefactKind, BODY_COLUMN, Body, HistoryError, Record};
use crate::journal::{Appended, EntryType, JournalError, JournalSigner, SinkView, append};
use crate::seal::{Kek, SEAL_ALGORITHM, SealError, SubjectKey, random_id};

/// The event kind of a commit attempt in the point's history chain.
pub const COMMIT_ATTEMPT: &str = "commit_attempt";

/// The event kind of an operator's release or discard in the point's
/// history chain.
pub const COMMIT_DECISION: &str = "commit_decision";

/// The data category an attempt's retention follows.
const DATA_CATEGORY: &str = "default";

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
    /// The point is sealed under a key this replica cannot unwrap: its row
    /// is gone, after an erasure, or wrapped under another key-encryption
    /// key.
    #[error("the commit point's subject key {0} is not available")]
    KeyUnavailable(Uuid),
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

/// Writes the intent `point` inside `tx`, sealed under `subject`, and
/// returns its id. An intent already written under the key keeps its row,
/// and its id is returned.
///
/// # Errors
///
/// Returns [`CommitPointError::OtherExecution`] when the key is held by a
/// point of another execution, [`CommitPointError::Seal`] when sealing
/// fails or no id can be drawn and [`CommitPointError::Store`] when a
/// statement fails.
pub async fn record(
    tx: &mut PgConnection,
    subject: &SubjectKey,
    point: &NewPoint<'_>,
) -> Result<Uuid, CommitPointError> {
    let (execution, decision, act) = match point.owner {
        Owner::Execution(execution) => (Some(execution), None, None),
        Owner::Decision { uid, act } => (None, Some(uid), Some(subject.seal(ACT_COLUMN, act)?)),
    };
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO commit_point (commit_id, execution_id, decision_uid, act_sealed, commit_key, \
         template_id, key_id, ehr_id_sealed, composition_sealed, description, commit_state, \
         seal_algorithm, artefact_hash) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'intent', $11, $12) \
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
    .fetch_optional(&mut *tx)
    .await?;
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

impl Claimed {
    /// Opens the point's EHR id and composition, unwrapping its key under
    /// `kek`.
    ///
    /// # Errors
    ///
    /// Returns [`CommitPointError::KeyUnavailable`] when the key's row is
    /// gone or wrapped under another key-encryption key,
    /// [`CommitPointError::Seal`] when a value does not open and
    /// [`CommitPointError::Store`] when a statement fails.
    pub async fn open(&self, tx: &mut PgConnection, kek: &Kek) -> Result<Opened, CommitPointError> {
        let row: Option<(Vec<u8>, String, String)> = sqlx::query_as(
            "SELECT wrapped_key, wrap_algorithm, kek_id FROM subject_key WHERE key_id = $1",
        )
        .bind(self.key_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((wrapped, algorithm, kek_id)) = row else {
            return Err(CommitPointError::KeyUnavailable(self.key_id));
        };
        if kek_id != kek.id() {
            return Err(CommitPointError::KeyUnavailable(self.key_id));
        }
        let subject = kek.unwrap_key(self.key_id, &algorithm, &wrapped)?;
        let ehr_id = subject.open(EHR_COLUMN, &self.seal_algorithm, &self.ehr_id_sealed)?;
        let composition = subject.open(
            COMPOSITION_COLUMN,
            &self.seal_algorithm,
            &self.composition_sealed,
        )?;
        let act = self
            .act_sealed
            .as_deref()
            .map(|sealed| subject.open(ACT_COLUMN, &self.seal_algorithm, sealed))
            .transpose()?;
        Ok(Opened {
            subject,
            ehr_id,
            composition,
            act,
        })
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
);

/// A lease on a claimed point: who holds it and until when, in
/// microseconds of the database clock since the epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease<'a> {
    /// The claimant that holds it.
    pub claimant: &'a str,
    /// When it ends.
    pub until: i64,
}

/// Claims up to `limit` points in `intent` or `commit pending` for
/// `claimant`, for `lease`, inside `tx`, and returns them with the instant
/// their lease ends; the caller commits `tx` before it calls the CDR.
///
/// A point is claimed when its next attempt is due or `halts` halts the
/// artefact that generated it, so a halt reaches it at once, and no lease
/// on it holds, the one due earliest first, skipping the points another
/// transaction holds and those in `attempted`, the points the caller has
/// already attempted in this pass.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails,
/// [`CommitPointError::Delay`] for a lease no interval holds and
/// [`CommitPointError::UnknownState`] for a state this build does not know.
pub async fn claim(
    tx: &mut PgConnection,
    (claimant, lease): (&str, std::time::Duration),
    limit: usize,
    attempted: &[Uuid],
    halts: &Halts,
) -> Result<(Vec<Claimed>, i64), CommitPointError> {
    let halted: Vec<Vec<u8>> = halts.artefacts.iter().map(|hash| hash.to_vec()).collect();
    let micros = i64::try_from(lease.as_micros()).map_err(|_overflow| CommitPointError::Delay)?;
    let until: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM date_trunc('milliseconds', clock_timestamp() \
           + make_interval(secs => $1::double precision / 1e6))) * 1000000)::bigint",
    )
    .bind(micros)
    .fetch_one(&mut *tx)
    .await?;
    let rows: Vec<ClaimRow> = sqlx::query_as(
        "UPDATE commit_point SET claimed_by = $1, \
           claimed_until = timestamptz 'epoch' + $2 * interval '1 microsecond' \
         WHERE commit_id IN ( \
           SELECT commit_id FROM commit_point WHERE commit_state IN ('intent', 'commit pending') \
           AND (next_attempt_at <= clock_timestamp() OR $3 OR artefact_hash = ANY($4)) \
           AND (claimed_until IS NULL OR claimed_until <= clock_timestamp()) \
           AND commit_id <> ALL($6) \
           ORDER BY next_attempt_at, commit_id LIMIT $5 FOR UPDATE SKIP LOCKED) \
         RETURNING commit_id, execution_id, decision_uid, artefact_hash, commit_key, template_id, \
         commit_state, attempts, description, key_id, seal_algorithm, ehr_id_sealed, \
         composition_sealed, act_sealed",
    )
    .bind(claimant)
    .bind(until)
    .bind(halts.all())
    .bind(halted)
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .bind(attempted)
    .fetch_all(&mut *tx)
    .await?;
    let mut claimed = rows
        .into_iter()
        .map(claimed)
        .collect::<Result<Vec<_>, _>>()?;
    claimed.sort_by_key(|point| point.commit_id);
    Ok((claimed, until))
}

/// Locks the point `commit_id` inside `tx` while `lease` holds it, and
/// returns whether it does; a point whose lease ended and was claimed
/// again, or whose state moved, is not the caller's to record.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails.
pub async fn leased(
    tx: &mut PgConnection,
    commit_id: Uuid,
    lease: Lease<'_>,
) -> Result<bool, CommitPointError> {
    let held: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM commit_point WHERE commit_id = $1 AND claimed_by = $2 \
         AND claimed_until = timestamptz 'epoch' + $3 * interval '1 microsecond' \
         AND commit_state IN ('intent', 'commit pending') FOR UPDATE",
    )
    .bind(commit_id)
    .bind(lease.claimant)
    .bind(lease.until)
    .fetch_optional(&mut *tx)
    .await?;
    Ok(held.is_some())
}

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
    let row: Option<ClaimRow> = sqlx::query_as(
        "SELECT commit_id, execution_id, decision_uid, artefact_hash, commit_key, template_id, \
         commit_state, attempts, description, key_id, seal_algorithm, ehr_id_sealed, \
         composition_sealed, act_sealed \
         FROM commit_point WHERE commit_id = $1 FOR UPDATE",
    )
    .bind(commit_id)
    .fetch_optional(&mut *tx)
    .await?;
    row.map(claimed).transpose()
}

/// Returns the claimed point a claim row holds.
fn claimed(row: ClaimRow) -> Result<Claimed, CommitPointError> {
    let (
        commit_id,
        execution,
        decision,
        artefact_hash,
        key,
        template_id,
        state,
        attempts,
        description,
        key_id,
        seal_algorithm,
        ehr_id_sealed,
        composition_sealed,
        act_sealed,
    ) = row;
    Ok(Claimed {
        commit_id,
        execution,
        decision,
        artefact_hash: hash32(&artefact_hash)?,
        key,
        template_id,
        state: State::parse(&state)?,
        attempts,
        description,
        key_id,
        seal_algorithm,
        ehr_id_sealed,
        composition_sealed,
        act_sealed,
    })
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

/// An operator's decision on a held point (section 25.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The point goes back to `intent` and is committed after the
    /// reconciliation of section 9.4.
    Release,
    /// The point is `discarded` and never committed.
    Discard,
}

impl Decision {
    /// Returns the decision as its journal entry names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Discard => "discard",
        }
    }
}

/// One operator decision on a held point: which, who and why.
#[derive(Debug, Clone, Copy)]
pub struct PointDecision<'a> {
    /// The point.
    pub commit_id: Uuid,
    /// The decision.
    pub decision: Decision,
    /// The subject of the person who decides.
    pub decided_by: &'a str,
    /// Why.
    pub reason: &'a str,
}

/// A commit point decision's journal entry; it names no subject.
#[derive(serde::Serialize, serde::Deserialize)]
struct DecisionEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    commit_id: Uuid,
    artefact_hash: String,
    decision: &'a str,
    decided_by: &'a str,
    reason: &'a str,
}

/// Writes `decided` with its journal entry and its history record inside
/// `tx`, checked against `view`, and returns the entry.
///
/// The point must be `held`, and no halt may hold its artefact any more: a
/// decision is taken only after the lift. A release puts the point back in
/// `intent`, due at once; a discard moves it to `discarded`. The caller
/// reconciles a discard by key first, since a point the CDR holds is
/// recorded as committed and never discarded (section 25.10).
///
/// # Errors
///
/// Returns [`CommitPointError::NoReason`] for an empty reason,
/// [`CommitPointError::Unknown`] when no point has the id,
/// [`CommitPointError::NotHeld`] for a point in another state,
/// [`CommitPointError::Halted`] while a halt holds its artefact,
/// [`CommitPointError::Journal`] when the journal refuses the entry, and
/// another [`CommitPointError`] when a statement fails; the caller's
/// transaction then fails and nothing is stored.
pub async fn decide(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    decided: PointDecision<'_>,
) -> Result<Appended, CommitPointError> {
    if decided.reason.trim().is_empty() {
        return Err(CommitPointError::NoReason);
    }
    let row: Option<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT commit_state, artefact_hash FROM commit_point WHERE commit_id = $1 FOR UPDATE",
    )
    .bind(decided.commit_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (state, artefact_hash) = row.ok_or(CommitPointError::Unknown)?;
    if State::parse(&state)? != State::Held {
        return Err(CommitPointError::NotHeld);
    }
    let artefact_hash = hash32(&artefact_hash)?;
    if in_force(tx).await?.halts(&artefact_hash) {
        return Err(CommitPointError::Halted);
    }
    let entry = RawValue::from_string(
        serde_json::to_string(&DecisionEntry {
            kind: EntryType::CommitPointDecision.name(),
            commit_id: decided.commit_id,
            artefact_hash: hex::encode(artefact_hash),
            decision: decided.decision.as_str(),
            decided_by: decided.decided_by,
            reason: decided.reason,
        })
        .map_err(CommitPointError::Entry)?,
    )
    .map_err(CommitPointError::Entry)?;
    let appended = append(tx, signer, &entry, view).await?;
    apply(tx, &decided, &appended.entry_hash).await?;
    Ok(appended)
}

/// Applies `decided`, under the journal entry `entry_hash`, to its point
/// and appends its history record.
async fn apply(
    tx: &mut PgConnection,
    decided: &PointDecision<'_>,
    entry_hash: &[u8; 32],
) -> Result<(), CommitPointError> {
    let state = match decided.decision {
        Decision::Release => State::Intent,
        Decision::Discard => State::Discarded,
    };
    sqlx::query(
        "UPDATE commit_point SET commit_state = $2, decided_by = $3, decision_reason = $4, \
         decision_entry = $5, next_attempt_at = clock_timestamp(), \
         updated_at = clock_timestamp() WHERE commit_id = $1",
    )
    .bind(decided.commit_id)
    .bind(state.as_str())
    .bind(decided.decided_by)
    .bind(decided.reason)
    .bind(entry_hash.as_slice())
    .execute(&mut *tx)
    .await?;
    let body = serde_json::to_vec(&DecisionRecord {
        decision: decided.decision.as_str(),
        decided_by: decided.decided_by,
        reason: decided.reason,
        journal_entry: hex::encode(entry_hash),
    })
    .map_err(CommitPointError::Entry)?;
    history::append(
        tx,
        decided.commit_id,
        &Record {
            event_kind: COMMIT_DECISION.to_owned(),
            artefact_kind: ArtefactKind::Tp,
            data_category: DATA_CATEGORY.to_owned(),
            body: Body::Clear(body),
        },
    )
    .await?;
    Ok(())
}

/// A decision as the point's history keeps it.
#[derive(serde::Serialize)]
struct DecisionRecord<'a> {
    decision: &'a str,
    decided_by: &'a str,
    reason: &'a str,
    journal_entry: String,
}

/// Applies the decision of a replayed journal entry, and returns whether a
/// held point took it.
///
/// The decision applies under its original entry `entry_hash`
/// (`docs/architecture.md` section 25.1, step 2). A point the restore lost
/// or already decided keeps its state, and the entry is recorded.
///
/// # Errors
///
/// Returns [`CommitPointError::Entry`] for an entry that does not read as
/// a decision and another [`CommitPointError`] when a statement fails.
pub async fn replay(
    tx: &mut PgConnection,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, CommitPointError> {
    let read: DecisionEntry<'_> =
        serde_json::from_str(entry.get()).map_err(CommitPointError::Entry)?;
    let decision = match read.decision {
        "release" => Decision::Release,
        "discard" => Decision::Discard,
        _ => return Err(CommitPointError::UnknownState),
    };
    let held: Option<String> =
        sqlx::query_scalar("SELECT commit_state FROM commit_point WHERE commit_id = $1 FOR UPDATE")
            .bind(read.commit_id)
            .fetch_optional(&mut *tx)
            .await?;
    if held.as_deref() != Some(State::Held.as_str()) {
        return Ok(false);
    }
    apply(
        tx,
        &PointDecision {
            commit_id: read.commit_id,
            decision,
            decided_by: read.decided_by,
            reason: read.reason,
        },
        entry_hash,
    )
    .await?;
    Ok(true)
}

/// Appends one attempt of the point `commit_id` to its own history chain
/// inside `tx`: `record`, the attempt's canonical JSON, sealed under
/// `subject`.
///
/// # Errors
///
/// Returns [`CommitPointError::Seal`] when sealing fails and
/// [`CommitPointError::History`] when the row is refused.
pub async fn record_attempt(
    tx: &mut PgConnection,
    subject: &SubjectKey,
    commit_id: Uuid,
    record: &[u8],
) -> Result<(), CommitPointError> {
    // NOTE: docs/architecture.md section 25.8: every attempt is in the history; a point's attempts chain under its id, as a decision record does.
    history::append(
        tx,
        commit_id,
        &Record {
            event_kind: COMMIT_ATTEMPT.to_owned(),
            artefact_kind: ArtefactKind::Tp,
            data_category: DATA_CATEGORY.to_owned(),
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

/// A held point as an operator sees it: no EHR id and no composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldPoint {
    /// The point's id.
    pub commit_id: Uuid,
    /// The content hash of the artefact that generated it.
    pub artefact_hash: Vec<u8>,
    /// The template its composition is of.
    pub template_id: String,
    /// The CDR's status on the attempt that held it, if any.
    pub cdr_status: Option<i16>,
    /// The refusal class of that attempt, if any.
    pub refusal_class: Option<String>,
    /// The request id that attempt sent, if any.
    pub request_id: Option<String>,
}

/// Returns every held point, by id (`docs/architecture.md` section 25.10).
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the read fails.
pub async fn held(pool: &PgPool) -> Result<Vec<HeldPoint>, CommitPointError> {
    type HeldRow = (
        Uuid,
        Vec<u8>,
        String,
        Option<i16>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<HeldRow> = sqlx::query_as(
        "SELECT commit_id, artefact_hash, template_id, cdr_status, refusal_class, request_id \
         FROM commit_point WHERE commit_state = 'held' ORDER BY commit_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(commit_id, artefact_hash, template_id, cdr_status, refusal_class, request_id)| {
                HeldPoint {
                    commit_id,
                    artefact_hash,
                    template_id,
                    cdr_status,
                    refusal_class,
                    request_id,
                }
            },
        )
        .collect())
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
