// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A claimed point: its row read, and the attempt it opens.

use super::{
    ACT_COLUMN, COMPOSITION_COLUMN, ClaimRow, Claimed, CommitPointError, EHR_COLUMN, Opened, State,
    hash32,
};
use crate::seal::Kek;
use sqlx::PgConnection;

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
    })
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
