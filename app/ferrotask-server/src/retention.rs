// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask retention run`, the retention role's job
//! (`docs/architecture.md` sections 8.1 and 8.5).
//!
//! Each run reads the `retention` runtime setting from the store, so a
//! period changed since the last run applies with no restart. It refuses a
//! setting it cannot read, logs a floor lowered under the default with the
//! controller's Art 5(1)(e) assessment reference, and purges: the store's
//! `history_expired` reads the same setting row inside the delete, and the
//! row-level policy holds the role to anchored, oldest-first segments. No
//! specification governs this: our own design.

use ferrotask_store::retention::purge;
use ferrotask_store::settings::{SettingsError, current_in};
use ferrotask_store::store::Store;

use crate::settings::validate::{Invalid, retention_value};
use ferrotask_operator_api::settings::{Group, SCHEMA_VERSION};

/// What one run did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// The rows it deleted.
    pub deleted: u64,
    /// The default period it ran under, in days.
    pub default_days: u32,
}

/// A run that did not purge.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RetentionError {
    /// The store has no approved `retention` row: `migrate` has not seeded
    /// the settings.
    #[error("the store holds no retention setting; run `ferrotask migrate` first")]
    Unseeded,
    /// The row is of a schema version this build does not read.
    #[error(
        "the retention setting is of schema version {found}, and this build reads {SCHEMA_VERSION}"
    )]
    UnknownSchema {
        /// The row's schema version.
        found: i32,
    },
    /// The row does not validate.
    #[error("the retention setting does not validate")]
    Invalid(#[source] Invalid),
    /// The setting could not be read.
    #[error("the retention setting could not be read")]
    Settings(#[source] SettingsError),
    /// A statement failed.
    #[error("a retention statement failed")]
    Store(#[source] sqlx::Error),
}

/// Reads the `retention` setting from `store` and purges the history rows
/// past it.
///
/// # Errors
///
/// Returns [`RetentionError`] when the setting is missing, of an unknown
/// schema version or invalid, or when a statement fails; nothing is deleted
/// then.
pub async fn run(store: &Store) -> Result<Report, RetentionError> {
    let mut connection = store
        .pool()
        .acquire()
        .await
        .map_err(RetentionError::Store)?;
    let row = current_in(&mut connection, Group::Retention.name())
        .await
        .map_err(RetentionError::Settings)?
        .ok_or(RetentionError::Unseeded)?;
    drop(connection);
    if row.schema_version != SCHEMA_VERSION {
        return Err(RetentionError::UnknownSchema {
            found: row.schema_version,
        });
    }
    let retention = retention_value(&row.value).map_err(RetentionError::Invalid)?;
    if let Some(assessment) = retention.floor_assessment.as_deref() {
        tracing::info!(
            floor_days = retention.floor_days,
            assessment,
            "the retention floor is lowered under the controller's Art 5(1)(e) assessment"
        );
    }
    tracing::info!(
        settings_version = row.id,
        default_days = retention.default_days,
        periods = retention.periods.len(),
        "the retention run reads its periods"
    );
    let deleted = purge(store.pool()).await.map_err(RetentionError::Store)?;
    Ok(Report {
        deleted,
        default_days: retention.default_days,
    })
}
