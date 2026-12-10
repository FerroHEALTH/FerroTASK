// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Plan instances: a new instance of an approved artefact, and the
//! terminate-and-restart that moves a patient to a new artefact version
//! (`docs/architecture.md` sections 7.2 and 25.10).
//!
//! An instance keeps the artefact it was materialised from for its whole
//! life: the store refuses any change to `plan_instance.artefact_hash`. A
//! new version of an artefact applies to new instances. Moving a patient to
//! it abandons the running instance, "in favour of a newer version" (TP
//! §8.1.4), and materialises a new one on the new version for the same
//! subject, in one transaction. No specification governs the mechanics:
//! FerroTASK's own design.

use serde_json::value::RawValue;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::artefact::{ArtefactError, Use, admit};

/// The state of an instance materialised and not yet activated.
pub const MATERIALISED: &str = "materialised";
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
    .bind(MATERIALISED)
    .bind(instance.materialised.get())
    .execute(tx)
    .await?;
    Ok(())
}

/// A terminate-and-restart: the running instance `old` abandoned in favour
/// of a new instance on a newer version of its artefact.
#[derive(Debug, Clone, Copy)]
pub struct Restart<'a> {
    /// The instance to abandon.
    pub old: Uuid,
    /// The new instance's id.
    pub new: Uuid,
    /// The content hash of the new artefact version.
    pub artefact: &'a [u8; 32],
    /// The new instance's materialised plan.
    pub materialised: &'a RawValue,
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

/// Moves the subject of `restart.old` to a new instance on a newer version
/// of its artefact inside `tx`: the old instance ends abandoned, and the
/// new one is materialised for the same subject (section 25.10).
///
/// # Errors
///
/// Returns [`InstanceError::Unknown`] for an unknown instance,
/// [`InstanceError::Ended`] for one that has ended,
/// [`InstanceError::NotANewVersion`] when the artefact is not another
/// version of the instance's own, [`InstanceError::Artefact`] when the new
/// version is not admitted, and [`InstanceError::Conflict`] when another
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
    if old.plan_state == ABANDONED || old.plan_state == COMPLETED {
        return Err(InstanceError::Ended(old.plan_state));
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
    Ok(())
}
