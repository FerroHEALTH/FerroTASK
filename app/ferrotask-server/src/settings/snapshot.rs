// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The immutable settings snapshot every request reads once at entry.
//!
//! Each replica holds the current settings as one snapshot with its
//! settings version, reloaded when a committed change notifies the
//! settings channel and on every tick, so a replica that missed a
//! notification is behind by at most one tick. A row in a schema version
//! this build does not know is refused, and the replica says so in its
//! health document (`docs/architecture.md` section 25.11). No specification
//! governs this: our own design.

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use ferrotask_store::settings::{CHANNEL, Row, current};
use ferrotask_store::store::Store;
use sqlx::postgres::PgListener;

use crate::indicator::SNAPSHOT_NOTICE;
use crate::settings::schema::Groups;
use crate::settings::{Group, GroupValue, SCHEMA_VERSION};

/// The settings one request reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    version: i64,
    groups: Groups,
    defaults: BTreeSet<Group>,
}

impl Snapshot {
    /// Builds a snapshot from typed groups at `version`, marking each group
    /// that holds its default.
    #[must_use]
    pub fn new(version: i64, groups: Groups) -> Self {
        let defaults = Group::ALL
            .into_iter()
            .filter(|group| GroupValue::of(&groups, *group) == group.default_value())
            .collect();
        Self {
            version,
            groups,
            defaults,
        }
    }

    /// Returns the settings version: the id of the newest approved row.
    #[must_use]
    pub fn version(&self) -> i64 {
        self.version
    }

    /// Returns every group.
    #[must_use]
    pub fn groups(&self) -> &Groups {
        &self.groups
    }

    /// Returns the groups still at their default.
    #[must_use]
    pub fn defaults(&self) -> &BTreeSet<Group> {
        &self.defaults
    }
}

/// Why the settings cannot be served.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Unavailable {
    /// No snapshot has been read yet.
    #[error("the settings have not been read yet")]
    NotRead,
    /// The store answered no settings for a group; `ferrotask migrate`
    /// seeds them.
    #[error("the {0} settings are not seeded; run ferrotask migrate")]
    Unseeded(Group),
    /// A stored row is in a schema version this build does not know.
    #[error("the {group} settings are at schema version {version}, which this build does not know")]
    UnknownSchema {
        /// The group.
        group: Group,
        /// The stored schema version.
        version: i32,
    },
    /// A stored row does not read as its group's schema.
    #[error("the stored {0} settings do not read as their schema")]
    Unreadable(Group),
    /// The store did not answer.
    #[error("the settings could not be read from the store")]
    Store,
}

/// Builds the snapshot of the current rows.
///
/// # Errors
///
/// Returns [`Unavailable`] for a missing group, an unknown schema version
/// or a row that does not read.
pub fn from_rows(rows: &[Row]) -> Result<Snapshot, Unavailable> {
    let mut groups = Groups::default();
    let mut version = 0;
    for group in Group::ALL {
        let row = rows
            .iter()
            .find(|row| row.group == group.name())
            .ok_or(Unavailable::Unseeded(group))?;
        if row.schema_version != SCHEMA_VERSION {
            return Err(Unavailable::UnknownSchema {
                group,
                version: row.schema_version,
            });
        }
        crate::settings::validate::typed(group, &row.value)
            .map_err(|_unreadable| Unavailable::Unreadable(group))?
            .apply(&mut groups);
        version = version.max(row.id);
    }
    Ok(Snapshot::new(version, groups))
}

/// A replica's current settings.
#[derive(Debug)]
pub struct SettingsCache {
    store: Store,
    state: RwLock<Result<Arc<Snapshot>, Unavailable>>,
}

impl SettingsCache {
    /// Creates a cache over `store` that has read nothing yet.
    #[must_use]
    pub fn new(store: Store) -> Arc<Self> {
        Arc::new(Self {
            store,
            state: RwLock::new(Err(Unavailable::NotRead)),
        })
    }

    /// Returns the snapshot a request reads, or why there is none.
    ///
    /// # Errors
    ///
    /// Returns [`Unavailable`] while the settings cannot be served.
    pub fn current(&self) -> Result<Arc<Snapshot>, Unavailable> {
        self.state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Reads the current rows and replaces the snapshot.
    pub async fn refresh(&self) {
        let next = match current(self.store.pool()).await {
            Ok(rows) => from_rows(&rows).map(Arc::new),
            Err(_unread) => Err(Unavailable::Store),
        };
        if let Err(reason) = &next {
            tracing::warn!(reason = %reason, "the settings cannot be served");
        }
        let was_on = self
            .current()
            .is_ok_and(|snapshot| snapshot.groups.decision_record.value_snapshots);
        if !was_on
            && next
                .as_ref()
                .is_ok_and(|snapshot| snapshot.groups.decision_record.value_snapshots)
        {
            tracing::warn!("{SNAPSHOT_NOTICE}");
        }
        *self.state.write().unwrap_or_else(PoisonError::into_inner) = next;
    }

    /// Reads the settings at once, then again on every notification of the
    /// settings channel and on every `tick`, until the task is dropped. The
    /// read that first finds value snapshots on logs that they are.
    pub async fn follow(self: Arc<Self>, tick: Duration) {
        let mut interval = tokio::time::interval(tick);
        let mut listener = None;
        loop {
            if listener.is_none() {
                listener = listen(&self.store).await;
            }
            match listener.as_mut() {
                Some(active) => {
                    tokio::select! {
                        notified = active.recv() => {
                            if notified.is_err() {
                                listener = None;
                            }
                        }
                        _ = interval.tick() => {}
                    }
                }
                None => {
                    interval.tick().await;
                }
            }
            self.refresh().await;
        }
    }
}

// NOTE: FerroTASK #277, docs/architecture.md section 25.11: a listener that does not
// connect leaves the tick, which bounds the lag, so its error is not kept.
async fn listen(store: &Store) -> Option<PgListener> {
    let mut listener = PgListener::connect_with(store.pool()).await.ok()?;
    listener.listen(CHANNEL).await.ok()?;
    Some(listener)
}
