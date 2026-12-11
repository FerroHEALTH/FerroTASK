// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Change detection in `serve` (`docs/architecture.md` section 9.3).
//!
//! The change lane reads the reference CDR's change feed, an extension of
//! that CDR, under FerroTASK's service identity as the reader the `cdr`
//! runtime setting names. Every `poll_interval_seconds` it reads both feed
//! domains after FerroTASK's own position, applies each page with the
//! position in one store transaction, then acknowledges the page's last
//! `seq`, so the CDR's cursor never passes what FerroTASK processed. It
//! journals the erasures that waited out a sink outage once the sink can be
//! written. A `404` means no grant names the reader, a `410` that the CDR
//! pruned events after the position; both are reported. The commits go to
//! the watch index of section 9.3, and until it lands to [`Unwatched`],
//! which records that an event arrived and re-evaluates nothing. No
//! specification governs this: our own design.

use std::sync::Arc;
use std::time::Duration;

use ferrotask_cdr::adapter::{Config as CdrConfig, ItsRestCdr, client_tls};
use ferrotask_cdr::credentials::ServiceToken;
use ferrotask_cdr::error::{CdrError, Refusal};
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::change::{ChangeEvent, ChangeFeed, FeedDomain, FeedRead};
use ferrotask_store::feed::{self, ChangeSink, Erasures, FeedError};
use ferrotask_store::seal::LookupKeys;
use ferrotask_store::store::Store;
use sqlx::PgConnection;
use tokio::sync::watch;

use crate::config::credentials::PrivacyCdr;
use crate::journal::Lane;
use crate::settings::snapshot::SettingsCache;

/// What the reference CDR needs for the change lane to read its feed, as
/// `config check` states it (section 9.3).
pub const REQUIREMENTS: &str = "ferrotask: the change lane reads the CDR's change feed under \
[credentials.service_cdr] as the reader the `cdr` runtime setting's change_feed_reader names. \
On the reference CDR the identity's AGENT needs a read_change_feed grant naming that reader, \
[authz.grants] allowed must admit read_change_feed, the token asks for the scope \
__ferroehr.outbox, with [authz.rbac] on the identity needs the CDR's admin role, and \
[record.change_feed] retention must be at least the store's backup horizon plus a week \
(the CDR's default 42d covers a 35-day horizon).";

/// The most events one feed read asks for.
pub const PAGE: u32 = 500;

/// The most pages one round reads of a domain, so a backlog never starves
/// the other domain.
pub const PAGES_PER_ROUND: usize = 20;

/// The sink until the watch index of section 9.3 implements
/// [`ChangeSink`]: it records that a commit arrived, by domain, `seq` and
/// the number of objects it changed, and re-evaluates nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct Unwatched;

impl ChangeSink for Unwatched {
    fn apply(
        &self,
        _tx: &mut PgConnection,
        event: &ChangeEvent,
    ) -> impl Future<Output = Result<(), FeedError>> + Send {
        tracing::debug!(
            domain = %event.domain,
            seq = ?event.seq,
            versions = event.versions.len(),
            "a change event arrived; no watch index re-evaluates it"
        );
        std::future::ready(Ok(()))
    }
}

/// What one round did on one domain.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Round {
    /// The events applied.
    pub applied: usize,
    /// The last `seq` acknowledged, if the round acknowledged one.
    pub acknowledged: Option<u64>,
    /// Why the round stopped before the feed ran dry, if it did.
    pub stopped: Option<Stopped>,
}

/// Why a round stopped reading a domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The CDR answered that no grant in force names the reader.
    Unavailable,
    /// The CDR pruned events after the position.
    Pruned {
        /// The oldest `seq` the CDR holds; `None` for an empty outbox.
        oldest_seq: Option<u64>,
    },
}

/// One replica's change lane.
pub struct ChangeLane<S> {
    store: Store,
    settings: Arc<SettingsCache>,
    lane: Arc<Lane>,
    cdr: ItsRestCdr,
    lookup: LookupKeys,
    sink: S,
}

impl<S> std::fmt::Debug for ChangeLane<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangeLane").finish_non_exhaustive()
    }
}

/// A change lane that could not be built.
#[derive(Debug, thiserror::Error)]
pub enum LaneBuildError {
    /// The CDR's TLS does not build.
    #[error("the CDR's TLS does not build")]
    Tls(#[source] rustls::Error),
    /// The service identity's token source does not build.
    #[error("the service identity's CDR client does not build")]
    Token(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The CDR client does not build.
    #[error("the CDR client does not build")]
    Client(#[source] ferrotask_cdr::adapter::BuildError),
}

impl<S: ChangeSink> ChangeLane<S> {
    /// The lane that reads the feed of the CDR the settings name under
    /// `identity`, and applies its commits to `sink`.
    ///
    /// # Errors
    ///
    /// Returns [`LaneBuildError`] when the TLS, the token source or the
    /// client does not build.
    pub fn new(
        store: Store,
        settings: Arc<SettingsCache>,
        lane: Arc<Lane>,
        identity: PrivacyCdr,
        lookup: LookupKeys,
        sink: S,
    ) -> Result<Self, LaneBuildError> {
        let tls = client_tls(identity.roots).map_err(LaneBuildError::Tls)?;
        let token = ServiceToken::new(identity.grant)
            .map_err(|error| LaneBuildError::Token(Box::new(error)))?;
        let cdr = ItsRestCdr::new(
            &CdrConfig::new(tls),
            crate::cdr::location(Arc::clone(&settings)),
            token,
        )
        .map_err(LaneBuildError::Client)?;
        Ok(Self::with_cdr(store, settings, lane, cdr, lookup, sink))
    }

    /// The lane over `cdr`, a client that acts for the service identity.
    #[must_use]
    pub fn with_cdr(
        store: Store,
        settings: Arc<SettingsCache>,
        lane: Arc<Lane>,
        cdr: ItsRestCdr,
        lookup: LookupKeys,
        sink: S,
    ) -> Self {
        Self {
            store,
            settings,
            lane,
            cdr,
            lookup,
            sink,
        }
    }

    /// The reader the current settings name, if any.
    fn reader(&self) -> Option<Reader> {
        let snapshot = self.settings.current().ok()?;
        let name = snapshot.groups().cdr.change_feed_reader.clone()?;
        Reader::new(&name).ok()
    }

    /// The round interval the current settings name.
    fn interval(&self) -> Duration {
        let seconds = self
            .settings
            .current()
            .map_or(60, |snapshot| snapshot.groups().cdr.poll_interval_seconds);
        Duration::from_secs(u64::from(seconds.max(1)))
    }

    fn erasures(&self) -> Erasures<'_> {
        Erasures {
            signer: self.lane.signer(),
            view: self.lane.view(),
            lookup: &self.lookup,
        }
    }

    /// Reads, applies and acknowledges `domain` through `source` until a
    /// page comes back empty or [`PAGES_PER_ROUND`] pages are read.
    ///
    /// # Errors
    ///
    /// Returns the read's or the acknowledgement's [`CdrError`], or the
    /// store's [`FeedError`]; what was applied before it stays applied.
    pub async fn round<F>(&self, source: &F, domain: FeedDomain) -> Result<Round, RoundError>
    where
        F: ChangeFeed<Error = CdrError> + Sync,
    {
        let mut round = Round::default();
        for _page in 0..PAGES_PER_ROUND {
            let position = feed::position(self.store.pool(), domain).await?;
            let events = match source.read(domain, position.processed, PAGE).await? {
                FeedRead::Page(events) => events,
                FeedRead::Unavailable => {
                    round.stopped = Some(Stopped::Unavailable);
                    return Ok(round);
                }
                FeedRead::Pruned { oldest_seq } => {
                    round.stopped = Some(Stopped::Pruned { oldest_seq });
                    return Ok(round);
                }
            };
            let Some(last) = events.last().and_then(|event| event.seq) else {
                return Ok(round);
            };
            feed::apply(
                self.store.pool(),
                domain,
                &events,
                &self.sink,
                self.erasures(),
            )
            .await?;
            round.applied += events.len();
            match source.acknowledge(domain, last).await {
                Ok(()) => {
                    feed::acknowledged(self.store.pool(), domain, last).await?;
                    round.acknowledged = Some(last);
                }
                // NOTE: docs/architecture.md section 9.3: below the CDR's
                // cursor after a restore, the acknowledgement waits for the
                // position to pass it.
                Err(error) if error.class() == Some(Refusal::Conflict) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(round)
    }

    /// Runs one round over both domains, then journals the pending
    /// erasures while the sink can be written; each failure is logged and
    /// left for the next round.
    pub async fn tick(&self) {
        if self.lane.view().writable
            && let Err(error) = feed::journal_pending(self.store.pool(), self.erasures()).await
        {
            tracing::warn!(error = %error, "the pending feed erasures were not journalled");
        }
        let Some(reader) = self.reader() else {
            return;
        };
        let source = ItsRestFeed::new(self.cdr.clone(), reader);
        for domain in FeedDomain::ALL {
            match self.round(&source, domain).await {
                Ok(Round {
                    stopped: Some(Stopped::Unavailable),
                    ..
                }) => tracing::warn!(
                    domain = %domain,
                    "the CDR has no change feed for the configured reader: grant read_change_feed to it"
                ),
                Ok(Round {
                    stopped: Some(Stopped::Pruned { oldest_seq }),
                    ..
                }) => tracing::error!(
                    domain = %domain,
                    oldest_seq = ?oldest_seq,
                    "the CDR pruned change events after FerroTASK's position"
                ),
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(domain = %domain, error = %error, "a change feed round failed");
                }
            }
        }
    }

    /// Runs a round every `poll_interval_seconds` until `stop` is set.
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        loop {
            tokio::select! {
                () = tokio::time::sleep(self.interval()) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
            if *stop.borrow() {
                return;
            }
            self.tick().await;
        }
    }
}

/// A round that failed.
#[derive(Debug, thiserror::Error)]
pub enum RoundError {
    /// The CDR call failed.
    #[error(transparent)]
    Cdr(#[from] CdrError),
    /// The store refused the page.
    #[error(transparent)]
    Store(#[from] FeedError),
}

/// Starts the change lane of `serve` under `identity`, when one is
/// configured; a lane that does not build is logged and not started.
#[must_use]
pub fn start(
    store: &Store,
    settings: &Arc<SettingsCache>,
    lane: &Arc<Lane>,
    identity: Option<PrivacyCdr>,
    lookup: LookupKeys,
    stop: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    let identity = identity?;
    match ChangeLane::new(
        store.clone(),
        Arc::clone(settings),
        Arc::clone(lane),
        identity,
        lookup,
        Unwatched,
    ) {
        Ok(changes) => Some(tokio::spawn(changes.run(stop))),
        Err(error) => {
            tracing::error!(error = %error, "the change lane does not start");
            None
        }
    }
}
