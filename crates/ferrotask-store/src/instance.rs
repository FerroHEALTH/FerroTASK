// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Plan instances: a new instance of an approved artefact, and the
//! terminate-and-restart that moves a patient to a new artefact version
//! (`docs/architecture.md` sections 7.2 and 25.10).
//!
//! An instance keeps the artefact it was materialised from for its whole
//! life: the store refuses any change to `plan_instance.artefact_hash`. A
//! new version of an artefact applies to new instances. Moving a patient to
//! it abandons the running instance and materialises a new one on the new
//! version for the same subject, in one transaction, the replacement of the
//! PROC 2.0.0 draft's rule E16: the old execution's status event names the
//! new one, and the new one's creation event names the old. No
//! specification governs the mechanics: FerroTASK's own design.

use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use serde_json::value::RawValue;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::artefact::{ArtefactError, Use, admit};
use crate::history::{self, EventTarget, HistoryError};
use crate::seal::SubjectKey;

/// The state of an instance materialised and not yet activated, the
/// `EXECUTION_STATUS` `planned`.
pub const PLANNED: &str = "planned";
/// The state of an instance abandoned by a terminate or a version move.
pub const ABANDONED: &str = "abandoned";
/// The state of an instance whose work plan has ended.
pub const COMPLETED: &str = "completed";

/// A new plan instance.
#[derive(Clone, Copy)]
pub struct NewInstance<'a> {
    /// The instance's id.
    pub instance_id: Uuid,
    /// The content hash of the artefact it is materialised from.
    pub artefact: &'a [u8; 32],
    /// The id of the subject's `subject_key` row.
    pub key_id: Uuid,
    /// The EHR id sealed under that key.
    pub ehr_id_sealed: &'a [u8],
    /// The seal's algorithm id.
    pub seal_algorithm: &'a str,
    /// The materialised plan.
    pub materialised: &'a RawValue,
}

impl std::fmt::Debug for NewInstance<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewInstance")
            .field("instance_id", &self.instance_id)
            .field("artefact", &hex::encode(self.artefact))
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

/// A plan instance write that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InstanceError {
    /// The artefact is not admitted for a new instance.
    #[error("the artefact is not admitted for a new instance")]
    Artefact(#[from] ArtefactError),
    /// The store holds no instance with the id.
    #[error("the store holds no such instance")]
    Unknown,
    /// The instance has ended, abandoned or completed.
    #[error("the instance has ended in state {0:?}")]
    Ended(String),
    /// The new artefact is no new version of the instance's artefact: a
    /// different Task Planning artefact under the same declared id.
    #[error("the artefact is no new version of the instance's artefact")]
    NotANewVersion,
    /// Another transaction changed the instance first.
    #[error("the instance changed under the restart")]
    Conflict,
    /// A history record of the restart could not be written.
    #[error("the restart's history record")]
    History(#[from] HistoryError),
    /// The restart's events are not the replacement the draft's rule E16
    /// asks for, or the subject key is not the instance's.
    #[error("the restart's events do not record the replacement")]
    Replacement,
    /// The store refused a statement.
    #[error("the instance statement failed")]
    Store(#[from] sqlx::Error),
}

/// Materialises a new instance inside `tx`, once its artefact is admitted
/// for a new instance (an approved artefact; [`admit`]).
///
/// # Errors
///
/// Returns [`InstanceError::Artefact`] when the artefact is unknown, a
/// draft or retired, and [`InstanceError::Store`] when the insert fails.
pub async fn materialise(
    tx: &mut PgConnection,
    instance: &NewInstance<'_>,
) -> Result<(), InstanceError> {
    admit(tx, instance.artefact, Use::NewInstance).await?;
    sqlx::query(
        "INSERT INTO plan_instance (instance_id, artefact_hash, key_id, ehr_id_sealed, \
         seal_algorithm, plan_state, materialised) VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb)",
    )
    .bind(instance.instance_id)
    .bind(instance.artefact.as_slice())
    .bind(instance.key_id)
    .bind(instance.ehr_id_sealed)
    .bind(instance.seal_algorithm)
    .bind(PLANNED)
    .bind(instance.materialised.get())
    .execute(tx)
    .await?;
    Ok(())
}

/// A terminate-and-restart: the running instance `old` abandoned in favour
/// of a new instance on a newer version of its artefact.
#[derive(Clone, Copy)]
pub struct Restart<'a> {
    /// The instance to abandon.
    pub old: Uuid,
    /// The new instance's id.
    pub new: Uuid,
    /// The content hash of the new artefact version.
    pub artefact: &'a [u8; 32],
    /// The new instance's materialised plan.
    pub materialised: &'a RawValue,
    /// The data category the two histories' retention follows.
    pub data_category: &'a str,
    /// The subject's key, which seals the new execution's creation event.
    pub subject: &'a SubjectKey,
    /// Builds the old execution's `EXECUTION_STATUS_EVENT` into `abandoned`
    /// naming the new one, for its sequence number.
    pub ended: &'a (dyn Fn(i64) -> ExecutionEvent + Sync),
    /// Builds the new execution's `WORK_PLAN_EXECUTION_CREATED_EVENT`
    /// naming the old one in `replaces`, for its sequence number.
    pub created: &'a (dyn Fn(i64) -> ExecutionEvent + Sync),
}

impl std::fmt::Debug for Restart<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Restart")
            .field("old", &self.old)
            .field("new", &self.new)
            .field("artefact", &hex::encode(self.artefact))
            .finish_non_exhaustive()
    }
}

/// The running instance a restart reads.
#[derive(sqlx::FromRow)]
struct Running {
    artefact_hash: Vec<u8>,
    key_id: Uuid,
    ehr_id_sealed: Vec<u8>,
    seal_algorithm: String,
    plan_state: String,
    row_version: i64,
}

/// Moves the subject of `restart.old` to a newer version of its artefact.
///
/// Inside `tx`, the old instance ends abandoned, the new one is
/// materialised for the same subject, and each history names the other:
/// the old one's status event into `abandoned` names the new one in
/// `related_execution`, and the new one's creation event names the old in
/// `replaces` (section 25.10, the PROC 2.0.0 draft's rule E16).
///
/// # Errors
///
/// Returns [`InstanceError::Unknown`] for an unknown instance,
/// [`InstanceError::Ended`] for one that has ended,
/// [`InstanceError::NotANewVersion`] when the artefact is not another
/// version of the instance's own, [`InstanceError::Artefact`] when the new
/// version is not admitted, [`InstanceError::Replacement`] when the
/// events do not record the replacement or the key is not the subject's,
/// and [`InstanceError::Conflict`] when another
/// transaction changed the old instance first. On an error the caller rolls
/// the transaction back.
pub async fn restart(tx: &mut PgConnection, restart: &Restart<'_>) -> Result<(), InstanceError> {
    let old: Option<Running> = sqlx::query_as(
        "SELECT artefact_hash, key_id, ehr_id_sealed, seal_algorithm, plan_state, row_version \
         FROM plan_instance WHERE instance_id = $1",
    )
    .bind(restart.old)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(old) = old else {
        return Err(InstanceError::Unknown);
    };
    if crate::erasure::ENDED.contains(&old.plan_state.as_str()) {
        return Err(InstanceError::Ended(old.plan_state));
    }
    if restart.subject.key_id() != old.key_id {
        return Err(InstanceError::Replacement);
    }
    let new_version: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM artefact old, artefact new \
         WHERE old.content_hash = $1 AND new.content_hash = $2 AND new.content_hash <> old.content_hash \
         AND new.kind = 'tp' AND old.kind = 'tp' AND new.declared_id = old.declared_id)",
    )
    .bind(&old.artefact_hash)
    .bind(restart.artefact.as_slice())
    .fetch_one(&mut *tx)
    .await?;
    if !new_version {
        return Err(InstanceError::NotANewVersion);
    }
    materialise(
        tx,
        &NewInstance {
            instance_id: restart.new,
            artefact: restart.artefact,
            key_id: old.key_id,
            ehr_id_sealed: &old.ehr_id_sealed,
            seal_algorithm: &old.seal_algorithm,
            materialised: restart.materialised,
        },
    )
    .await?;
    let abandoned = sqlx::query(
        "UPDATE plan_instance SET plan_state = $1, row_version = row_version + 1 \
         WHERE instance_id = $2 AND row_version = $3",
    )
    .bind(ABANDONED)
    .bind(restart.old)
    .bind(old.row_version)
    .execute(&mut *tx)
    .await?;
    if abandoned.rows_affected() != 1 {
        return Err(InstanceError::Conflict);
    }
    let ended = history::append_event(
        tx,
        EventTarget {
            instance_id: restart.old,
            data_category: restart.data_category,
            subject: Some(restart.subject),
        },
        restart.ended,
    )
    .await?
    .1;
    if !replaces(&ended, restart.old, restart.new, &old.plan_state) {
        return Err(InstanceError::Replacement);
    }
    let created = history::append_event(
        tx,
        EventTarget {
            instance_id: restart.new,
            data_category: restart.data_category,
            subject: Some(restart.subject),
        },
        restart.created,
    )
    .await?
    .1;
    if !created_in_place_of(&created, restart.new, restart.old) {
        return Err(InstanceError::Replacement);
    }
    Ok(())
}

/// Whether `event` abandons `old` from `state`, naming `new` (rule E16).
fn replaces(event: &ExecutionEvent, old: Uuid, new: Uuid, state: &str) -> bool {
    let ExecutionEvent::ExecutionStatusEvent(status) = event else {
        return false;
    };
    let ExecutionStatusEvent::ExecutionStatusEvent(data) = status.as_ref() else {
        return false;
    };
    data.target.value() == old.to_string()
        && data.from_status.as_ref().map(ExecutionStatus::as_str) == Some(state)
        && data.to_status == ExecutionStatus::Abandoned
        && data
            .related_execution
            .as_ref()
            .map(|id| id.value().to_owned())
            == Some(new.to_string())
}

/// Whether `event` creates `new` in place of `old` (rule E16).
fn created_in_place_of(event: &ExecutionEvent, new: Uuid, old: Uuid) -> bool {
    let ExecutionEvent::ExecutionStatusEvent(status) = event else {
        return false;
    };
    let ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) = status.as_ref() else {
        return false;
    };
    created.target.value() == new.to_string()
        && created.replaces.as_ref().map(|id| id.value().to_owned()) == Some(old.to_string())
}
