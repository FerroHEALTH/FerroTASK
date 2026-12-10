// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's erasure reconciliation (`docs/architecture.md`
//! section 8.5, under GDPR Art 17).
//!
//! `erasure reconcile` is the one privacy job that uses the key-encryption
//! key. [`subjects`] unwraps every `subject_key` row's key and opens the EHR
//! id it holds, so a key made only by a CDS Hooks or API evaluation is
//! reconciled too, and it appends one [`UNWRAP_EVENT`] history record per
//! key under the key's own chain before any id leaves the store. The ids go
//! only to the CDR's existence check. [`record`] then takes one answer: a
//! `deleted` or `unknown` status raises an `erasure_candidate` row unless a
//! candidate of that status was raised before and the status has not
//! changed since, so a dismissed candidate is raised again only after a
//! change of status, and an `exists` answer raises nothing. Each change of
//! a key's status is an [`CHECKED_EVENT`] history record, which is how the
//! next run tells a change from a repeat. No record names an EHR id or a
//! clinical value. [`open_candidates`] is what the privacy role sees before
//! deciding. No specification governs this: our own design.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::erasure::ERASURE_CATEGORY;
use crate::history::{self, ArtefactKind, Body, HistoryError, Record};
use crate::seal::{Kek, SealError};
use crate::subject::EHR_ID_COLUMN;

/// The event kind of the record that the reconciliation unwrapped a key.
pub const UNWRAP_EVENT: &str = "subject_key_unwrapped";

/// The event kind of the record of a changed existence status.
pub const CHECKED_EVENT: &str = "existence_checked";

/// A reconciliation step that failed; its transaction commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReconcileError {
    /// A statement failed.
    #[error("a reconciliation statement failed")]
    Store(#[from] sqlx::Error),
    /// A history record could not be written.
    #[error("a reconciliation history record could not be written")]
    History(#[from] HistoryError),
    /// A record body could not be encoded or a stored one read.
    #[error("a reconciliation record body could not be encoded or read")]
    Encode(#[from] serde_json::Error),
    /// A wrapped key or the sealed EHR id did not open.
    #[error(transparent)]
    Seal(#[from] SealError),
    /// A row's key is wrapped under a key-encryption key this job does not
    /// hold.
    #[error(
        "subject key {key_id} is wrapped under key-encryption key {kek_id}, which is not configured"
    )]
    KekMissing {
        /// The row's key id.
        key_id: Uuid,
        /// The key-encryption key it names.
        kek_id: String,
    },
    /// A sealed EHR id is not text.
    #[error("subject key {key_id} holds an EHR id that is not text")]
    Malformed {
        /// The row's key id.
        key_id: Uuid,
    },
}

/// One EHR with a key: the key's random id and the EHR id it opened.
pub struct Subject {
    key_id: Uuid,
    ehr_id: Zeroizing<String>,
}

impl std::fmt::Debug for Subject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subject")
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

impl Subject {
    /// Returns the key's random id.
    #[must_use]
    pub const fn key_id(&self) -> Uuid {
        self.key_id
    }

    /// Returns the EHR id, which goes only to the existence check.
    #[must_use]
    pub fn ehr_id(&self) -> &str {
        &self.ehr_id
    }
}

/// What the existence check answered for one EHR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The EHR exists, a restricted one included.
    Exists,
    /// The EHR was deleted.
    Deleted {
        /// When, as the CDR wrote it (RFC 3339).
        deleted_at: Option<String>,
        /// The request id the deletion's access records carry.
        audit_reference: Option<String>,
    },
    /// The CDR knows no such EHR.
    Unknown,
}

impl Status {
    /// Returns the status as the check and the candidate name it.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Exists => "exists",
            Self::Deleted { .. } => "deleted",
            Self::Unknown => "unknown",
        }
    }
}

/// The body of an unwrap record: the purpose the key was unwrapped for.
#[derive(serde::Serialize)]
struct UnwrapBody {
    key_id: Uuid,
    purpose: &'static str,
}

/// The body of a status record.
#[derive(serde::Serialize, serde::Deserialize)]
struct CheckedBody {
    status: String,
}

/// Appends one record of `event_kind` with `body` to the chain of `key_id`.
async fn append(
    connection: &mut PgConnection,
    key_id: Uuid,
    event_kind: &str,
    body: Vec<u8>,
) -> Result<(), ReconcileError> {
    history::append(
        connection,
        key_id,
        &Record {
            event_kind: event_kind.to_owned(),
            artefact_kind: ArtefactKind::Tp,
            data_category: ERASURE_CATEGORY.to_owned(),
            body: Body::Clear(body),
        },
    )
    .await?;
    Ok(())
}

/// The columns of a `subject_key` row the reconciliation reads: the key id,
/// the wrapped key with its algorithm and key-encryption key, and the
/// sealed EHR id with its algorithm.
type KeyRow = (Uuid, Vec<u8>, String, String, Vec<u8>, String);

/// Unwraps every subject key under `kek` and returns the subjects.
///
/// It opens the EHR id each `subject_key` row holds and returns the
/// subjects in key id order; each unwrap is recorded in the key's history
/// chain, committed before this returns.
///
/// # Errors
///
/// Returns [`ReconcileError::KekMissing`] for a row wrapped under another
/// key-encryption key, [`ReconcileError::Seal`] for a key or an id that does
/// not open, and another [`ReconcileError`] when a statement fails; nothing
/// is then recorded and no id is returned.
pub async fn subjects(pool: &PgPool, kek: &Kek) -> Result<Vec<Subject>, ReconcileError> {
    let mut tx = pool.begin().await?;
    let rows: Vec<KeyRow> = sqlx::query_as(
        "SELECT key_id, wrapped_key, wrap_algorithm, kek_id, ehr_id_sealed, seal_algorithm \
         FROM subject_key ORDER BY key_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut subjects = Vec::with_capacity(rows.len());
    for (key_id, wrapped, wrap_algorithm, kek_id, sealed, seal_algorithm) in rows {
        if kek_id != kek.id() {
            return Err(ReconcileError::KekMissing { key_id, kek_id });
        }
        let key = kek.unwrap_key(key_id, &wrap_algorithm, &wrapped)?;
        let opened = key.open(EHR_ID_COLUMN, &seal_algorithm, &sealed)?;
        let ehr_id = std::str::from_utf8(&opened)
            .map_err(|_not_text| ReconcileError::Malformed { key_id })?;
        append(
            &mut tx,
            key_id,
            UNWRAP_EVENT,
            serde_json::to_vec(&UnwrapBody {
                key_id,
                purpose: "existence_check",
            })?,
        )
        .await?;
        subjects.push(Subject {
            key_id,
            ehr_id: Zeroizing::new(ehr_id.to_owned()),
        });
    }
    tx.commit().await?;
    Ok(subjects)
}

/// Returns the status the last status record of `key_id` names, if any.
async fn previous(
    connection: &mut PgConnection,
    key_id: Uuid,
) -> Result<Option<String>, ReconcileError> {
    let body: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT body FROM history WHERE instance_id = $1 AND event_kind = $2 \
         ORDER BY seq DESC LIMIT 1",
    )
    .bind(key_id)
    .bind(CHECKED_EVENT)
    .fetch_optional(&mut *connection)
    .await?;
    body.map(|body| serde_json::from_slice::<CheckedBody>(&body).map(|read| read.status))
        .transpose()
        .map_err(ReconcileError::from)
}

/// Records the answer `status` for the EHR of `key_id` and returns the id
/// of the candidate it raised, if any.
///
/// A change of the key's status is recorded in its history. A `deleted` or
/// `unknown` status raises a candidate when the status changed since the
/// last answer, or when no candidate of that status was ever raised for the
/// key; an `exists` status raises nothing.
///
/// # Errors
///
/// Returns [`ReconcileError`] when a statement fails or a stored status
/// record does not read; nothing is then recorded.
pub async fn record(
    pool: &PgPool,
    key_id: Uuid,
    status: &Status,
) -> Result<Option<i64>, ReconcileError> {
    let mut tx = pool.begin().await?;
    let previous = previous(&mut tx, key_id).await?;
    let changed = previous.as_deref() != Some(status.name());
    if changed {
        append(
            &mut tx,
            key_id,
            CHECKED_EVENT,
            serde_json::to_vec(&CheckedBody {
                status: status.name().to_owned(),
            })?,
        )
        .await?;
    }
    let raised = match status {
        Status::Exists => None,
        Status::Deleted { .. } | Status::Unknown => {
            let raised_before: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM erasure_candidate WHERE key_id = $1 AND existence = $2)",
            )
            .bind(key_id)
            .bind(status.name())
            .fetch_one(&mut *tx)
            .await?;
            if changed || !raised_before {
                let (deleted_at, audit_reference) = match status {
                    Status::Deleted {
                        deleted_at,
                        audit_reference,
                    } => (deleted_at.as_deref(), audit_reference.as_deref()),
                    Status::Exists | Status::Unknown => (None, None),
                };
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO erasure_candidate \
                     (key_id, existence, cdr_deleted_at, cdr_audit_reference) \
                     VALUES ($1, $2, $3::timestamptz, NULLIF($4, '')) RETURNING candidate_id",
                )
                .bind(key_id)
                .bind(status.name())
                .bind(deleted_at)
                .bind(audit_reference)
                .fetch_one(&mut *tx)
                .await?;
                Some(id)
            } else {
                None
            }
        }
    };
    tx.commit().await?;
    Ok(raised)
}

/// One instance linked to a candidate's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedInstance {
    /// The instance.
    pub instance_id: Uuid,
    /// The SHA-256 of the artefact it runs, in hex.
    pub artefact: String,
    /// The plan state.
    pub plan_state: String,
}

/// An undecided candidate as the privacy role sees it before deciding: no
/// clinical value and no EHR id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateView {
    /// The candidate.
    pub candidate_id: i64,
    /// The subject key's random id.
    pub key_id: Uuid,
    /// `deleted` or `unknown`.
    pub existence: String,
    /// The CDR's deletion time, RFC 3339, where it gave one.
    pub cdr_deleted_at: Option<String>,
    /// The CDR's audit reference, where it gave one.
    pub cdr_audit_reference: Option<String>,
    /// When the candidate was raised, RFC 3339.
    pub raised_at: String,
    /// When the key was last checked, RFC 3339.
    pub checked_at: Option<String>,
    /// Whether a CDR `erase` event for the EHR was received and is queued.
    pub erase_event: bool,
    /// The instances linked to the key, running and finished.
    pub instances: Vec<LinkedInstance>,
}

/// The states of a plan that has ended.
const ENDED: [&str; 3] = ["completed", "cancelled", "abandoned"];

impl CandidateView {
    /// Returns the number of linked instances still running.
    #[must_use]
    pub fn running(&self) -> usize {
        self.instances
            .iter()
            .filter(|instance| !ENDED.contains(&instance.plan_state.as_str()))
            .count()
    }
}

/// A candidate row as [`open_candidates`] reads it.
type CandidateRow = (
    i64,
    Uuid,
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    bool,
);

/// Returns every undecided candidate, oldest first, with what the privacy
/// role sees before deciding.
///
/// # Errors
///
/// Returns [`ReconcileError::Store`] when a statement fails.
pub async fn open_candidates(pool: &PgPool) -> Result<Vec<CandidateView>, ReconcileError> {
    let rows: Vec<CandidateRow> = sqlx::query_as(
        "SELECT c.candidate_id, c.key_id, c.existence, \
         to_char(c.cdr_deleted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
         c.cdr_audit_reference, \
         to_char(c.raised_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
         (SELECT to_char(max(h.recorded_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
            FROM history h WHERE h.instance_id = c.key_id AND h.event_kind = $1), \
         EXISTS (SELECT FROM erasure_request r WHERE r.key_id = c.key_id AND r.origin = 'cdr_erase_event') \
         FROM erasure_candidate c WHERE c.decision IS NULL ORDER BY c.candidate_id",
    )
    .bind(UNWRAP_EVENT)
    .fetch_all(pool)
    .await?;
    let mut views = Vec::with_capacity(rows.len());
    for (
        candidate_id,
        key_id,
        existence,
        cdr_deleted_at,
        cdr_audit_reference,
        raised_at,
        checked_at,
        erase_event,
    ) in rows
    {
        let instances: Vec<(Uuid, String, String)> = sqlx::query_as(
            "SELECT instance_id, encode(artefact_hash, 'hex'), plan_state FROM plan_instance \
             WHERE key_id = $1 ORDER BY created_at, instance_id",
        )
        .bind(key_id)
        .fetch_all(pool)
        .await?;
        views.push(CandidateView {
            candidate_id,
            key_id,
            existence,
            cdr_deleted_at,
            cdr_audit_reference,
            raised_at,
            checked_at,
            erase_event,
            instances: instances
                .into_iter()
                .map(|(instance_id, artefact, plan_state)| LinkedInstance {
                    instance_id,
                    artefact,
                    plan_state,
                })
                .collect(),
        });
    }
    Ok(views)
}
