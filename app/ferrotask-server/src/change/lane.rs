// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The change lane's life: building it, one tick over the feed and the poll,
//! and the rounds it runs until it stops.

use std::sync::Arc;

use ferrotask_cdr::adapter;
use ferrotask_cdr::feed::ItsRestFeed;
use ferrotask_engine::change::FeedDomain;
use ferrotask_store::feed::{self, ChangeSink};
use ferrotask_store::seal::LookupKeys;
use ferrotask_store::store::Store;
use tokio::sync::{Mutex, watch};

use super::{ChangeLane, Identity, Poller, Round, RoundError, Stopped, round};
use crate::audit::AccessLog;
use crate::audit::cdr::Recorder;
use crate::change::health::{AssuranceRefusal, FeedGaps, Refused};
use crate::change::scope::NarrowedScope;
use crate::config::credentials::PrivacyCdr;
use crate::journal::Lane;
use crate::settings::snapshot::{SettingsCache, first_read};

/// What one tick did, which sets the wait before the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ticked {
    /// Whether a read or the poll failed.
    pub failed: bool,
    /// Whether the CDR refused the service identity as below its assurance
    /// minimum.
    pub assurance_refused: bool,
}

/// A change lane that could not be built.
#[derive(Debug, thiserror::Error)]
pub enum LaneBuildError {
    /// The service identity's CDR client does not build.
    #[error(transparent)]
    Client(#[from] ferrotask_cdr::credentials::ServiceClientError),
}

impl<S: ChangeSink> ChangeLane<S> {
    /// The lane that reads the feed of the CDR the settings name under
    /// `identity`, applies its commits to `sink`, and reports the poller's grant narrows away once
    /// [`ChangeLane::reporting_narrowed`] names where; every feed read and
    /// change query is recorded in `access`.
    ///
    /// # Errors
    ///
    /// Returns [`LaneBuildError`] when the token source or the client does
    /// not build.
    pub fn new(
        store: Store,
        settings: Arc<SettingsCache>,
        lane: Arc<Lane>,
        identity: PrivacyCdr,
        lookup: Arc<LookupKeys>,
        sink: S,
        access: AccessLog,
    ) -> Result<Self, LaneBuildError> {
        let recorder = Recorder::new(
            access,
            crate::audit::system(&identity.grant.client_id),
            crate::cdr::location(Arc::clone(&settings)),
        );
        let cdr = crate::cdr::service_cdr(&identity, &settings, None)?.into_cdr();
        let states = crate::cdr::background_cdr(&identity, &settings, &store)?.into_cdr();
        let config = adapter::Config::new(*identity.tls);
        let poller = Poller::Identity(Box::new(Identity {
            grant: identity.grant,
            config,
            cached: Mutex::new(None),
        }));
        Ok(Self {
            store,
            settings,
            lane,
            cdr,
            states,
            poller,
            lookup,
            sink,
            narrowed: NarrowedScope::default(),
            refusal: AssuranceRefusal::default(),
            gaps: FeedGaps::default(),
            recorder,
            committed: Mutex::new(false),
        })
    }

    /// Returns this lane recording in `narrowed` the watched templates the
    /// poller's grant narrows away.
    #[must_use]
    pub fn reporting_narrowed(mut self, narrowed: NarrowedScope) -> Self {
        self.narrowed = narrowed;
        self
    }

    /// Returns this lane recording its `cdr_assurance_refused` answers in
    /// `refusal`.
    #[must_use]
    pub fn reporting(mut self, refusal: AssuranceRefusal) -> Self {
        self.refusal = refusal;
        self
    }

    /// Returns this lane recording the feed gaps a `410` reports in `gaps`.
    #[must_use]
    pub fn reporting_gaps(mut self, gaps: FeedGaps) -> Self {
        self.gaps = gaps;
        self
    }

    /// The lane over `cdr`, a client that acts for the service identity,
    /// each call recorded by `recorder`; its grant is not this lane's, so
    /// nothing is compared with it.
    ///
    /// It is the seam of a harness whose CDR runs with authentication off,
    /// compiled only under the `harness` feature, which no release build
    /// enables; `serve` builds its lane with [`ChangeLane::new`] from the
    /// service identity alone.
    #[cfg(feature = "harness")]
    #[must_use]
    pub fn with_cdr(
        store: Store,
        settings: Arc<SettingsCache>,
        lane: Arc<Lane>,
        cdr: adapter::ItsRestCdr,
        lookup: Arc<LookupKeys>,
        sink: S,
        recorder: Recorder,
    ) -> Self {
        let poller = Poller::Fixed {
            cdr: cdr.clone(),
            registered: Mutex::new(false),
        };
        Self {
            store,
            settings,
            lane,
            states: cdr.clone(),
            cdr,
            poller,
            lookup,
            sink,
            narrowed: NarrowedScope::default(),
            refusal: AssuranceRefusal::default(),
            gaps: FeedGaps::default(),
            recorder,
            committed: Mutex::new(false),
        }
    }

    /// Runs one round: the change feed over both domains when a reader is
    /// set, nothing when the stored name names no reader, and the AQL poll
    /// when none is set, when the feed has no grant for
    /// the reader, or when it lost events, after moving the feed position
    /// past them and the poll position back to when the feed last moved;
    /// then journals the pending erasures while the sink can be written.
    /// Each failure is logged and left for the next round; a
    /// `cdr_assurance_refused` answer is recorded for the health document
    /// and cleared by a tick without one.
    pub async fn tick(&self) -> Ticked {
        let mut ticked = Ticked::default();
        if self.lane.view().writable
            && let Err(error) = feed::journal_pending(self.store.pool(), self.erasures()).await
        {
            tracing::warn!(error = %error, "the pending feed erasures were not journalled");
        }
        let reader = match round::reader(&self.settings) {
            Ok(reader) => reader,
            Err(error) => {
                tracing::error!(
                    error = %error,
                    "the cdr settings name no change feed reader the server has; no round reads the CDR until they do"
                );
                self.failed(&error, &mut ticked);
                return ticked;
            }
        };
        let mut poll = true;
        let mut unpositioned = false;
        if let Some(reader) = reader {
            poll = false;
            let source = self.recorded(ItsRestFeed::new(self.cdr.clone(), reader));
            for domain in FeedDomain::ALL {
                match self.round(&source, domain).await {
                    Ok(Round {
                        stopped: Some(Stopped::Unavailable),
                        ..
                    }) => {
                        tracing::warn!(
                            domain = %domain,
                            "the CDR has no change feed for the configured reader: grant read_change_feed to it; polling instead"
                        );
                        poll = true;
                    }
                    Ok(Round {
                        stopped: Some(Stopped::Pruned { oldest_seq }),
                        ..
                    }) => {
                        tracing::error!(
                            domain = %domain,
                            oldest_seq = ?oldest_seq,
                            "the CDR pruned change events after FerroTASK's position; reconciling by AQL"
                        );
                        self.gaps.report(domain, oldest_seq);
                        if let Err(error) = self.reconcile(domain, oldest_seq).await {
                            tracing::warn!(error = %error, "the feed gap was not reconciled");
                        }
                        poll = true;
                    }
                    Ok(round) => {
                        if round.unpositioned {
                            tracing::warn!(
                                domain = %domain,
                                "the CDR serves the change feed only after its cursor; the AQL poll reads the restore's lost window again"
                            );
                            unpositioned = true;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(domain = %domain, error = %error, "a change feed round failed");
                        self.failed(&error, &mut ticked);
                    }
                }
            }
        }
        if !poll {
            match ferrotask_store::poll::catching_up(self.store.pool()).await {
                Ok(catching_up) => poll = catching_up,
                Err(error) => {
                    tracing::warn!(error = %error, "the restore\'s poll catch-up was not read");
                }
            }
        }
        if (poll || unpositioned)
            && let Err(error) = ferrotask_store::poll::rewind_for_restore(self.store.pool()).await
        {
            tracing::warn!(error = %error, "the poll position was not rewound to the restore point");
        }
        if (poll || unpositioned)
            && let Err(error) = self.poll().await
        {
            tracing::warn!(error = %error, "an AQL poll failed");
            self.failed(&error, &mut ticked);
        }
        if !ticked.assurance_refused {
            self.refusal.set(None);
        }
        ticked
    }

    /// Records the failed round `error` in `ticked`, and a
    /// `cdr_assurance_refused` answer for the health document.
    fn failed(&self, error: &RoundError, ticked: &mut Ticked) {
        ticked.failed = true;
        if let RoundError::Cdr(cdr) = error
            && cdr.assurance_refused()
            && let (Some(status), Some(request_id)) = (cdr.status(), cdr.request_id())
        {
            ticked.assurance_refused = true;
            tracing::error!(
                status = %status,
                request_id = %request_id,
                "cdr_assurance_refused: the CDR's assurance minimum refuses the service identity; list it in the CDR's strong clients"
            );
            self.refusal.set(Some(Refused {
                status,
                request_id: request_id.to_string(),
            }));
        }
    }

    /// Moves the feed position past the events the CDR pruned and the poll
    /// position back to when the feed position last moved, so the next
    /// poll reads the lost window again.
    async fn reconcile(
        &self,
        domain: FeedDomain,
        oldest_seq: Option<u64>,
    ) -> Result<(), RoundError> {
        if let Some(moved) = feed::skip_pruned(self.store.pool(), domain, oldest_seq).await? {
            ferrotask_store::poll::rewind(self.store.pool(), moved).await?;
        }
        Ok(())
    }

    /// Runs a round once the settings are read and then every
    /// `poll_interval_seconds` until `stop` is set, waiting longer after
    /// failed rounds ([`Backoff::round_wait`]).
    ///
    /// [`Backoff::round_wait`]: ferrotask_engine::backoff::Backoff::round_wait
    pub async fn run(self, stop: watch::Receiver<bool>) {
        rounds(
            stop,
            self.settings.read(),
            |failures| self.rounds().round_wait(failures, rand::random()),
            || async { self.tick().await.failed },
        )
        .await;
    }
}

/// Runs `tick` once `ready` ends, then again after the wait `wait` names
/// for the failed rounds in a row, until `stop` is set; `tick` answers
/// whether its round failed.
///
/// The first round runs as soon as the settings are read, so the commits
/// made while no replica read the CDR are applied then, under the reader
/// and the CDR the settings name, not a backoff later. No specification
/// governs this: our own design.
async fn rounds<F>(
    mut stop: watch::Receiver<bool>,
    ready: impl Future<Output = ()>,
    mut wait: impl FnMut(u32) -> std::time::Duration,
    mut tick: impl FnMut() -> F,
) where
    F: Future<Output = bool>,
{
    if !first_read(ready, &mut stop).await {
        return;
    }
    let mut failures = 0u32;
    loop {
        if *stop.borrow() {
            return;
        }
        failures = if tick().await {
            failures.saturating_add(1)
        } else {
            0
        };
        tokio::select! {
            () = tokio::time::sleep(wait(failures)) => {}
            changed = stop.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Duration;

    use tokio::sync::watch;

    use super::rounds;

    #[tokio::test]
    async fn the_first_round_runs_before_any_wait() {
        let (stopping, stop) = watch::channel(false);
        let events = RefCell::new(Vec::new());
        let ticks = RefCell::new(0u32);
        rounds(
            stop,
            std::future::ready(()),
            |failures| {
                events
                    .borrow_mut()
                    .push(format!("wait after {failures} failed"));
                Duration::ZERO
            },
            || async {
                events.borrow_mut().push("round".to_owned());
                *ticks.borrow_mut() += 1;
                let tick = *ticks.borrow();
                if tick == 2 {
                    stopping.send_replace(true);
                }
                tick == 1
            },
        )
        .await;
        let events = events.into_inner();
        assert_eq!(
            Some("round"),
            events.first().map(String::as_str),
            "the lane reads the CDR as it starts: {events:?}"
        );
        assert_eq!(
            ["round", "wait after 1 failed", "round"],
            events.get(..3).unwrap_or_default(),
            "a failed round sets the next wait: {events:?}"
        );
    }

    #[tokio::test]
    async fn a_lane_stopped_before_it_starts_runs_no_round() {
        let (_stopping, stop) = watch::channel(true);
        let ran = RefCell::new(false);
        rounds(
            stop,
            std::future::ready(()),
            |_failures| Duration::ZERO,
            async || {
                *ran.borrow_mut() = true;
                false
            },
        )
        .await;
        assert!(!ran.into_inner(), "a stopped lane reads nothing");
    }

    #[tokio::test]
    async fn the_first_round_waits_for_the_settings() {
        let (stopping, stop) = watch::channel(false);
        let (read, settings) = tokio::sync::oneshot::channel::<()>();
        let events = RefCell::new(Vec::new());
        let lane = rounds(
            stop,
            async {
                settings.await.unwrap();
            },
            |_failures| Duration::ZERO,
            || async {
                events.borrow_mut().push("round");
                stopping.send_replace(true);
                false
            },
        );
        let settings_read = async {
            tokio::task::yield_now().await;
            events.borrow_mut().push("settings read");
            read.send(()).unwrap();
        };
        tokio::join!(lane, settings_read);
        assert_eq!(
            ["settings read", "round"],
            events.into_inner().as_slice(),
            "no round reads the CDR before the settings name it"
        );
    }

    #[tokio::test]
    async fn a_lane_stopped_while_the_settings_are_unread_runs_no_round() {
        let (stopping, stop) = watch::channel(false);
        let ran = RefCell::new(false);
        let lane = rounds(
            stop,
            std::future::pending(),
            |_failures| Duration::ZERO,
            async || {
                *ran.borrow_mut() = true;
                false
            },
        );
        let stopped = async {
            tokio::task::yield_now().await;
            stopping.send_replace(true);
        };
        tokio::join!(lane, stopped);
        assert!(
            !ran.into_inner(),
            "a lane stopped before its first read reads nothing"
        );
    }
}
