// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The settings migrations `ferrotask migrate` runs after the store
//! migrations (`docs/architecture.md` section 25.11).
//!
//! Every group without a row is seeded at [`SCHEMA_VERSION`] with its safe
//! default, all in one journalled change. A group whose current row is at
//! an older schema version is migrated by the chain of [`Migration`]s to
//! the target version, one transaction and one journal entry per group,
//! under the application journal key. No specification governs this: our
//! own design.

use ferrotask_store::journal::{JournalSigner, append};
use ferrotask_store::settings::{
    NewRow, SettingsError, State, current, insert, insert_under, lock,
};
use ferrotask_store::store::Store;
use serde_json::value::RawValue;

use crate::settings::{Group, SCHEMA_VERSION};

/// The subject the migrations write as.
pub const MIGRATE: &str = "ferrotask migrate";

/// One step of a group's stored value from one schema version to the next.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    /// The group.
    pub group: Group,
    /// The schema version the step reads.
    pub from: i32,
    /// The schema version the step writes.
    pub to: i32,
    /// The step: the stored JSON in, the migrated JSON out.
    pub step: fn(&str) -> Result<String, &'static str>,
}

/// The migrations of this build: none, at the first schema version.
pub const MIGRATIONS: &[Migration] = &[];

/// What the settings migrations did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The groups seeded at their default.
    pub seeded: Vec<Group>,
    /// The groups migrated, with the versions from and to.
    pub migrated: Vec<(Group, i32, i32)>,
}

/// A settings migration that failed; its group's transaction stored
/// nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MigrateError {
    /// The store or the journal refused a write.
    #[error("a settings migration could not be committed")]
    Store(#[from] SettingsError),
    /// No migration leads from the stored version to the target.
    #[error("no settings migration leads the {group} settings from schema version {from} to {to}")]
    NoPath {
        /// The group.
        group: Group,
        /// The stored version.
        from: i32,
        /// The target version.
        to: i32,
    },
    /// A migration step refused the stored value.
    #[error(
        "the {group} settings migration from schema version {from} refused the stored value: {reason}"
    )]
    Step {
        /// The group.
        group: Group,
        /// The version the step reads.
        from: i32,
        /// Why.
        reason: &'static str,
    },
    /// A value could not be encoded.
    #[error("a settings migration could not be encoded")]
    Encode(#[from] serde_json::Error),
}

/// Seeds every missing group and migrates every group to this build's
/// schema version with this build's migrations.
///
/// # Errors
///
/// As [`run_to`].
pub async fn run(store: &Store, signer: &dyn JournalSigner) -> Result<Report, MigrateError> {
    run_to(store, signer, MIGRATIONS, SCHEMA_VERSION).await
}

/// Seeds every missing group and migrates every group to `target` with
/// `migrations`.
///
/// # Errors
///
/// Returns [`MigrateError`] for a group with no path to `target` or a step
/// that refuses its value, before anything is written, and for a write the
/// store refuses, when the groups committed before it stay committed.
pub async fn run_to(
    store: &Store,
    signer: &dyn JournalSigner,
    migrations: &[Migration],
    target: i32,
) -> Result<Report, MigrateError> {
    let mut report = Report::default();
    seed(store, signer, &mut report).await?;
    let mut planned = Vec::new();
    for row in current(store.pool()).await? {
        let Some(group) = Group::named(&row.group) else {
            continue;
        };
        if row.schema_version >= target {
            continue;
        }
        let mut value = row.value.clone();
        let mut version = row.schema_version;
        while version < target {
            let step = migrations
                .iter()
                .find(|m| m.group == group && m.from == version)
                .ok_or(MigrateError::NoPath {
                    group,
                    from: version,
                    to: target,
                })?;
            value = (step.step)(&value).map_err(|reason| MigrateError::Step {
                group,
                from: version,
                reason,
            })?;
            version = step.to;
        }
        planned.push((group, row.id, row.schema_version, version, value));
    }
    for (group, replaces, from, to, value) in planned {
        let raw = RawValue::from_string(value)?;
        let entry = RawValue::from_string(serde_json::to_string(&MigrationEntry {
            kind: "settings_migration",
            group: group.name(),
            from,
            to,
            value: &raw,
        })?)?;
        let mut tx = store.pool().begin().await.map_err(SettingsError::from)?;
        lock(&mut tx).await?;
        insert(
            &mut tx,
            NewRow {
                group: group.name(),
                schema_version: to,
                value: &raw,
                state: State::Approved,
                replaces: Some(replaces),
                proposal: None,
                proposer: MIGRATE,
                approver: Some(MIGRATE),
            },
            &entry,
            signer,
        )
        .await?;
        tx.commit().await.map_err(SettingsError::from)?;
        report.migrated.push((group, from, to));
    }
    Ok(report)
}

#[derive(serde::Serialize)]
struct MigrationEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    group: &'static str,
    from: i32,
    to: i32,
    value: &'a RawValue,
}

#[derive(serde::Serialize)]
struct SeedEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    schema_version: i32,
    groups: Vec<(&'static str, &'a RawValue)>,
}

/// Seeds every group with no row, at its default, in one transaction under
/// one journal entry.
async fn seed(
    store: &Store,
    signer: &dyn JournalSigner,
    report: &mut Report,
) -> Result<(), MigrateError> {
    let mut tx = store.pool().begin().await.map_err(SettingsError::from)?;
    lock(&mut tx).await?;
    let present: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT setting_group FROM setting WHERE state = 'approved'")
            .fetch_all(&mut *tx)
            .await
            .map_err(SettingsError::from)?;
    let missing: Vec<Group> = Group::ALL
        .into_iter()
        .filter(|group| !present.iter().any(|name| name == group.name()))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let values = missing
        .iter()
        .map(|group| {
            Ok((
                *group,
                RawValue::from_string(group.default_value().to_json()?)?,
            ))
        })
        .collect::<Result<Vec<_>, serde_json::Error>>()?;
    let entry = RawValue::from_string(serde_json::to_string(&SeedEntry {
        kind: "settings_seed",
        schema_version: SCHEMA_VERSION,
        groups: values
            .iter()
            .map(|(group, raw)| (group.name(), raw.as_ref()))
            .collect(),
    })?)?;
    let seq = append(&mut tx, signer, &entry)
        .await
        .map_err(SettingsError::from)?;
    for (group, raw) in &values {
        insert_under(
            &mut tx,
            NewRow {
                group: group.name(),
                schema_version: SCHEMA_VERSION,
                value: raw,
                state: State::Approved,
                replaces: None,
                proposal: None,
                proposer: MIGRATE,
                approver: Some(MIGRATE),
            },
            seq,
        )
        .await?;
    }
    tx.commit().await.map_err(SettingsError::from)?;
    report.seeded = missing;
    Ok(())
}
