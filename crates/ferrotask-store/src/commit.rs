// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's commit points (`docs/architecture.md` sections 9.4 and
//! 25.8).
//!
//! An engine commit's intent is written with its deterministic key before
//! any CDR call: the EHR it goes to and the composition, each sealed under
//! the EHR's own key, so an erasure shreds them with the key. One key holds
//! one row, so writing an intent twice keeps the first. A point is claimed
//! under `FOR UPDATE SKIP LOCKED` in the transaction that records its
//! outcome, so two replicas never attempt one point at once, and a process
//! killed during the attempt leaves the point as it was for the next claim,
//! which asks the CDR for the key first. A failed attempt keeps the CDR
//! status, the typed refusal class and the request id, never the CDR's
//! error body. No specification governs this: our own design.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::seal::{Kek, SEAL_ALGORITHM, SealError, SubjectKey, random_id};

/// The column the EHR id is sealed in.
pub const EHR_COLUMN: &str = "commit_point.ehr_id_sealed";

/// The column the composition is sealed in.
pub const COMPOSITION_COLUMN: &str = "commit_point.composition_sealed";

/// The column the committed version uid is sealed in.
pub const VERSION_COLUMN: &str = "commit_point.composition_uid_sealed";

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

/// An engine commit's intent.
#[derive(Clone, Copy)]
pub struct NewPoint<'a> {
    /// The work plan execution it belongs to.
    pub execution: Uuid,
    /// The commit key, as `ENTRY.workflow_id` carries it.
    pub key: &'a str,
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
            .field("execution", &self.execution)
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
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO commit_point (commit_id, execution_id, commit_key, key_id, ehr_id_sealed, \
         composition_sealed, description, commit_state, seal_algorithm) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'intent', $8) \
         ON CONFLICT (commit_key) DO NOTHING RETURNING commit_id",
    )
    .bind(random_id()?)
    .bind(point.execution)
    .bind(point.key)
    .bind(subject.key_id())
    .bind(subject.seal(EHR_COLUMN, point.ehr_id.as_bytes())?)
    .bind(subject.seal(COMPOSITION_COLUMN, point.composition)?)
    .bind(point.description)
    .bind(SEAL_ALGORITHM)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = inserted {
        return Ok(id);
    }
    let (id, execution): (Uuid, Uuid) =
        sqlx::query_as("SELECT commit_id, execution_id FROM commit_point WHERE commit_key = $1")
            .bind(point.key)
            .fetch_one(&mut *tx)
            .await?;
    if execution != point.execution {
        return Err(CommitPointError::OtherExecution);
    }
    Ok(id)
}

/// A point claimed for an attempt, locked by the claiming transaction.
pub struct Claimed {
    /// The point's id.
    pub commit_id: Uuid,
    /// The work plan execution.
    pub execution: Uuid,
    /// The commit key.
    pub key: String,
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
        Ok(Opened {
            subject,
            ehr_id,
            composition,
        })
    }
}

/// The columns a claim reads.
type ClaimRow = (
    Uuid,
    Uuid,
    String,
    String,
    i32,
    Option<String>,
    Uuid,
    String,
    Vec<u8>,
    Vec<u8>,
);

/// Claims the oldest point in `intent` inside `tx`, skipping the points
/// another transaction holds and those in `attempted`, the points the
/// caller has already attempted in this pass.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails and
/// [`CommitPointError::UnknownState`] for a state this build does not know.
pub async fn claim(
    tx: &mut PgConnection,
    attempted: &[Uuid],
) -> Result<Option<Claimed>, CommitPointError> {
    let row: Option<ClaimRow> = sqlx::query_as(
        "SELECT commit_id, execution_id, commit_key, commit_state, attempts, description, \
         key_id, seal_algorithm, ehr_id_sealed, composition_sealed FROM commit_point \
         WHERE commit_state = 'intent' AND commit_id <> ALL($1) \
         ORDER BY created_at, commit_id LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .bind(attempted)
    .fetch_optional(&mut *tx)
    .await?;
    row.map(claimed).transpose()
}

/// Returns the claimed point a claim row holds.
fn claimed(row: ClaimRow) -> Result<Claimed, CommitPointError> {
    let (
        commit_id,
        execution,
        key,
        state,
        attempts,
        description,
        key_id,
        seal_algorithm,
        ehr_id_sealed,
        composition_sealed,
    ) = row;
    Ok(Claimed {
        commit_id,
        execution,
        key,
        state: State::parse(&state)?,
        attempts,
        description,
        key_id,
        seal_algorithm,
        ehr_id_sealed,
        composition_sealed,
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

/// Records inside `tx` a failed attempt of the point, which stays in its
/// state for the next one.
///
/// # Errors
///
/// Returns [`CommitPointError::Unknown`] when no point has the id and
/// [`CommitPointError::Store`] when a statement fails.
pub async fn failed(
    tx: &mut PgConnection,
    commit_id: Uuid,
    failure: &Failure<'_>,
) -> Result<(), CommitPointError> {
    let updated = sqlx::query(
        "UPDATE commit_point SET attempts = attempts + 1, cdr_status = $2, refusal_class = $3, \
         request_id = $4, updated_at = clock_timestamp() WHERE commit_id = $1",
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

/// A point as the operator sees it: no sealed value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    /// The point's id.
    pub commit_id: Uuid,
    /// The work plan execution.
    pub execution: Uuid,
    /// The commit key.
    pub key: String,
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
    Uuid,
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
        "SELECT commit_id, execution_id, commit_key, commit_state, attempts, cdr_status, \
         refusal_class, request_id, composition_uid_sealed IS NOT NULL FROM commit_point \
         WHERE commit_id = $1",
    )
    .bind(commit_id)
    .fetch_optional(pool)
    .await?;
    let (
        commit_id,
        execution,
        key,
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
        key,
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
