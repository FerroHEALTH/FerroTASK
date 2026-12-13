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

use ferrotask_store::journal::append;
use ferrotask_store::settings::{
    MIGRATE, NewRow, Row, SettingsError, State, current, current_in, insert, insert_under, lock,
};
use ferrotask_store::store::Store;
use serde_json::value::RawValue;

use crate::journal::{Lane, LaneError, Pass, policy};
use crate::settings::snapshot::from_rows;
use crate::settings::{Group, Refused, SCHEMA_VERSION, judge};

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
    /// The publisher run before the job exits.
    pub published: Option<Pass>,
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
    /// The store is in safe mode, or entered it because its cluster
    /// identity changed.
    #[error("the store is in safe mode; no settings migration is written")]
    SafeMode,
    /// The sink cannot be written, so no settings migration is written.
    #[error("the journal sink cannot be written; no settings migration is written")]
    SinkUnavailable,
    /// The committed rows could not be published before the job exits; the
    /// next publisher run appends them.
    #[error("the settings rows are committed but not yet published to the sink")]
    Publish(#[source] LaneError),
    /// The settings the publisher reads do not read.
    #[error("the settings do not read after the migration")]
    Unreadable,
}

impl MigrateError {
    async fn refused(lane: &Lane, error: SettingsError) -> Self {
        match judge(lane, error).await {
            Refused::SafeMode => Self::SafeMode,
            Refused::SinkUnavailable => Self::SinkUnavailable,
            Refused::Other(error) => Self::Store(error),
        }
    }
}

/// Seeds every missing group and migrates every group to this build's
/// schema version with this build's migrations.
///
/// # Errors
///
/// As [`run_to`].
pub async fn run(store: &Store, lane: &Lane) -> Result<Report, MigrateError> {
    run_to(store, lane, MIGRATIONS, SCHEMA_VERSION).await
}

/// Seeds every missing group and migrates every group to `target` with
/// `migrations`, then publishes its rows through `lane` before it returns
/// (`docs/architecture.md` section 8.5).
///
/// # Errors
///
/// Returns [`MigrateError`] for a group with no path to `target` or a step
/// that refuses its value, before anything is written, for a write the
/// store refuses, when the groups committed before it stay committed, and
/// [`MigrateError::Publish`] when the committed rows do not reach the sink.
pub async fn run_to(
    store: &Store,
    lane: &Lane,
    migrations: &[Migration],
    target: i32,
) -> Result<Report, MigrateError> {
    let mut report = Report::default();
    seed(store, lane, &mut report).await?;
    let rows = current(store.pool(), ferrotask_store::page::Window::ALL).await?;
    let snapshot = from_rows(&rows).map_err(|_unreadable| MigrateError::Unreadable)?;
    let policy = policy(snapshot.groups());
    let planned = plan(store, migrations, target).await?;
    report.migrated = apply(store, lane, &planned).await?;
    report.published = Some(lane.pass(policy).await.map_err(MigrateError::Publish)?);
    Ok(report)
}

/// The migration of one group, planned from its current row.
#[derive(Debug, Clone)]
pub struct Planned {
    group: Group,
    replaces: i64,
    from: i32,
    to: i32,
    value: String,
}

/// The migrations planned for every group behind the target.
#[derive(Debug, Clone)]
pub struct Plan<'a> {
    migrations: &'a [Migration],
    target: i32,
    groups: Vec<Planned>,
}

impl Plan<'_> {
    /// Returns the groups the plan migrates, in order.
    #[must_use]
    pub fn groups(&self) -> Vec<Group> {
        self.groups.iter().map(|planned| planned.group).collect()
    }
}

/// Plans the migration of every group behind `target` from its current
/// row, writing nothing.
///
/// # Errors
///
/// Returns [`MigrateError::NoPath`] or [`MigrateError::Step`] for a group
/// that cannot reach `target`, and [`MigrateError::Store`] when the read
/// fails.
pub async fn plan<'a>(
    store: &Store,
    migrations: &'a [Migration],
    target: i32,
) -> Result<Plan<'a>, MigrateError> {
    let mut groups = Vec::new();
    for row in current(store.pool(), ferrotask_store::page::Window::ALL).await? {
        let Some(group) = Group::named(&row.group) else {
            continue;
        };
        if let Some(planned) = plan_group(group, &row, migrations, target)? {
            groups.push(planned);
        }
    }
    Ok(Plan {
        migrations,
        target,
        groups,
    })
}

/// Plans `group` from its current row `row`, or nothing when the row is at
/// `target` or later.
fn plan_group(
    group: Group,
    row: &Row,
    migrations: &[Migration],
    target: i32,
) -> Result<Option<Planned>, MigrateError> {
    if row.schema_version >= target {
        return Ok(None);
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
    Ok(Some(Planned {
        group,
        replaces: row.id,
        from: row.schema_version,
        to: version,
        value,
    }))
}

/// Writes `plan`, one transaction and one journal entry per group, and
/// returns the groups migrated with the versions from and to.
///
/// Each group's transaction takes the settings write lock and reads the
/// group's current row again. A row approved since the plan is planned
/// again from that row, and a group another run already migrated is left
/// as it is, so a migration never replaces any row but the current one.
///
/// # Errors
///
/// Returns [`MigrateError`] for a write the store refuses, or for a row
/// approved since the plan that cannot reach the target; the groups
/// committed before it stay committed.
pub async fn apply(
    store: &Store,
    lane: &Lane,
    plan: &Plan<'_>,
) -> Result<Vec<(Group, i32, i32)>, MigrateError> {
    let mut migrated = Vec::new();
    for planned in &plan.groups {
        let group = planned.group;
        let mut tx = store.pool().begin().await.map_err(SettingsError::from)?;
        lock(&mut tx).await?;
        let Some(now) = current_in(&mut tx, group.name()).await? else {
            continue;
        };
        let replanned;
        let planned = if now.id == planned.replaces {
            planned
        } else if let Some(again) = plan_group(group, &now, plan.migrations, plan.target)? {
            replanned = again;
            &replanned
        } else {
            continue;
        };
        let raw = RawValue::from_string(planned.value.clone())?;
        let entry = RawValue::from_string(serde_json::to_string(&MigrationEntry {
            kind: "settings_migration",
            group: group.name(),
            from: planned.from,
            to: planned.to,
            value: &raw,
        })?)?;
        let inserted = insert(
            &mut tx,
            NewRow {
                group: group.name(),
                schema_version: planned.to,
                value: &raw,
                state: State::Approved,
                replaces: Some(planned.replaces),
                proposal: None,
                proposer: MIGRATE,
                approver: Some(MIGRATE),
                refuser: None,
            },
            &entry,
            lane.signer(),
            lane.view(),
        )
        .await;
        if let Err(error) = inserted {
            drop(tx);
            return Err(MigrateError::refused(lane, error).await);
        }
        tx.commit().await.map_err(SettingsError::from)?;
        migrated.push((group, planned.from, planned.to));
    }
    Ok(migrated)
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
async fn seed(store: &Store, lane: &Lane, report: &mut Report) -> Result<(), MigrateError> {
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
    let appended = match append(&mut tx, lane.signer(), &entry, lane.view()).await {
        Ok(appended) => appended,
        Err(error) => {
            drop(tx);
            return Err(MigrateError::refused(lane, error.into()).await);
        }
    };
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
                refuser: None,
            },
            appended,
        )
        .await?;
    }
    tx.commit().await.map_err(SettingsError::from)?;
    report.seeded = missing;
    Ok(())
}
