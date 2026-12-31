// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One process's journal lane (`docs/architecture.md` sections 8.5 and
//! 25.1): its journal key, the sink, its view of the sink, and the
//! publisher with the check around it.
//!
//! A replica runs [`Lane::follow`]: a pass right after each control-plane
//! commit on the replica, on each journal entry any replica or job writes
//! (the `journal_outbox` notification), again after `publish_interval` of
//! the `journal` runtime setting when a pass failed, and at rest once a
//! minute. Each pass reads the sink's highest entry, runs the
//! check, enters safe mode on a restore or a fork, and publishes. A CLI that
//! commits a control-plane change runs one [`Lane::pass`] before it exits.
//! No specification governs this: our own design.

use std::sync::Arc;
use std::time::Duration;

use ferrotask_store::journal::check::{Finding, Restore, check};
use ferrotask_store::journal::lift::{LiftError, read_sink};
use ferrotask_store::journal::publish::{Outcome, PublishError, Published, SegmentPolicy, publish};
use ferrotask_store::journal::replay::Keyring;
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::journal::{
    JournalError, JournalSigner, SigningRole, SinkHead, SinkView, Watch,
};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::record::HeadRecord;
use ferrotask_store::store::Store;
use tokio::sync::Notify;

use crate::settings::snapshot::SettingsCache;
use crate::wake::{REST, Wake};
use ferrohealth_server::run::Failure;
use ferrotask_operator_api::settings::schema::Groups;

/// One journal pass that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LaneError {
    /// The sink could not be read or written; the backlog waits.
    #[error("the sink could not be read or written")]
    Sink(#[source] PublishError),
    /// The check or the safe mode entry failed.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// A privacy or signer command found a restore or a fork; it runs only
    /// once the server has entered safe mode (section 8.5, "The check").
    #[error("the store lost a change the sink holds, or forks from it; safe mode is not yet set")]
    NotInSafeMode,
}

/// What one pass did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    /// What the check found before publishing.
    pub finding: Finding,
    /// The sequence of the safe mode entry the pass committed, if any.
    pub entered: Option<i64>,
    /// The publisher run.
    pub published: Published,
}

/// What one check found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// What the check found.
    pub finding: Finding,
    /// The sequence of the safe mode entry the check committed, if any.
    pub entered: Option<i64>,
}

/// One process's journal lane.
pub struct Lane {
    store: Store,
    sink: Sink,
    signer: Arc<dyn JournalSigner>,
    watch: Watch,
    wake: Notify,
}

impl std::fmt::Debug for Lane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lane")
            .field("watch", &self.watch)
            .finish_non_exhaustive()
    }
}

/// Returns the segment policy of `groups`: the `journal` segment interval
/// and the default history period of `retention` (section 8.5).
#[must_use]
pub const fn policy(groups: &Groups) -> SegmentPolicy {
    SegmentPolicy {
        interval_months: groups.journal.segment_interval_months,
        period_days: groups.retention.default_days,
    }
}

impl Lane {
    /// Creates the lane of a process that signs with `signer`.
    #[must_use]
    pub fn new(store: Store, sink: Sink, signer: Arc<dyn JournalSigner>) -> Arc<Self> {
        Arc::new(Self {
            store,
            sink,
            signer,
            watch: Watch::default(),
            wake: Notify::new(),
        })
    }

    /// Returns what the process last read of the sink, which every append
    /// is checked against.
    #[must_use]
    pub fn view(&self) -> SinkView {
        self.watch.view()
    }

    /// Returns the journal key.
    #[must_use]
    pub fn signer(&self) -> &dyn JournalSigner {
        self.signer.as_ref()
    }

    /// Returns the sink.
    #[must_use]
    pub const fn sink(&self) -> &Sink {
        &self.sink
    }

    /// Wakes the publisher after a control-plane commit.
    pub fn committed(&self) {
        self.wake.notify_one();
    }

    /// Takes `highest`, the sink's highest entry as a lift read it, in place
    /// of what the process saw before, and wakes the publisher.
    pub fn lifted(&self, highest: Option<SinkHead>) {
        self.watch.reset(highest);
        self.wake.notify_one();
    }

    /// Records that the sink could not be read.
    pub fn sink_unread(&self) {
        self.watch.unavailable();
    }

    /// Enters safe mode for a restore an append found, allocated above the
    /// sink's highest entry the process last read, and returns the entry's
    /// sequence, or `None` when the store is in safe mode already.
    ///
    /// # Errors
    ///
    /// Returns [`JournalError`] when the entry is not stored.
    pub async fn enter_safe_mode(&self) -> Result<Option<i64>, JournalError> {
        enter_safe_mode(self.store.pool(), self.signer.as_ref(), self.view().highest).await
    }

    /// Reads the newest head checkpoint the sink holds.
    ///
    /// # Errors
    ///
    /// Returns [`LaneError::Sink`] when the sink cannot be read, which
    /// marks it unavailable.
    pub async fn newest_head(&self) -> Result<Option<HeadRecord>, LaneError> {
        match self.sink.latest_head().await {
            Ok(head) => Ok(head),
            Err(error) => {
                self.watch.unavailable();
                Err(LaneError::Sink(PublishError::Sink(error)))
            }
        }
    }

    /// Reads the sink's highest entry into the process's view.
    async fn read_highest(&self) -> Result<Option<SinkHead>, LaneError> {
        let highest = match self.sink.highest_journal().await {
            Ok(highest) => highest.map(|(seq, entry_hash)| SinkHead { seq, entry_hash }),
            Err(error) => {
                self.watch.unavailable();
                return Err(LaneError::Sink(PublishError::Sink(error)));
            }
        };
        self.watch.saw(highest);
        Ok(highest)
    }

    /// Runs the check of section 8.5, as a start and a scheduler tick do:
    /// reads the sink's highest entry and its newest head checkpoint,
    /// compares them and the cluster identity with the store, and enters
    /// safe mode on a restore.
    ///
    /// # Errors
    ///
    /// Returns [`LaneError::Sink`] when the sink cannot be read, which
    /// marks it unavailable, and [`LaneError::Journal`] when the store
    /// refuses.
    pub async fn check(&self) -> Result<Checked, LaneError> {
        let highest = self.read_highest().await?;
        let newest = self.newest_head().await?;
        let mut finding = check(self.store.pool(), highest, newest.as_ref()).await?;
        if let Finding::Restore(Restore::JournalLost { published, .. }) = finding {
            // Another process may have published it after the first read of the sink.
            let again = self.read_highest().await?;
            if again.is_some_and(|sink| sink.seq >= published) {
                finding = Finding::Consistent;
            }
        }
        let mut entered = None;
        if let Finding::Restore(restore) = finding {
            if self.signer.role() != SigningRole::Application {
                return Err(LaneError::NotInSafeMode);
            }
            tracing::error!(
                ?restore,
                "the store and the journal sink do not hold the same changes; entering safe mode"
            );
            entered = self.enter_safe_mode().await?;
        }
        Ok(Checked { finding, entered })
    }

    /// Runs one pass: the [`Lane::check`], then publishes under `policy`,
    /// and enters safe mode on a fork.
    ///
    /// # Errors
    ///
    /// Returns [`LaneError::Sink`] when the sink cannot be read or written,
    /// which marks it unavailable, and [`LaneError::Journal`] when the store
    /// refuses.
    pub async fn pass(&self, policy: SegmentPolicy) -> Result<Pass, LaneError> {
        let Checked {
            finding,
            mut entered,
        } = self.check().await?;
        let published = match publish(self.store.pool(), &self.sink, policy).await {
            Ok(published) => published,
            Err(PublishError::Store(error)) => return Err(LaneError::Journal(error.into())),
            Err(PublishError::Journal(error)) => return Err(LaneError::Journal(error)),
            Err(error) => {
                self.watch.unavailable();
                return Err(LaneError::Sink(error));
            }
        };
        self.watch.saw(published.highest);
        if let Outcome::Fork { seq } = published.outcome {
            if self.signer.role() != SigningRole::Application {
                return Err(LaneError::NotInSafeMode);
            }
            tracing::error!(seq, "the journal forks from the sink; entering safe mode");
            entered = entered.or(self.enter_safe_mode().await?);
        }
        Ok(Pass {
            finding,
            entered,
            published,
        })
    }

    /// Reads the sink whole for the safe mode in effect, for the lift, under
    /// the journal certificates `keys`.
    ///
    /// # Errors
    ///
    /// As [`read_sink`]: what of the sink refuses the lift, or why it was not
    /// read.
    pub async fn read_sink(&self, keys: &Keyring) -> Result<(), LiftError> {
        read_sink(self.store.pool(), &self.sink, keys).await
    }

    /// Runs a pass, and in safe mode reads the sink whole after it, so the
    /// reading holds what the pass published.
    async fn step(&self, policy: SegmentPolicy, keys: &Keyring) -> Result<(), LaneError> {
        let pass = self.pass(policy).await?;
        if (matches!(pass.finding, Finding::SafeMode(_)) || pass.entered.is_some())
            && let Err(error) = self.read_sink(keys).await
        {
            tracing::warn!(error = %error, "safe mode is not lifted yet");
        }
        Ok(())
    }

    /// Runs a pass once the settings are read, then after each commit and
    /// each journal entry written, again after the `publish_interval` in
    /// force when it failed, and once a minute at rest, until `stop` is set. In safe mode each pass
    /// also reads the sink whole under the journal certificates `keys`.
    pub async fn follow(
        self: Arc<Self>,
        settings: Arc<SettingsCache>,
        keys: Arc<Keyring>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) {
        let Some(written) = Wake::after_first_read(
            ferrotask_store::wake::JOURNAL,
            settings.read(),
            &mut stop,
            &self.store,
        )
        .await
        else {
            return;
        };
        loop {
            let interval = Duration::from_secs(u64::from(
                settings.in_force(|groups| groups.journal.publish_interval_seconds),
            ));
            let rest = match settings.current() {
                Ok(snapshot) => match self.step(policy(snapshot.groups()), &keys).await {
                    Ok(()) => REST,
                    Err(error) => {
                        tracing::warn!(error = %error, backlog = true, "the journal pass failed");
                        interval
                    }
                },
                // NOTE: no specification governs this: our own design; with no segment policy served, nothing is published until the settings are.
                Err(_unserved) => interval,
            };
            tokio::select! {
                () = self.wake.notified() => {}
                () = written.woken() => {}
                () = tokio::time::sleep(rest) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
        }
    }
}

/// The privacy store and the journal lane its privacy role signs through.
pub(crate) async fn privacy_lane(
    options: Option<&ferrotask_store::transport::StoreOptions>,
    key: crate::config::keys::JournalKey,
    sink: Sink,
) -> Result<(Store, Arc<Lane>), Failure> {
    let store = crate::connect(options, "store.privacy_url").await?;
    let lane = Lane::new(
        store.clone(),
        sink,
        Arc::new(key.into_role(SigningRole::Privacy)),
    );
    Ok((store, lane))
}

/// Publishes what `lane` owes before the privacy `job` writes, and returns
/// the store's segment policy.
pub(crate) async fn passed(
    store: &Store,
    lane: &Lane,
    job: &str,
) -> Result<SegmentPolicy, Failure> {
    let policy = crate::store_policy(store).await?;
    lane.pass(policy).await.map_err(|error| {
        Failure::from(error)
            .with_context(format!("the journal sink or the store refuses the {job}"))
    })?;
    Ok(policy)
}

/// A signer invented for a test whose lane signs nothing.
#[cfg(test)]
struct Unsigning;

#[cfg(test)]
impl JournalSigner for Unsigning {
    fn role(&self) -> SigningRole {
        SigningRole::Application
    }

    fn fingerprint(&self) -> [u8; 32] {
        [0; 32]
    }

    fn sign(&self, _entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        Err("a test signer signs nothing".into())
    }
}

#[cfg(test)]
impl Lane {
    /// Returns a lane over `store` for a test whose lane signs and
    /// publishes nothing.
    pub(crate) fn invented(store: &Store) -> Arc<Self> {
        let sink = Sink::File(ferrotask_store::sink::file::FileSink::new(
            std::env::temp_dir().join("ferrotask-unpublished"),
        ));
        Self::new(store.clone(), sink, Arc::new(Unsigning))
    }
}

/// The keyring of one key invented for a test that verifies nothing.
#[cfg(test)]
pub(crate) fn invented_keyring() -> Arc<Keyring> {
    let key = ferrohealth_openpgp_pq::key::Key::generate(&["journal-test"]).unwrap();
    let certificate = key.certificate().clone();
    Arc::new(Keyring::new(
        certificate.clone(),
        certificate.clone(),
        certificate,
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::settings::snapshot::{SettingsCache, assert_waits_for_the_first_read};

    use super::Lane;

    #[tokio::test]
    async fn the_journal_lane_runs_no_pass_before_the_first_read() {
        let cache = SettingsCache::unread().await;
        let lane = Lane::invented(cache.store());
        let (stopping, stop) = tokio::sync::watch::channel(false);
        assert_waits_for_the_first_read(
            &cache,
            &stopping,
            lane.follow(Arc::clone(&cache), super::invented_keyring(), stop),
        );
    }
}
