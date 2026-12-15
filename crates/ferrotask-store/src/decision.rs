// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Decision records in the history (`docs/architecture.md` section 8.4).
//!
//! Each evaluation writes one decision record. The store keeps it as one
//! history row of event kind [`DECISION_RECORD`], whose body is the record's
//! canonical JSON sealed under the subject's EHR key (section 8.5): the EHR
//! id, the composition version uids and any value snapshots in it then open
//! only while the key exists, and an erasure shreds them with the key. The
//! body is opaque to the store, so a new record shape changes what the
//! engine writes and not how it is stored. A decision id is a `UUIDv7` (RFC
//! 9562 section 5.7), whose instant tells a record lost in a restore from
//! an id the store never held ([`lost_in_restore`], section 11.4).

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::chain::ORIGIN;
use crate::history::{self, BODY_COLUMN, Body, DECISION_RECORD, Head, HistoryError, Record};
use crate::seal::{Kek, SEAL_ALGORITHM, SealError, SubjectKey};
use crate::subject::{SubjectError, key_by_id};
use ferrotask_operator_api::settings::schema::ArtefactKind;

/// A decision record to write.
#[derive(Clone, Copy)]
pub struct NewRecord<'a> {
    /// The decision record's id, a `UUIDv7`, which the API, the worklist and
    /// the explanation endpoint name.
    pub uid: Uuid,
    /// The kind of artefact evaluated.
    pub artefact_kind: ArtefactKind,
    /// The data category the record's retention follows (section 8.1).
    pub data_category: &'a str,
    /// The record as canonical JSON.
    pub body: &'a [u8],
}

impl std::fmt::Debug for NewRecord<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewRecord")
            .field("uid", &self.uid)
            .field("artefact_kind", &self.artefact_kind)
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

/// A decision record write or read that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecisionError {
    /// The record could not be sealed or opened.
    #[error("the decision record could not be sealed or opened")]
    Seal(#[from] SealError),
    /// The history refused the row or its chain.
    #[error(transparent)]
    History(#[from] HistoryError),
    /// The uid already names a chain.
    #[error("a decision record or instance is stored under that id already")]
    Taken,
    /// No decision record is stored under the uid.
    #[error("no decision record is stored under that id")]
    Unknown,
    /// The record is not sealed under the key that reads it.
    #[error("the decision record is not sealed under that key")]
    OtherKey,
    /// The subject key the record is sealed under could not be read.
    #[error("the decision record's subject key could not be read")]
    Subject(#[from] SubjectError),
}

/// Writes `record` inside `tx`, sealed under `subject`, and returns the head
/// of its chain.
///
/// # Errors
///
/// Returns [`DecisionError::Seal`] when sealing fails and
/// [`DecisionError::Taken`] when the uid already names a chain, and
/// [`DecisionError::History`] when the row is refused; the caller's
/// transaction then fails.
pub async fn write(
    tx: &mut PgConnection,
    subject: &SubjectKey,
    record: &NewRecord<'_>,
) -> Result<Head, DecisionError> {
    let row = Record {
        event_kind: DECISION_RECORD.to_owned(),
        artefact_kind: record.artefact_kind,
        data_category: record.data_category.to_owned(),
        body: Body::Sealed {
            key_id: subject.key_id(),
            seal_algorithm: SEAL_ALGORITHM,
            ciphertext: subject.seal(BODY_COLUMN, record.body)?,
        },
    };
    // NOTE: section 8.4 chains the history per instance; each decision record is its
    // own chain under its uid, so a hook evaluation chains too (FerroTASK's own design).
    let head = history::append(tx, record.uid, &row).await?;
    if head.seq != ORIGIN {
        return Err(DecisionError::Taken);
    }
    Ok(head)
}

/// Reads the decision record `uid` and opens it under `subject`, returning
/// its canonical JSON.
///
/// # Errors
///
/// Returns [`DecisionError::Unknown`] when no decision record is stored
/// under `uid`, [`DecisionError::OtherKey`] when it is sealed under another
/// key, [`DecisionError::Seal`] when it does not open, and
/// [`DecisionError::History`] when the read fails.
pub async fn read(
    pool: &PgPool,
    subject: &SubjectKey,
    uid: Uuid,
) -> Result<Zeroizing<Vec<u8>>, DecisionError> {
    let rows = history::rows(pool, uid).await?;
    let row = rows
        .iter()
        .find(|row| row.event_kind == DECISION_RECORD)
        .ok_or(DecisionError::Unknown)?;
    let (Some(key_id), Some(algorithm)) = (row.key_id, row.seal_algorithm.as_deref()) else {
        return Err(DecisionError::OtherKey);
    };
    if key_id != subject.key_id() {
        return Err(DecisionError::OtherKey);
    }
    Ok(subject.open(BODY_COLUMN, algorithm, &row.body)?)
}

/// Returns the restore point of the lost window that holds `uid`.
///
/// It answers when the store holds no record under `uid` and its instant
/// lies in a restore epoch's lost window: the explanation endpoint then
/// answers "record lost in restore at T" (`docs/architecture.md` sections
/// 8.5 and 11.4). An id that is no `UUIDv7`, or in no window, answers `None`.
///
/// # Errors
///
/// Returns [`DecisionError::History`] when a read fails.
pub async fn lost_in_restore(
    pool: &PgPool,
    uid: Uuid,
) -> Result<Option<jiff::Timestamp>, DecisionError> {
    let Some(instant) = minted_at(uid) else {
        return Ok(None);
    };
    let held: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM history WHERE instance_id = $1)")
            .bind(uid)
            .fetch_one(pool)
            .await
            .map_err(HistoryError::from)?;
    if held {
        return Ok(None);
    }
    let restore_point: Option<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM restore_point) * 1000000)::bigint FROM restore_epoch \
         WHERE record_kind = 'epoch' \
           AND $1 BETWEEN (extract(epoch FROM restore_point) * 1000000)::bigint \
                      AND (extract(epoch FROM restored_at) * 1000000)::bigint \
         ORDER BY epoch_id DESC LIMIT 1",
    )
    .bind(instant)
    .fetch_optional(pool)
    .await
    .map_err(HistoryError::from)?;
    // NOTE: no specification governs this: our own design; a stored restore point the timestamp type cannot hold breaks its own check.
    restore_point
        .map(jiff::Timestamp::from_microsecond)
        .transpose()
        .map_err(|_out_of_range| {
            DecisionError::History(HistoryError::from(sqlx::Error::Decode(
                "a restore point is a timestamp".into(),
            )))
        })
}

/// Returns the instant a `UUIDv7` was minted at, in microseconds since the
/// Unix epoch, or `None` for another version.
fn minted_at(uid: Uuid) -> Option<i64> {
    if uid.get_version_num() != 7 {
        return None;
    }
    let (seconds, nanos) = uid.get_timestamp()?.to_unix();
    i64::try_from(seconds)
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(i64::from(nanos.div_euclid(1_000)))
}

/// Reads the decision record `uid` and opens it under the subject key it
/// is sealed under, returning its canonical JSON; `None` when no record is
/// stored under `uid` or an erasure shredded its key.
///
/// # Errors
///
/// Returns [`DecisionError::Subject`] when the key cannot be read,
/// [`DecisionError::OtherKey`] for a record sealed under no key,
/// [`DecisionError::Seal`] when it does not open, and
/// [`DecisionError::History`] when the read fails.
pub async fn open(
    pool: &PgPool,
    uid: Uuid,
    kek: &Kek,
) -> Result<Option<Zeroizing<Vec<u8>>>, DecisionError> {
    let rows = history::rows(pool, uid).await?;
    let Some(row) = rows.iter().find(|row| row.event_kind == DECISION_RECORD) else {
        return Ok(None);
    };
    let (Some(key_id), Some(algorithm)) = (row.key_id, row.seal_algorithm.as_deref()) else {
        return Err(DecisionError::OtherKey);
    };
    let Some(subject) = key_by_id(pool, key_id, kek).await? else {
        return Ok(None);
    };
    Ok(Some(subject.open(BODY_COLUMN, algorithm, &row.body)?))
}

/// The event kind of a CDS Hooks feedback item in its decision record's
/// chain.
pub const CDS_FEEDBACK: &str = "cds_feedback";

/// The event kind of an `UNATTENDED_ACT_RECORD` in the chain of the
/// decision record whose output it acted on (CDS 3.0.0 draft master03 and
/// master10).
pub const UNATTENDED_ACT: &str = "unattended_act";

/// Appends an event of `kind` to a decision record's chain.
///
/// `body`, the event's canonical JSON, joins the chain of the decision
/// record `uid` inside `tx`, sealed under the key the record is sealed under
/// (`docs/architecture.md` sections 8.4, 10.1 and 11.2): a CDS Hooks
/// feedback item ([`CDS_FEEDBACK`]) or an unattended act
/// ([`UNATTENDED_ACT`]). Returns whether it was appended: `false` once an
/// erasure shredded the key, since the record then reads as nothing.
///
/// # Errors
///
/// Returns [`DecisionError::Unknown`] when no decision record is stored
/// under `uid`, [`DecisionError::OtherKey`] for a record sealed under no
/// key, [`DecisionError::Subject`] when the key cannot be read,
/// [`DecisionError::Seal`] when sealing fails and
/// [`DecisionError::History`] when the row is refused.
pub async fn append(
    tx: &mut PgConnection,
    uid: Uuid,
    kind: &str,
    body: &[u8],
    kek: &Kek,
) -> Result<bool, DecisionError> {
    let found: Option<(Option<Uuid>, String)> = sqlx::query_as(
        "SELECT key_id, data_category FROM history WHERE instance_id = $1 AND event_kind = $2",
    )
    .bind(uid)
    .bind(DECISION_RECORD)
    .fetch_optional(&mut *tx)
    .await
    .map_err(HistoryError::from)?;
    let (key_id, data_category) = found.ok_or(DecisionError::Unknown)?;
    let key_id = key_id.ok_or(DecisionError::OtherKey)?;
    let Some(subject) = key_by_id(&mut *tx, key_id, kek).await? else {
        return Ok(false);
    };
    let row = Record {
        event_kind: kind.to_owned(),
        artefact_kind: ArtefactKind::Cds,
        data_category,
        body: Body::Sealed {
            key_id: subject.key_id(),
            seal_algorithm: SEAL_ALGORITHM,
            ciphertext: subject.seal(BODY_COLUMN, body)?,
        },
    };
    history::append(tx, uid, &row).await?;
    Ok(true)
}

/// Appends the `UNATTENDED_ACT_RECORD` `body` whose uid is `act` to the
/// chain of the decision record `uid` inside `tx`.
///
/// It records which decision record the act joins, so [`act_decision`]
/// finds it by its uid (CDS 3.0.0 draft master10). Returns whether it was appended, as
/// [`append`] does.
///
/// # Errors
///
/// Returns what [`append`] returns, and [`DecisionError::History`] when the
/// lookup row is refused.
pub async fn append_act(
    tx: &mut PgConnection,
    (uid, act): (Uuid, Uuid),
    body: &[u8],
    kek: &Kek,
) -> Result<bool, DecisionError> {
    if !append(&mut *tx, uid, UNATTENDED_ACT, body, kek).await? {
        return Ok(false);
    }
    sqlx::query("INSERT INTO unattended_act (act_uid, decision_record) VALUES ($1, $2)")
        .bind(act)
        .bind(uid)
        .execute(&mut *tx)
        .await
        .map_err(HistoryError::from)?;
    Ok(true)
}

/// Returns the decision record the act `act` joined, `None` for an uid no
/// act holds.
///
/// # Errors
///
/// Returns [`DecisionError::History`] when the read fails.
pub async fn act_decision(pool: &PgPool, act: Uuid) -> Result<Option<Uuid>, DecisionError> {
    Ok(
        sqlx::query_scalar("SELECT decision_record FROM unattended_act WHERE act_uid = $1")
            .bind(act)
            .fetch_optional(pool)
            .await
            .map_err(HistoryError::from)?,
    )
}

/// One `UNATTENDED_ACT_RECORD` in a decision record's chain, opened.
pub struct Act {
    /// The decision record's `uid`.
    pub decision: Uuid,
    /// The act record, as canonical JSON.
    pub body: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for Act {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Act")
            .field("decision", &self.decision)
            .finish_non_exhaustive()
    }
}

/// Returns every unattended act sealed under `subject`, in the order they
/// were recorded (CDS 3.0.0 draft master14, "Resources").
///
/// # Errors
///
/// Returns [`DecisionError::History`] when the read fails and
/// [`DecisionError::Seal`] when an act does not open.
pub async fn acts(pool: &PgPool, subject: &SubjectKey) -> Result<Vec<Act>, DecisionError> {
    let rows: Vec<(Uuid, String, Vec<u8>)> = sqlx::query_as(
        "SELECT instance_id, seal_algorithm, body FROM history \
         WHERE key_id = $1 AND event_kind = $2 AND seal_algorithm IS NOT NULL \
         ORDER BY recorded_at, instance_id, seq",
    )
    .bind(subject.key_id())
    .bind(UNATTENDED_ACT)
    .fetch_all(pool)
    .await
    .map_err(HistoryError::from)?;
    rows.into_iter()
        .map(|(decision, algorithm, body)| {
            Ok(Act {
                decision,
                body: subject.open(BODY_COLUMN, &algorithm, &body)?,
            })
        })
        .collect()
}
