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
//! pruned events after the position; both are reported, and both turn to
//! the AQL poll, which also runs when no reader is set: FerroTASK's one
//! registered change query from its own poll position, under a token that
//! asks to run that query and to read exactly the templates the
//! deployments watch. It compares the scope the token was granted with
//! the scope it asked for (RFC 6749 §5.1) and reports each watched
//! template whose read scope the grant narrowed away, in the log and the
//! health document. The commits go to
//! the watch index of section 9.3, and until it lands to [`Unwatched`],
//! which records that an event arrived and re-evaluates nothing. No
//! specification governs this: our own design.

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use ferrohealth_smart::client::ClientCredentials;
use ferrohealth_smart::scope::{ScopeError, ScopeSet};
use ferrotask_cdr::adapter::{Config as CdrConfig, ItsRestCdr, client_tls};
use ferrotask_cdr::credentials::ServiceToken;
use ferrotask_cdr::error::{CdrError, Refusal};
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::change::{ChangeEvent, ChangeFeed, FeedDomain, FeedRead, poll};
use ferrotask_store::feed::{self, ChangeSink, Erasures, FeedError};
use ferrotask_store::seal::LookupKeys;
use ferrotask_store::store::Store;
use sqlx::PgConnection;
use tokio::sync::{Mutex, watch};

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
(the CDR's default 42d covers a 35-day horizon). Where it polls with AQL instead, the token \
asks for system/aql-eu.ferrotask::changes_since.s and system/composition-<template>.r for \
each template the deployments watch, never composition-*, so the client's registered \
ceiling must cover those templates.";

/// The most events one feed read asks for.
pub const PAGE: u32 = 500;

/// The most pages one round reads of a domain, so a backlog never starves
/// the other domain.
pub const PAGES_PER_ROUND: usize = 20;

/// The prefix and suffix of the read scope of one template, between which
/// the template id stands.
const TEMPLATE_READ: (&str, &str) = ("system/composition-", ".r");

/// Returns the templates whose read scope `requested` names and `granted`
/// lacks, in byte order.
#[must_use]
pub fn narrowed(requested: &ScopeSet, granted: &ScopeSet) -> BTreeSet<String> {
    let (prefix, suffix) = TEMPLATE_READ;
    requested
        .difference(granted)
        .filter_map(|token| token.strip_prefix(prefix)?.strip_suffix(suffix))
        .map(str::to_owned)
        .collect()
}

/// The watched templates the poller's last grant narrowed away, which the
/// health document reads; cheap to clone, clones share one record.
#[derive(Debug, Clone, Default)]
pub struct NarrowedScope {
    templates: Arc<std::sync::Mutex<BTreeSet<String>>>,
}

impl NarrowedScope {
    /// Returns the templates the last grant narrowed away.
    #[must_use]
    pub fn templates(&self) -> BTreeSet<String> {
        self.templates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Records the templates `granted` narrowed away of `requested`, warns
    /// once for each that the previous grant covered, and returns those.
    pub fn observe(&self, requested: &ScopeSet, granted: &ScopeSet) -> BTreeSet<String> {
        let now = narrowed(requested, granted);
        let mut held = self
            .templates
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let fresh: BTreeSet<String> = now.difference(&held).cloned().collect();
        for template in &fresh {
            tracing::warn!(
                template = %template,
                "the poller's granted scope does not read this watched template; its changes are missed until the client's registered ceiling covers it"
            );
        }
        for template in held.difference(&now) {
            tracing::info!(template = %template, "the poller's granted scope reads this watched template again");
        }
        *held = now;
        fresh
    }
}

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
    poller: Poller,
    lookup: LookupKeys,
    sink: S,
    narrowed: NarrowedScope,
}

/// The service identity's grant and the poller's client and token per
/// scope set.
struct Identity {
    grant: ClientCredentials,
    config: CdrConfig,
    cached: Mutex<Option<(ScopeSet, ItsRestCdr, ServiceToken)>>,
}

/// Where the poller's client comes from: the service identity, asking for
/// the scopes of the templates watched now, or a fixed client.
enum Poller {
    /// A client per scope set, built from the service identity's grant.
    Identity(Box<Identity>),
    /// One client that acts for the service identity already.
    Fixed {
        cdr: ItsRestCdr,
        registered: Mutex<bool>,
    },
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

/// What one poll did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Polled {
    /// The commits applied.
    pub applied: usize,
    /// The instant the next poll reads from.
    pub since: Option<jiff::Timestamp>,
}

impl<S: ChangeSink> ChangeLane<S> {
    /// The lane that reads the feed of the CDR the settings name under
    /// `identity`, applies its commits to `sink`, and records in `narrowed`
    /// the watched templates the poller's grant narrows away.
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
        narrowed: NarrowedScope,
    ) -> Result<Self, LaneBuildError> {
        let tls = client_tls(identity.roots).map_err(LaneBuildError::Tls)?;
        let config = CdrConfig::new(tls);
        let token = ServiceToken::new(identity.grant.clone())
            .map_err(|error| LaneBuildError::Token(Box::new(error)))?;
        let cdr = ItsRestCdr::new(&config, crate::cdr::location(Arc::clone(&settings)), token)
            .map_err(LaneBuildError::Client)?;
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
            poller,
            lookup,
            sink,
            narrowed,
        })
    }

    /// The lane over `cdr`, a client that acts for the service identity;
    /// its grant is not this lane's, so nothing is compared with it.
    #[must_use]
    pub fn with_cdr(
        store: Store,
        settings: Arc<SettingsCache>,
        lane: Arc<Lane>,
        cdr: ItsRestCdr,
        lookup: LookupKeys,
        sink: S,
    ) -> Self {
        let poller = Poller::Fixed {
            cdr: cdr.clone(),
            registered: Mutex::new(false),
        };
        Self {
            store,
            settings,
            lane,
            cdr,
            poller,
            lookup,
            sink,
            narrowed: NarrowedScope::default(),
        }
    }

    /// The poller's client for `scopes`, with the change query registered
    /// on it: under the service identity a new token whenever the watched
    /// templates change, returned beside the client.
    async fn poll_client(
        &self,
        scopes: &ScopeSet,
    ) -> Result<(ItsRestCdr, Option<ServiceToken>), RoundError> {
        match &self.poller {
            Poller::Fixed { cdr, registered } => {
                let mut registered = registered.lock().await;
                if !*registered {
                    cdr.register_query(&poll::stored()).await?;
                    *registered = true;
                }
                Ok((cdr.clone(), None))
            }
            Poller::Identity(identity) => {
                let Identity {
                    grant,
                    config,
                    cached,
                } = identity.as_ref();
                let mut cached = cached.lock().await;
                if let Some((held, cdr, token)) = cached.as_ref()
                    && held == scopes
                {
                    return Ok((cdr.clone(), Some(token.clone())));
                }
                let mut grant = grant.clone();
                grant.scope = Some(scopes.clone());
                let token =
                    ServiceToken::new(grant).map_err(|error| RoundError::Token(Box::new(error)))?;
                let cdr = ItsRestCdr::new(
                    config,
                    crate::cdr::location(Arc::clone(&self.settings)),
                    token.clone(),
                )
                .map_err(RoundError::Client)?;
                cdr.register_query(&poll::stored()).await?;
                *cached = Some((scopes.clone(), cdr.clone(), token.clone()));
                Ok((cdr, Some(token)))
            }
        }
    }

    /// Polls with the change query from the poll position, a page at a
    /// time, until a page comes back short or [`PAGES_PER_ROUND`] pages are
    /// read, applying each page with the position.
    ///
    /// Under the service identity, each watched template the token's
    /// granted scope narrowed away is then reported.
    ///
    /// # Errors
    ///
    /// Returns [`RoundError`] when a watched template id is no scope token,
    /// the client does not build, the query is not registered or does not
    /// run, a page does not read, or the store refuses it; what was applied
    /// before it stays applied.
    pub async fn poll(&self) -> Result<Polled, RoundError> {
        let templates = ferrotask_store::poll::watched_templates(self.store.pool()).await?;
        let requested = ScopeSet::parse(&poll::scopes(&templates)).map_err(RoundError::Scope)?;
        let (cdr, token) = self.poll_client(&requested).await?;
        let mut polled = Polled::default();
        let mut offset = 0;
        for _page in 0..PAGES_PER_ROUND {
            let since = ferrotask_store::poll::since(self.store.pool()).await?;
            let rows = cdr.query(&poll::request(since, offset, PAGE)).await?;
            let page = poll::page(&rows)?;
            let moved = ferrotask_store::poll::apply(
                self.store.pool(),
                &page.events,
                page.latest,
                &self.sink,
            )
            .await?;
            polled.applied += page.events.len();
            polled.since = Some(moved);
            if page.events.len() < usize::try_from(PAGE).unwrap_or(usize::MAX) {
                break;
            }
            // NOTE: no specification governs this: our own design; a full
            // page at one instant reads on by offset rather than again.
            offset = if moved > since {
                0
            } else {
                offset.saturating_add(PAGE)
            };
        }
        // NOTE: RFC 6749 §5.1, a grant narrower than the request names its
        // scope; read after the queries, the token is the one they ran under.
        if let Some(granted) = token.as_ref().and_then(ServiceToken::granted_scope) {
            self.narrowed.observe(&requested, &granted);
        }
        Ok(polled)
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

    /// Runs one round: the change feed over both domains when a reader is
    /// set, and the AQL poll when none is, when the feed has no grant for
    /// the reader, or when it lost events, after moving the feed position
    /// past them and the poll position back to when the feed last moved;
    /// then journals the pending erasures while the sink can be written.
    /// Each failure is logged and left for the next round.
    pub async fn tick(&self) {
        if self.lane.view().writable
            && let Err(error) = feed::journal_pending(self.store.pool(), self.erasures()).await
        {
            tracing::warn!(error = %error, "the pending feed erasures were not journalled");
        }
        let mut poll = true;
        if let Some(reader) = self.reader() {
            poll = false;
            let source = ItsRestFeed::new(self.cdr.clone(), reader);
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
                        if let Err(error) = self.reconcile(domain, oldest_seq).await {
                            tracing::warn!(error = %error, "the feed gap was not reconciled");
                        }
                        poll = true;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(domain = %domain, error = %error, "a change feed round failed");
                    }
                }
            }
        }
        if poll && let Err(error) = self.poll().await {
            tracing::warn!(error = %error, "an AQL poll failed");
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
    /// The poll's page does not read.
    #[error(transparent)]
    Poll(#[from] poll::PollError),
    /// The poller's token source does not build.
    #[error("the poller's token source does not build")]
    Token(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The poller's client does not build.
    #[error("the poller's CDR client does not build")]
    Client(#[source] ferrotask_cdr::adapter::BuildError),
    /// A watched template id is no RFC 6749 §3.3 scope token.
    #[error("a watched template id is no OAuth 2.0 scope token")]
    Scope(#[source] ScopeError),
}

/// Starts the change lane of `serve` under `identity`, when one is
/// configured, recording in `narrowed` the watched templates its grant
/// narrows away; a lane that does not build is logged and not started.
#[must_use]
pub fn start(
    store: &Store,
    settings: &Arc<SettingsCache>,
    lane: &Arc<Lane>,
    identity: Option<PrivacyCdr>,
    lookup: LookupKeys,
    narrowed: NarrowedScope,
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
        narrowed,
    ) {
        Ok(changes) => Some(tokio::spawn(changes.run(stop))),
        Err(error) => {
            tracing::error!(error = %error, "the change lane does not start");
            None
        }
    }
}
