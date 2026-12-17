// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The immutable settings snapshot every request reads once at entry.
//!
//! Each replica holds the current settings as one snapshot with its
//! settings version, reloaded when a committed change notifies the
//! settings channel and on every scheduler tick, so a replica that missed
//! a notification is behind by at most one tick. A row in a schema version
//! this build does not know is refused, and the replica says so in its
//! health document (`docs/architecture.md` section 25.11). No specification
//! governs this: our own design.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ferrotask_store::settings::{CHANNEL, Row, current};
use ferrotask_store::store::Store;
use sqlx::postgres::PgListener;
use tokio::sync::watch;

use crate::indicator::SNAPSHOT_NOTICE;
use crate::settings::validate::FieldError;
use ferrotask_operator_api::settings::schema::Groups;
use ferrotask_operator_api::settings::{Group, GroupValue, SCHEMA_VERSION};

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
    #[error("the stored {group} settings do not read as their schema")]
    Unreadable {
        /// The group.
        group: Group,
        /// The field that does not read.
        #[source]
        field: FieldError,
    },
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
        ferrotask_operator_api::settings::typed(group, &row.value)
            .map_err(|unread| Unavailable::Unreadable {
                group,
                field: unread.into(),
            })?
            .apply(&mut groups);
        version = version.max(row.id);
    }
    Ok(Snapshot::new(version, groups))
}

/// A replica's current settings.
#[derive(Debug)]
pub struct SettingsCache {
    store: Store,
    state: watch::Sender<Result<Arc<Snapshot>, Unavailable>>,
    listening: watch::Sender<bool>,
}

impl SettingsCache {
    /// Creates a cache over `store` that has read nothing yet.
    #[must_use]
    pub fn new(store: Store) -> Arc<Self> {
        Arc::new(Self {
            store,
            state: watch::Sender::new(Err(Unavailable::NotRead)),
            listening: watch::Sender::new(false),
        })
    }

    /// Returns the snapshot a request reads, or why there is none.
    ///
    /// # Errors
    ///
    /// Returns [`Unavailable`] while the settings cannot be served.
    pub fn current(&self) -> Result<Arc<Snapshot>, Unavailable> {
        self.state.borrow().clone()
    }

    /// Waits until the snapshot is at settings version `version` or later.
    pub async fn reached(&self, version: i64) {
        let mut seen = self.state.subscribe();
        // The sender lives as long as `self`, so the wait ends only at the version.
        let _reached = seen
            .wait_for(|state| {
                state
                    .as_ref()
                    .is_ok_and(|snapshot| snapshot.version >= version)
            })
            .await;
    }

    /// Waits until the settings have been read once, whatever the read
    /// answered, so a lane that starts with the replica acts on the stored
    /// settings and never on the cache before its first read.
    pub async fn read(&self) {
        let mut seen = self.state.subscribe();
        // The sender lives as long as `self`, so the wait ends only at a read.
        let _read = seen
            .wait_for(|state| !matches!(state, Err(Unavailable::NotRead)))
            .await;
    }

    /// Answers `read` over the groups a lane paces and bounds its rounds by:
    /// the served snapshot's, or the schema's own defaults while the
    /// settings cannot be served.
    ///
    /// A lane asks only after [`first_read`], so the defaults stand in only
    /// while the store refuses the settings, which the settings indicator
    /// reports. No specification governs this: our own design
    /// (`docs/architecture.md` section 25.11).
    pub fn in_force<T>(&self, read: impl FnOnce(&Groups) -> T) -> T {
        match self.current() {
            Ok(snapshot) => read(snapshot.groups()),
            Err(_unserved) => read(&Groups::default()),
        }
    }

    /// Waits until [`SettingsCache::follow`] listens on the settings channel,
    /// so a change committed from then on notifies this replica.
    pub async fn listening(&self) {
        let mut listening = self.listening.subscribe();
        // The sender lives as long as `self`, so the wait ends only once it listens.
        let _listening = listening.wait_for(|listening| *listening).await;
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
        let _previous = self.state.send_replace(next);
    }

    /// Reads the settings at once, then again on every notification of the
    /// settings channel, until the task is dropped. A listener that cannot
    /// connect, or drops, is tried again every `retry`, and the settings are
    /// read again once it listens, since a change may have committed while
    /// none listened. The read on every scheduler tick is the scheduler's
    /// (section 25.11). The read that first finds value snapshots on logs
    /// that they are.
    #[expect(
        clippy::infinite_loop,
        reason = "the follower runs until its task is dropped, and an async fn cannot return `!`"
    )]
    pub async fn follow(self: Arc<Self>, retry: Duration) {
        let mut listener = None;
        self.refresh().await;
        loop {
            if listener.is_none() {
                listener = listen(&self.store).await;
                self.listening.send_replace(listener.is_some());
                if listener.is_some() {
                    self.refresh().await;
                }
            }
            match listener.as_mut() {
                Some(active) => {
                    if active.recv().await.is_err() {
                        listener = None;
                        self.listening.send_replace(false);
                    } else {
                        self.refresh().await;
                    }
                }
                None => tokio::time::sleep(retry).await,
            }
        }
    }
}

/// Waits for `read`, the replica's first read of its settings, and answers
/// whether the lane runs: `false` once `stop` is set first.
///
/// Every lane `serve` starts awaits this before its first round, so no
/// round acts on the cache before the stored settings answer. No
/// specification governs this: our own design (`docs/architecture.md`
/// section 25.11).
pub async fn first_read(read: impl Future<Output = ()>, stop: &mut watch::Receiver<bool>) -> bool {
    let mut read = std::pin::pin!(read);
    loop {
        if *stop.borrow_and_update() {
            return false;
        }
        tokio::select! {
            () = &mut read => return true,
            changed = stop.changed() => {
                if changed.is_err() {
                    return false;
                }
            }
        }
    }
}

// NOTE: FerroTASK #277, docs/architecture.md section 25.11: a listener that does not
// connect leaves the scheduler tick, which bounds the lag, so its error is not kept.
async fn listen(store: &Store) -> Option<PgListener> {
    let mut listener = PgListener::connect_with(store.pool()).await.ok()?;
    listener.listen(CHANNEL).await.ok()?;
    Some(listener)
}

#[cfg(test)]
impl SettingsCache {
    /// Returns a cache that has read nothing, over a closed store that no
    /// round can reach.
    pub(crate) async fn unread() -> Arc<Self> {
        let url = ferrohealth_secret::secret_url::SecretUrl::new(
            "postgres://app:pw@db.example/ferrotask?sslmode=verify-full",
        );
        let options =
            ferrotask_store::transport::StoreOptions::from_url("store.url", &url).unwrap();
        let store = Store::lazy(&options, 1);
        store.close().await;
        Self::new(store)
    }

    /// Returns the store the cache reads.
    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    /// Serves `groups` as though the store had answered them.
    pub(crate) fn serve(&self, groups: Groups) {
        let _previous = self
            .state
            .send_replace(Ok(Arc::new(Snapshot::new(1, groups))));
    }

    /// Returns how many waits on the cache's state are pending.
    pub(crate) fn waiting(&self) -> usize {
        self.state.receiver_count()
    }
}

/// Asserts that `lane`, started over `cache` before its first read, waits
/// for that read having run no round, and ends once `stopping` is set.
#[cfg(test)]
pub(crate) fn assert_waits_for_the_first_read(
    cache: &SettingsCache,
    stopping: &watch::Sender<bool>,
    lane: impl Future<Output = ()>,
) {
    use std::task::{Context, Waker};
    let mut lane = std::pin::pin!(lane);
    let mut context = Context::from_waker(Waker::noop());
    assert!(
        lane.as_mut().poll(&mut context).is_pending(),
        "the lane waits while the settings are unread"
    );
    assert_eq!(
        1,
        cache.waiting(),
        "the lane waits for the first read and has run no round"
    );
    stopping.send_replace(true);
    assert!(
        lane.as_mut().poll(&mut context).is_ready(),
        "a stop while the lane waits ends it"
    );
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Waker};

    use ferrotask_operator_api::settings::schema::Groups;
    use tokio::sync::watch;

    use super::{SettingsCache, Snapshot, Unavailable, first_read};

    #[tokio::test]
    async fn a_lane_waits_for_the_first_read() {
        let cache = SettingsCache::unread().await;
        let mut read = pin!(cache.read());
        let mut context = Context::from_waker(Waker::noop());
        assert!(
            read.as_mut().poll(&mut context).is_pending(),
            "nothing has been read yet"
        );
        let _previous = cache
            .state
            .send_replace(Ok(Arc::new(Snapshot::new(1, Groups::default()))));
        assert_eq!(Poll::Ready(()), read.as_mut().poll(&mut context));
    }

    #[tokio::test]
    async fn a_read_the_store_refused_ends_the_wait() {
        let cache = SettingsCache::unread().await;
        let _previous = cache.state.send_replace(Err(Unavailable::Store));
        let mut read = pin!(cache.read());
        let mut context = Context::from_waker(Waker::noop());
        assert_eq!(
            Poll::Ready(()),
            read.as_mut().poll(&mut context),
            "a lane acts on the refusal, as the stored settings answered it"
        );
    }

    #[tokio::test]
    async fn the_first_read_lets_the_lane_run() {
        let (_stopping, mut stop) = watch::channel(false);
        let (read, settings) = tokio::sync::oneshot::channel::<()>();
        let mut gate = pin!(first_read(
            async {
                settings.await.unwrap();
            },
            &mut stop
        ));
        let mut context = Context::from_waker(Waker::noop());
        assert!(gate.as_mut().poll(&mut context).is_pending(), "unread");
        read.send(()).unwrap();
        assert_eq!(Poll::Ready(true), gate.as_mut().poll(&mut context));
    }

    #[tokio::test]
    async fn a_stop_before_the_first_read_ends_the_lane() {
        let (stopping, mut stop) = watch::channel(false);
        let mut gate = pin!(first_read(std::future::pending(), &mut stop));
        let mut context = Context::from_waker(Waker::noop());
        assert!(gate.as_mut().poll(&mut context).is_pending(), "unread");
        stopping.send_replace(true);
        assert_eq!(Poll::Ready(false), gate.as_mut().poll(&mut context));
    }

    #[tokio::test]
    async fn a_lane_stopped_before_it_starts_runs_nothing_even_after_a_read() {
        let (stopping, mut stop) = watch::channel(false);
        stopping.send_replace(true);
        assert!(!first_read(std::future::ready(()), &mut stop).await);
    }

    #[tokio::test]
    async fn a_dropped_stop_ends_the_wait() {
        let (stopping, mut stop) = watch::channel(false);
        drop(stopping);
        assert!(!first_read(std::future::pending(), &mut stop).await);
    }

    #[tokio::test]
    async fn the_groups_in_force_are_the_served_ones() {
        let cache = SettingsCache::unread().await;
        let mut groups = Groups::default();
        groups.cdr.poll_interval_seconds = 17;
        let _previous = cache
            .state
            .send_replace(Ok(Arc::new(Snapshot::new(1, groups))));
        assert_eq!(
            17,
            cache.in_force(|groups| groups.cdr.poll_interval_seconds)
        );
    }

    #[tokio::test]
    async fn unserved_settings_put_the_schema_defaults_in_force() {
        let cache = SettingsCache::unread().await;
        let _previous = cache.state.send_replace(Err(Unavailable::Store));
        assert_eq!(
            Groups::default().cdr.poll_in_flight,
            cache.in_force(|groups| groups.cdr.poll_in_flight)
        );
    }
}
