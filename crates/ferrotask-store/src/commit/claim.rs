// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A claimed point: its row read, and the attempt it opens.

/// The SQL column, over a `commit_point` row, of [`Claimed::restored`].
macro_rules! restored_column {
    () => {
        "EXISTS (SELECT 1 FROM restore_epoch r WHERE r.record_kind = 'epoch' \
           AND (released_at IS NULL OR released_at <= r.restored_at) \
           AND (commit_point.created_at <= r.restored_at \
             OR (commit_point.decision_uid IS NOT NULL \
               AND COALESCE(commit_point.caused_at <= r.restored_at, true)) \
             OR EXISTS ( \
               SELECT 1 FROM work_plan_execution e \
               WHERE e.execution_id = commit_point.execution_id \
                 AND e.created_at <= r.restored_at)))"
    };
}

use super::{
    ACT_COLUMN, COMPOSITION_COLUMN, ClaimRow, Claimed, CommitPointError, EHR_COLUMN, Opened, State,
    hash32,
};
use crate::seal::Kek;
use sqlx::PgConnection;
use uuid::Uuid;

/// Returns the claimed point a claim row holds.
pub(super) fn claimed(row: ClaimRow) -> Result<Claimed, CommitPointError> {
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
        data_category,
        restored,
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
        data_category,
        restored,
    })
}

impl Claimed {
    /// Returns whether `kek` opens the key of any other subject wrapped under
    /// its id, asked of up to three. When it opens none, the key-encryption
    /// key is at fault and no point.
    ///
    /// # Errors
    ///
    /// Returns [`CommitPointError::Store`] when the statement fails.
    pub async fn kek_opens_another(
        &self,
        tx: &mut PgConnection,
        kek: &Kek,
    ) -> Result<bool, CommitPointError> {
        let others: Vec<(Uuid, Vec<u8>, String)> = sqlx::query_as(
            "SELECT key_id, wrapped_key, wrap_algorithm FROM subject_key \
             WHERE key_id <> $1 AND kek_id = $2 ORDER BY key_id LIMIT 3",
        )
        .bind(self.key_id)
        .bind(kek.id())
        .fetch_all(&mut *tx)
        .await?;
        Ok(others.iter().any(|(key_id, wrapped, algorithm)| {
            kek.unwrap_key(*key_id, algorithm, wrapped).is_ok()
        }))
    }

    /// Opens the point's EHR id and composition, unwrapping its key under
    /// `kek`.
    ///
    /// # Errors
    ///
    /// Returns [`CommitPointError::KeyUnavailable`] when the key's row is
    /// gone, [`CommitPointError::OtherKek`] when it is wrapped under another
    /// key-encryption key,
    /// [`CommitPointError::KeyUnopened`] when it does not unwrap,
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
            return Err(CommitPointError::OtherKek(self.key_id));
        }
        let subject = kek
            .unwrap_key(self.key_id, &algorithm, &wrapped)
            .map_err(|source| CommitPointError::KeyUnopened {
                key_id: self.key_id,
                source,
            })?;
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
