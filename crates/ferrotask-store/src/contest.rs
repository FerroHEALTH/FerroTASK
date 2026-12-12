// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A data subject's contest of an A2b output under GDPR Art 22(3) and the
//! reviewing role's outcome (`docs/architecture.md` sections 8.1, 8.5 and
//! 10.2).
//!
//! The controller's staff record the data subject's statement against one
//! decision record and mark one of its outputs contested ([`contest`]). The
//! statement joins the decision record as a history row on its chain,
//! sealed under the EHR's key, and the contest's journal entry carries the
//! same ciphertext, so an erasure shreds it in the store and the journal
//! alike. A contested `worklist_priority` pins every task the decision set
//! a value on and reverts each value still in place to the priority before
//! it ([`revert_contested`]). Each contest waits on the reviewing role's
//! worklist ([`open_contests`]) until the reviewer records the outcome
//! ([`review`]): a priority contest upheld or rejected, a score contest
//! upheld or superseded by the entry the reviewer committed, with the
//! reason sealed beside the statement. A contest and an outcome are
//! control-plane changes, each one transaction with its journal entry, and
//! the journal replay applies them again ([`replay`]). No specification
//! governs the store: our own design under GDPR Art 22(3).

use ferrotask_engine::automation::run::RevertCause;
use jiff::ZonedDateTime;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::history::{
    self, ArtefactKind, BODY_COLUMN, Body, DECISION_RECORD, HistoryError, Record,
};
use crate::journal::{Appended, EntryType, JournalError, JournalSigner, SinkView, append};
use crate::priority::{self, PriorityError, Reverting};
use crate::seal::{self, Kek, SEAL_ALGORITHM, SealError, SubjectKey};
use crate::subject::{SubjectError, key_by_id};

/// The history event kind of a contest on a decision record's chain.
pub const CONTEST_EVENT: &str = "contest";

/// The history event kind of a reviewer's outcome on a decision record's
/// chain.
pub const OUTCOME_EVENT: &str = "contest_outcome";

/// The A2b output a contest names (CDS 3.0.0 draft master03, the two
/// unattended acts).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Output {
    /// A `worklist_priority` the decision set on the subject's tasks.
    WorklistPriority,
    /// A `score` the decision committed.
    Score,
}

impl Output {
    /// Returns the output as the store names it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::WorklistPriority => "worklist_priority",
            Self::Score => "score",
        }
    }

    fn of(code: &str) -> Result<Self, ContestError> {
        match code {
            "worklist_priority" => Ok(Self::WorklistPriority),
            "score" => Ok(Self::Score),
            _ => Err(ContestError::Stored),
        }
    }
}

/// The reviewing role's outcome on a contest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The contest is upheld.
    Upheld,
    /// The contested priority stands.
    Rejected,
    /// The contested score stands, superseded by the entry whose version
    /// uid this is, which the reviewer committed under their own identity.
    Superseded(String),
}

impl Outcome {
    /// Returns the outcome as the store names it.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Upheld => "upheld",
            Self::Rejected => "rejected",
            Self::Superseded(_) => "superseded",
        }
    }

    /// Whether a contest of `output` admits this outcome.
    const fn fits(&self, output: Output) -> bool {
        matches!(
            (self, output),
            (Self::Upheld, _)
                | (Self::Rejected, Output::WorklistPriority)
                | (Self::Superseded(_), Output::Score)
        )
    }

    fn superseding(&self) -> Option<&str> {
        match self {
            Self::Superseded(entry) => Some(entry),
            Self::Upheld | Self::Rejected => None,
        }
    }
}

/// A contest step that was refused or failed; its transaction commits
/// nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ContestError {
    /// No decision record is stored under the id.
    #[error("no decision record is stored under the id")]
    UnknownDecision,
    /// An erasure destroyed the key the decision record is sealed under.
    #[error("the decision record's subject is erased")]
    Erased,
    /// The decision set no priority, so it has none to contest.
    #[error("the decision set no worklist priority")]
    NoPriority,
    /// The output of this decision is contested already.
    #[error("the output is contested already")]
    Contested,
    /// No contest is stored under the id.
    #[error("no contest is stored under the id")]
    UnknownContest,
    /// The contest has its outcome already.
    #[error("the contest has its outcome already")]
    Reviewed,
    /// The outcome does not fit the contested output.
    #[error("a {outcome} outcome does not fit a contest of {output:?}")]
    Unfitting {
        /// The outcome.
        outcome: &'static str,
        /// The contested output.
        output: Output,
    },
    /// A priority revert or pin failed.
    #[error(transparent)]
    Priority(#[from] PriorityError),
    /// The statement or the reason could not be sealed or opened.
    #[error(transparent)]
    Seal(#[from] SealError),
    /// The subject key could not be read.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// The history refused a row.
    #[error(transparent)]
    History(#[from] HistoryError),
    /// The journal refused the change.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// A journal entry or a sealed body could not be framed or read.
    #[error("a contest entry could not be framed or read")]
    Entry(#[source] serde_json::Error),
    /// A stored row or a replayed entry is out of its form.
    #[error("a stored contest is out of its form")]
    Stored,
    /// A statement failed.
    #[error("a contest statement failed")]
    Store(#[from] sqlx::Error),
}

/// The decision record a contest names: its key and data category.
struct Decision {
    key_id: Uuid,
    data_category: String,
}

/// Reads the decision record `uid` inside `tx`.
async fn decision(tx: &mut PgConnection, uid: Uuid) -> Result<Decision, ContestError> {
    let row: Option<(Option<Uuid>, String)> = sqlx::query_as(
        "SELECT key_id, data_category FROM history WHERE instance_id = $1 AND event_kind = $2",
    )
    .bind(uid)
    .bind(DECISION_RECORD)
    .fetch_optional(&mut *tx)
    .await?;
    match row {
        Some((Some(key_id), data_category)) => Ok(Decision {
            key_id,
            data_category,
        }),
        Some((None, _)) => Err(ContestError::Stored),
        None => Err(ContestError::UnknownDecision),
    }
}

/// The subject key `key_id`, unwrapped under `kek`.
async fn key(tx: &mut PgConnection, key_id: Uuid, kek: &Kek) -> Result<SubjectKey, ContestError> {
    key_by_id(&mut *tx, key_id, kek)
        .await?
        .ok_or(ContestError::Erased)
}

/// What the history row of a contest holds, sealed.
#[derive(serde::Serialize, serde::Deserialize)]
struct ContestBody {
    contest: Uuid,
    output: Output,
    statement: String,
    recorded_by: String,
}

/// What the history row of an outcome holds, sealed.
#[derive(serde::Serialize, serde::Deserialize)]
struct OutcomeBody {
    contest: Uuid,
    outcome: String,
    superseding_entry: Option<String>,
    reviewer: String,
    reason: String,
}

/// A contest's journal entry.
#[derive(serde::Serialize, serde::Deserialize)]
struct ContestEntry {
    #[serde(rename = "type")]
    kind: String,
    contest: Uuid,
    decision_record: Uuid,
    output: Output,
    key_id: Uuid,
    seal_algorithm: String,
    data_category: String,
    body: String,
    by: String,
}

/// An outcome's journal entry.
#[derive(serde::Serialize, serde::Deserialize)]
struct OutcomeEntry {
    #[serde(rename = "type")]
    kind: String,
    contest: Uuid,
    decision_record: Uuid,
    outcome: String,
    superseding_entry: Option<String>,
    key_id: Uuid,
    seal_algorithm: String,
    data_category: String,
    body: String,
    by: String,
}

/// Frames and appends `entry` to the journal.
async fn journal<T: serde::Serialize>(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    entry: &T,
) -> Result<Appended, ContestError> {
    let framed = serde_json::to_string(entry)
        .and_then(RawValue::from_string)
        .map_err(ContestError::Entry)?;
    Ok(append(tx, signer, &framed, view).await?)
}

/// Appends a sealed row of `event_kind` to the decision record's chain.
async fn join(
    tx: &mut PgConnection,
    decision_record: Uuid,
    event_kind: &str,
    sealed: (Uuid, &str, Vec<u8>),
) -> Result<(), ContestError> {
    let (key_id, data_category, ciphertext) = sealed;
    history::append(
        tx,
        decision_record,
        &Record {
            event_kind: event_kind.to_owned(),
            artefact_kind: ArtefactKind::Cds,
            data_category: data_category.to_owned(),
            body: Body::Sealed {
                key_id,
                seal_algorithm: SEAL_ALGORITHM,
                ciphertext,
            },
        },
    )
    .await?;
    Ok(())
}

/// A contest to record: the data subject's statement against one output of
/// one decision record, recorded by a member of the controller's staff.
#[derive(Clone, Copy)]
pub struct Contesting<'a> {
    /// The decision record.
    pub decision_record: Uuid,
    /// The output contested.
    pub output: Output,
    /// The data subject's point of view.
    pub statement: &'a str,
    /// The token subject of the staff member who records it.
    pub by: &'a str,
    /// The instant of the contest.
    pub now: &'a ZonedDateTime,
    /// FerroTASK's service identity, the actor of a priority revert.
    pub service: &'a PartyProxy,
    /// The data category a priority revert's events follow.
    pub data_category: &'a str,
}

impl std::fmt::Debug for Contesting<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Contesting")
            .field("decision_record", &self.decision_record)
            .field("output", &self.output)
            .finish_non_exhaustive()
    }
}

/// A recorded contest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contested {
    /// The contest's id.
    pub contest: Uuid,
    /// Its journal entry.
    pub appended: Appended,
    /// The tasks it pinned, for a priority contest.
    pub pinned: Vec<Uuid>,
    /// The tasks whose contested value it set back.
    pub set_back: Vec<Uuid>,
}

/// Records a contest inside `tx` (section 10.2).
///
/// The statement is sealed under the key of the decision record's EHR,
/// unwrapped under `kek`, and joins the decision record's chain; the
/// journal entry carries the same ciphertext. A priority contest pins
/// every task the decision set a value on and reverts each value still in
/// place, with `source` `service` and the cause `contest`.
///
/// # Errors
///
/// Returns [`ContestError::UnknownDecision`] for an id no decision record
/// holds, [`ContestError::Erased`] for an erased subject,
/// [`ContestError::NoPriority`] for a priority contest of a decision that
/// set none, [`ContestError::Contested`] for an output contested already,
/// [`ContestError::Journal`] when the journal refuses the change, and
/// another [`ContestError`] when a read or write fails.
pub async fn contest(
    tx: &mut Transaction<'_, Postgres>,
    kek: &Kek,
    signer: &dyn JournalSigner,
    view: SinkView,
    contesting: &Contesting<'_>,
) -> Result<Contested, ContestError> {
    let uid = contesting.decision_record;
    let decision = decision(tx, uid).await?;
    let subject = key(tx, decision.key_id, kek).await?;
    let contested: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM contest WHERE decision_record = $1 AND output = $2)",
    )
    .bind(uid)
    .bind(contesting.output.code())
    .fetch_one(&mut **tx)
    .await?;
    if contested {
        return Err(ContestError::Contested);
    }
    if contesting.output == Output::WorklistPriority {
        let acted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM worklist_priority \
             WHERE decision_record = $1::text AND kind = 'value')",
        )
        .bind(uid)
        .fetch_one(&mut **tx)
        .await?;
        if !acted {
            return Err(ContestError::NoPriority);
        }
    }
    let id = seal::random_id()?;
    let body = serde_json::to_vec(&ContestBody {
        contest: id,
        output: contesting.output,
        statement: contesting.statement.to_owned(),
        recorded_by: contesting.by.to_owned(),
    })
    .map(Zeroizing::new)
    .map_err(ContestError::Entry)?;
    let ciphertext = subject.seal(BODY_COLUMN, &body)?;
    let entry = ContestEntry {
        kind: EntryType::Contest.name().to_owned(),
        contest: id,
        decision_record: uid,
        output: contesting.output,
        key_id: decision.key_id,
        seal_algorithm: SEAL_ALGORITHM.to_owned(),
        data_category: decision.data_category.clone(),
        body: hex::encode(&ciphertext),
        by: contesting.by.to_owned(),
    };
    let appended = journal(tx, signer, view, &entry).await?;
    let pinned = apply_contest(tx, &entry, ciphertext, &appended.entry_hash).await?;
    let set_back = revert_contested(
        tx,
        kek,
        Some(uid),
        &Reverts {
            now: contesting.now,
            service: contesting.service,
            data_category: contesting.data_category,
        },
    )
    .await?;
    Ok(Contested {
        contest: id,
        appended,
        pinned,
        set_back,
    })
}

/// Stores the contest `entry` with its sealed `ciphertext` inside `tx`
/// under its journal entry `entry_hash`: the row, the history row on the
/// decision record's chain and, for a priority, the pins.
async fn apply_contest(
    tx: &mut PgConnection,
    entry: &ContestEntry,
    ciphertext: Vec<u8>,
    entry_hash: &[u8; 32],
) -> Result<Vec<Uuid>, ContestError> {
    sqlx::query(
        "INSERT INTO contest (contest_id, decision_record, output, recorded_by, journal_entry) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(entry.contest)
    .bind(entry.decision_record)
    .bind(entry.output.code())
    .bind(&entry.by)
    .bind(entry_hash.as_slice())
    .execute(&mut *tx)
    .await?;
    join(
        tx,
        entry.decision_record,
        CONTEST_EVENT,
        (entry.key_id, &entry.data_category, ciphertext),
    )
    .await?;
    match entry.output {
        Output::WorklistPriority => {
            Ok(priority::pin_contested(tx, entry.decision_record, entry_hash).await?)
        }
        Output::Score => Ok(Vec::new()),
    }
}

/// Who writes the reverts of contested values, and when.
#[derive(Clone, Copy)]
pub struct Reverts<'a> {
    /// The instant of the reverts.
    pub now: &'a ZonedDateTime,
    /// FerroTASK's service identity, their actor.
    pub service: &'a PartyProxy,
    /// The data category their events follow.
    pub data_category: &'a str,
}

impl std::fmt::Debug for Reverts<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reverts").finish_non_exhaustive()
    }
}

/// Reverts inside `tx`, with the cause `contest`, every value of a
/// contested decision (of `decision` alone when one is named) that no
/// revert has followed yet; returns the tasks set back.
///
/// The contest calls it for its own decision, and the scheduler's sweep
/// calls it for every decision, so a contest the journal replay applied
/// again reverts too.
///
/// # Errors
///
/// Returns [`ContestError::Priority`] when a read or write fails; the
/// caller's transaction then commits nothing.
pub async fn revert_contested(
    tx: &mut PgConnection,
    kek: &Kek,
    decision: Option<Uuid>,
    reverts: &Reverts<'_>,
) -> Result<Vec<Uuid>, ContestError> {
    let values = priority::contested_values(tx, decision).await?;
    let mut set_back = Vec::new();
    for value in &values {
        let done = priority::revert(
            tx,
            kek,
            &Reverting {
                value,
                cause: RevertCause::Contest,
                now: reverts.now,
                service: reverts.service,
                data_category: reverts.data_category,
            },
        )
        .await?;
        if done == priority::Reverted::SetBack {
            set_back.push(value.task);
        }
    }
    Ok(set_back)
}

/// A contest on the reviewing role's worklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenContest {
    /// The contest's id.
    pub contest: Uuid,
    /// The decision record contested.
    pub decision_record: Uuid,
    /// The output contested.
    pub output: Output,
    /// When it was recorded, in microseconds since the Unix epoch.
    pub contested_at_micros: i64,
}

/// Returns every contest with no outcome yet, oldest first: the reviewing
/// role's worklist (section 10.2).
///
/// # Errors
///
/// Returns [`ContestError::Store`] when the read fails and
/// [`ContestError::Stored`] for a stored output out of its form.
pub async fn open_contests(conn: &mut PgConnection) -> Result<Vec<OpenContest>, ContestError> {
    let rows: Vec<(Uuid, Uuid, String, i64)> = sqlx::query_as(
        "SELECT c.contest_id, c.decision_record, c.output, \
           (extract(epoch FROM c.contested_at) * 1000000)::bigint \
         FROM contest c \
         WHERE NOT EXISTS (SELECT 1 FROM contest_outcome o WHERE o.contest_id = c.contest_id) \
         ORDER BY c.contested_at, c.contest_id",
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|(contest, decision_record, output, at)| {
            Ok(OpenContest {
                contest,
                decision_record,
                output: Output::of(&output)?,
                contested_at_micros: at,
            })
        })
        .collect()
}

/// Opens the statement of the contest `id` under the key of its EHR,
/// unwrapped under `kek`; `None` once an erasure shredded the key.
///
/// # Errors
///
/// Returns [`ContestError::UnknownContest`] for an id no contest holds, and
/// another [`ContestError`] when a read fails or the row does not open.
pub async fn statement(
    conn: &mut PgConnection,
    kek: &Kek,
    id: Uuid,
) -> Result<Option<Zeroizing<String>>, ContestError> {
    let decision_record: Uuid =
        sqlx::query_scalar("SELECT decision_record FROM contest WHERE contest_id = $1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(ContestError::UnknownContest)?;
    let rows: Vec<(Option<Uuid>, Option<String>, Vec<u8>)> = sqlx::query_as(
        "SELECT key_id, seal_algorithm, body FROM history \
         WHERE instance_id = $1 AND event_kind = $2 ORDER BY seq",
    )
    .bind(decision_record)
    .bind(CONTEST_EVENT)
    .fetch_all(&mut *conn)
    .await?;
    for (key_id, algorithm, body) in rows {
        let (Some(key_id), Some(algorithm)) = (key_id, algorithm) else {
            return Err(ContestError::Stored);
        };
        let Some(subject) = key_by_id(&mut *conn, key_id, kek).await? else {
            return Ok(None);
        };
        let opened = subject.open(BODY_COLUMN, &algorithm, &body)?;
        let read: ContestBody = serde_json::from_slice(&opened).map_err(ContestError::Entry)?;
        if read.contest == id {
            return Ok(Some(Zeroizing::new(read.statement)));
        }
    }
    Err(ContestError::Stored)
}

/// A reviewer's outcome to record.
#[derive(Clone, Copy)]
pub struct Reviewing<'a> {
    /// The contest.
    pub contest: Uuid,
    /// The outcome.
    pub outcome: &'a Outcome,
    /// The token subject of the reviewer.
    pub reviewer: &'a str,
    /// The reviewer's reason.
    pub reason: &'a str,
}

impl std::fmt::Debug for Reviewing<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reviewing")
            .field("contest", &self.contest)
            .field("outcome", &self.outcome.code())
            .finish_non_exhaustive()
    }
}

/// Records the reviewing role's outcome on a contest inside `tx` (section
/// 10.2).
///
/// The reason is sealed under the key of the decision record's EHR,
/// unwrapped under `kek`, and joins its chain; the journal entry carries
/// the same ciphertext. The outcome of a priority contest adds a `review`
/// row per pinned task, and the pins stay until a clinician clears them.
///
/// # Errors
///
/// Returns [`ContestError::UnknownContest`] for an id no contest holds,
/// [`ContestError::Reviewed`] for a contest with its outcome already,
/// [`ContestError::Unfitting`] for an outcome its output does not admit,
/// [`ContestError::Erased`] for an erased subject,
/// [`ContestError::Journal`] when the journal refuses the change, and
/// another [`ContestError`] when a read or write fails.
pub async fn review(
    tx: &mut Transaction<'_, Postgres>,
    kek: &Kek,
    signer: &dyn JournalSigner,
    view: SinkView,
    reviewing: &Reviewing<'_>,
) -> Result<Appended, ContestError> {
    let row: Option<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT c.decision_record, c.output, \
           EXISTS (SELECT 1 FROM contest_outcome o WHERE o.contest_id = c.contest_id) \
         FROM contest c WHERE c.contest_id = $1 FOR UPDATE",
    )
    .bind(reviewing.contest)
    .fetch_optional(&mut **tx)
    .await?;
    let (uid, output, reviewed) = row.ok_or(ContestError::UnknownContest)?;
    let output = Output::of(&output)?;
    if reviewed {
        return Err(ContestError::Reviewed);
    }
    if !reviewing.outcome.fits(output) {
        return Err(ContestError::Unfitting {
            outcome: reviewing.outcome.code(),
            output,
        });
    }
    let decision = decision(tx, uid).await?;
    let subject = key(tx, decision.key_id, kek).await?;
    let superseding = reviewing.outcome.superseding().map(str::to_owned);
    let body = serde_json::to_vec(&OutcomeBody {
        contest: reviewing.contest,
        outcome: reviewing.outcome.code().to_owned(),
        superseding_entry: superseding.clone(),
        reviewer: reviewing.reviewer.to_owned(),
        reason: reviewing.reason.to_owned(),
    })
    .map(Zeroizing::new)
    .map_err(ContestError::Entry)?;
    let ciphertext = subject.seal(BODY_COLUMN, &body)?;
    let kind = match output {
        Output::WorklistPriority => EntryType::ReviewOutcome,
        Output::Score => EntryType::ContestedScoreReview,
    };
    let entry = OutcomeEntry {
        kind: kind.name().to_owned(),
        contest: reviewing.contest,
        decision_record: uid,
        outcome: reviewing.outcome.code().to_owned(),
        superseding_entry: superseding,
        key_id: decision.key_id,
        seal_algorithm: SEAL_ALGORITHM.to_owned(),
        data_category: decision.data_category,
        body: hex::encode(&ciphertext),
        by: reviewing.reviewer.to_owned(),
    };
    let appended = journal(tx, signer, view, &entry).await?;
    apply_outcome(tx, &entry, output, ciphertext, &appended.entry_hash).await?;
    Ok(appended)
}

/// Stores the outcome `entry` of a contest of `output` with its sealed
/// `ciphertext` inside `tx` under its journal entry `entry_hash`.
async fn apply_outcome(
    tx: &mut PgConnection,
    entry: &OutcomeEntry,
    output: Output,
    ciphertext: Vec<u8>,
    entry_hash: &[u8; 32],
) -> Result<(), ContestError> {
    sqlx::query(
        "INSERT INTO contest_outcome (contest_id, outcome, superseding_entry, reviewer, \
         journal_entry) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(entry.contest)
    .bind(&entry.outcome)
    .bind(entry.superseding_entry.as_deref())
    .bind(&entry.by)
    .bind(entry_hash.as_slice())
    .execute(&mut *tx)
    .await?;
    join(
        tx,
        entry.decision_record,
        OUTCOME_EVENT,
        (entry.key_id, &entry.data_category, ciphertext),
    )
    .await?;
    if output == Output::WorklistPriority {
        priority::note_review(tx, entry.decision_record, entry_hash).await?;
    }
    Ok(())
}

/// Applies a contest or outcome entry again, for the journal replay.
///
/// The verified entry of `kind` is applied inside `tx` under its journal
/// entry `entry_hash` (section 8.5), and the result says whether it changed
/// anything. A contest of a decision record the restored store does not
/// hold, or an outcome of a contest it does not hold, is recorded and
/// changes nothing.
///
/// # Errors
///
/// Returns [`ContestError::Entry`] for an entry that does not read,
/// [`ContestError::Stored`] for a sealed body out of its form, and another
/// [`ContestError`] when a statement fails.
pub async fn replay(
    tx: &mut PgConnection,
    kind: EntryType,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, ContestError> {
    match kind {
        EntryType::Contest => {
            let entry: ContestEntry =
                serde_json::from_str(entry.get()).map_err(ContestError::Entry)?;
            let held: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM history WHERE instance_id = $1 AND event_kind = $2) \
                 AND NOT EXISTS (SELECT 1 FROM contest WHERE contest_id = $3)",
            )
            .bind(entry.decision_record)
            .bind(DECISION_RECORD)
            .bind(entry.contest)
            .fetch_one(&mut *tx)
            .await?;
            if !held {
                return Ok(false);
            }
            let ciphertext = sealed(&entry.seal_algorithm, &entry.body)?;
            apply_contest(tx, &entry, ciphertext, entry_hash).await?;
            Ok(true)
        }
        EntryType::ReviewOutcome | EntryType::ContestedScoreReview => {
            let entry: OutcomeEntry =
                serde_json::from_str(entry.get()).map_err(ContestError::Entry)?;
            let output: Option<String> = sqlx::query_scalar(
                "SELECT c.output FROM contest c WHERE c.contest_id = $1 \
                 AND NOT EXISTS (SELECT 1 FROM contest_outcome o WHERE o.contest_id = c.contest_id)",
            )
            .bind(entry.contest)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(output) = output else {
                return Ok(false);
            };
            let ciphertext = sealed(&entry.seal_algorithm, &entry.body)?;
            apply_outcome(tx, &entry, Output::of(&output)?, ciphertext, entry_hash).await?;
            Ok(true)
        }
        _ => Err(ContestError::Stored),
    }
}

/// The ciphertext a replayed entry carries, sealed under `algorithm`.
fn sealed(algorithm: &str, body: &str) -> Result<Vec<u8>, ContestError> {
    if algorithm != SEAL_ALGORITHM {
        return Err(ContestError::Stored);
    }
    hex::decode(body).map_err(|_not_hex| ContestError::Stored)
}
