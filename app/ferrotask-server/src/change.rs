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
//! health document. A CDR whose assurance minimum does not exempt the
//! service identity answers its reads `401` (RFC 9470 §3): the round fails
//! as `cdr_assurance_refused` with nothing applied, the health document
//! names the status and the request id, and the next round waits with the
//! bounded backoff of section 25.8, reading on from the lane's own
//! position (section 11.3). The commits go to
//! the watch index of section 9.3 ([`Watches`]). No specification governs
//! this: our own design.

use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::sync::{Arc, PoisonError};

use ferrohealth_smart::client::ClientCredentials;
use ferrohealth_smart::scope::{ScopeError, ScopeSet};
use ferrotask_cdr::adapter::{Config as CdrConfig, ItsRestCdr};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_cdr::error::CdrError;
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::change::{ChangeFeed, FeedDomain, FeedRead, poll};
use ferrotask_store::feed::{self, ChangeSink, Erasures, FeedError};
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::store::Store;
use tokio::sync::{Mutex, watch};

use crate::audit::AccessLog;
use crate::audit::cdr::{Recorded, Recorder};
use crate::config::credentials::PrivacyCdr;
use crate::journal::Lane;
use crate::settings::snapshot::SettingsCache;
use crate::watch::Watches;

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
ceiling must cover those templates. The identity authenticates by private_key_jwt with an \
ML-DSA-65 key, and over mutual TLS with a certificate-bound token where tls.client_identity_file \
is set; on a CDR with an assurance minimum, list it in [[authz.strong_clients]] with its issuer, \
client_id, authentication = \"private_key_jwt\" and certificate_bound = true under mutual TLS, \
or every background read answers 401 cdr_assurance_refused.";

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

/// The last `cdr_assurance_refused` answer to a background read, which the
/// health document reads; cheap to clone, clones share one record.
#[derive(Debug, Clone, Default)]
pub struct AssuranceRefusal {
    last: Arc<std::sync::Mutex<Option<Refused>>>,
}

/// A CDR refusal as the health document names it: the status and the
/// request id, never a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The status the CDR answered.
    pub status: http::StatusCode,
    /// The request id FerroTASK sent.
    pub request_id: String,
}

impl AssuranceRefusal {
    /// Returns the last refusal, `None` once a round passed without one.
    #[must_use]
    pub fn last(&self) -> Option<Refused> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Records `refused` as the last refusal, or clears it with `None`.
    pub fn set(&self, refused: Option<Refused>) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = refused;
    }
}

/// One feed gap: the domain and the oldest `seq` the CDR still held.
pub type FeedGap = (String, Option<u64>);

/// The feed gaps the CDR's pruning opened, which the health document reads.
///
/// Each stays reported until the process restarts, since it shows a
/// change-feed retention shorter than the deployment needs
/// (`docs/architecture.md` section 9.3); cheap to clone, clones share one
/// record.
#[derive(Debug, Clone, Default)]
pub struct FeedGaps {
    gaps: Arc<std::sync::Mutex<BTreeSet<FeedGap>>>,
}

impl FeedGaps {
    /// Returns every gap reported, by domain and the oldest `seq` held.
    #[must_use]
    pub fn gaps(&self) -> BTreeSet<FeedGap> {
        self.gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Records that the CDR pruned `domain` after FerroTASK's position,
    /// holding `oldest_seq` as its oldest event.
    pub fn report(&self, domain: FeedDomain, oldest_seq: Option<u64>) {
        self.gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((domain.as_str().to_owned(), oldest_seq));
    }
}

/// What the change lane reports to the health document: the templates its
/// grant narrowed away and its last `cdr_assurance_refused` answer.
#[derive(Debug, Clone, Default)]
pub struct LaneHealth {
    /// The watched templates the poller's grant narrowed away.
    pub narrowed: NarrowedScope,
    /// The last `cdr_assurance_refused` answer.
    pub refusal: AssuranceRefusal,
    /// The feed gaps a `410` reported.
    pub gaps: FeedGaps,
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
    /// Whether the CDR answered the read after a safe mode from its cursor
    /// instead of from FerroTASK's position: a CDR without a positioned
    /// feed (`docs/architecture.md` section 25.1).
    pub unpositioned: bool,
}

/// Returns whether a read after the position `read_from` that served from
/// `first` was answered from the CDR's cursor: its first event is the floor
/// the read after the cursor serves and lies past the next event after the
/// position. A gap the CDR's withheld events leave reads the same way, and
/// the AQL poll it leads to delivers each commit at least once again.
fn unpositioned(read_from: Option<u64>, first: Option<u64>, floor: Option<u64>) -> bool {
    matches!(
        (read_from, first, floor),
        (Some(from), Some(first), Some(floor)) if first == floor && first > from.saturating_add(1)
    )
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
    lookup: Arc<LookupKeys>,
    sink: S,
    narrowed: NarrowedScope,
    refusal: AssuranceRefusal,
    gaps: FeedGaps,
    recorder: Recorder,
}

/// What one tick did, which sets the wait before the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ticked {
    /// Whether a read or the poll failed.
    pub failed: bool,
    /// Whether the CDR refused the service identity as below its assurance
    /// minimum.
    pub assurance_refused: bool,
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
    /// One client that acts for the service identity already: the
    /// harness seam [`ChangeLane::with_cdr`].
    #[cfg(feature = "harness")]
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
    /// Whether the poll stopped because every query slot of the deployment
    /// was held, leaving the rest for the next round.
    pub slots_full: bool,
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
        let config = CdrConfig::new(*identity.tls);
        let token = ServiceToken::new(identity.grant.clone())
            .map_err(|error| LaneBuildError::Token(Box::new(error)))?;
        let cdr = ServiceCdr::new(&config, crate::cdr::location(Arc::clone(&settings)), token)
            .map_err(LaneBuildError::Client)?
            .into_cdr();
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
            narrowed: NarrowedScope::default(),
            refusal: AssuranceRefusal::default(),
            gaps: FeedGaps::default(),
            recorder,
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
        cdr: ItsRestCdr,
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
            cdr,
            poller,
            lookup,
            sink,
            narrowed: NarrowedScope::default(),
            refusal: AssuranceRefusal::default(),
            gaps: FeedGaps::default(),
            recorder,
        }
    }

    /// Returns `port`, each call that reaches patient data recorded in the
    /// lane's access log (`docs/architecture.md` section 11.5).
    fn recorded<P>(&self, port: P) -> Recorded<P> {
        self.recorder.wrap(port)
    }

    /// The poller's client for `scopes`, with the change query registered
    /// on it: under the service identity a new token whenever the watched
    /// templates change, returned beside the client.
    async fn poll_client(
        &self,
        scopes: &ScopeSet,
    ) -> Result<(ItsRestCdr, Option<ServiceToken>), RoundError> {
        match &self.poller {
            #[cfg(feature = "harness")]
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
                let cdr = ServiceCdr::new(
                    config,
                    crate::cdr::location(Arc::clone(&self.settings)),
                    token.clone(),
                )
                .map_err(RoundError::Client)?
                .into_cdr();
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
        let cdr = self.recorded(cdr);
        let mut polled = Polled::default();
        let mut offset = 0;
        for _page in 0..PAGES_PER_ROUND {
            let since = ferrotask_store::poll::since(self.store.pool()).await?;
            // NOTE: docs/architecture.md section 25.6: every replica's AQL poll shares the deployment's poll_in_flight slots.
            let Some(slot) =
                ferrotask_store::poll::slot(self.store.pool(), self.in_flight()).await?
            else {
                polled.slots_full = true;
                break;
            };
            let rows = cdr.query(&poll::request(since, offset, PAGE)).await;
            slot.release().await?;
            let page = poll::page(&rows?)?;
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

    /// The bound on the deployment's AQL queries in flight the current
    /// settings name.
    fn in_flight(&self) -> u32 {
        self.settings
            .current()
            .map_or(1, |snapshot| snapshot.groups().cdr.poll_in_flight)
    }

    /// The round interval the current settings name.
    /// The backoff of the `poll_interval_seconds` in force, at least one
    /// second.
    fn rounds(&self) -> Backoff {
        let seconds = self
            .settings
            .current()
            .map_or(60, |snapshot| snapshot.groups().cdr.poll_interval_seconds);
        Backoff::rounds(NonZeroU64::new(u64::from(seconds)).unwrap_or(NonZeroU64::MIN))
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
        let safe = feed::in_safe_mode(self.store.pool()).await?;
        for _page in 0..PAGES_PER_ROUND {
            let position = feed::position(self.store.pool(), domain).await?;
            let read_from = position.read_after(safe);
            let events = match source.read(domain, read_from, PAGE).await? {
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
            let first = events.first().and_then(|event| event.seq);
            let mut position = feed::apply(
                self.store.pool(),
                domain,
                &events,
                &self.sink,
                self.erasures(),
            )
            .await?;
            round.applied += events.len();
            if safe {
                continue;
            }
            if position.floor_pending {
                position = self.read_floor(source, domain).await?;
                round.unpositioned |= unpositioned(read_from, first, position.ack_floor);
            }
            // NOTE: docs/architecture.md section 9.3: nothing below the floor above the CDR's cursor is acknowledged, so no acknowledgement answers 409.
            if position.acknowledges(last) {
                source.acknowledge(domain, last).await?;
                feed::acknowledged(self.store.pool(), domain, last).await?;
                round.acknowledged = Some(last);
            }
        }
        Ok(round)
    }

    /// Reads the floor of `domain` after a safe mode: the first `seq` a
    /// read after the CDR's cursor serves, which moves no cursor; while
    /// that read serves nothing the floor stays to be read.
    ///
    /// # Errors
    ///
    /// Returns the read's [`CdrError`] or the store's [`FeedError`].
    async fn read_floor<F>(
        &self,
        source: &F,
        domain: FeedDomain,
    ) -> Result<feed::Position, RoundError>
    where
        F: ChangeFeed<Error = CdrError> + Sync,
    {
        if let FeedRead::Page(events) = source.read(domain, None, 1).await?
            && let Some(first) = events.first().and_then(|event| event.seq)
        {
            feed::record_floor(self.store.pool(), domain, first).await?;
        }
        Ok(feed::position(self.store.pool(), domain).await?)
    }

    /// Runs one round: the change feed over both domains when a reader is
    /// set, and the AQL poll when none is, when the feed has no grant for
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
        let mut poll = true;
        let mut unpositioned = false;
        if let Some(reader) = self.reader() {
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

    /// Runs a round every `poll_interval_seconds` until `stop` is set,
    /// waiting longer after failed rounds ([`Backoff::round_wait`]).
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let mut failures = 0u32;
        loop {
            let wait = self.rounds().round_wait(failures, rand::random());
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
            if *stop.borrow() {
                return;
            }
            failures = if self.tick().await.failed {
                failures.saturating_add(1)
            } else {
                0
            };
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
/// configured, with the access log its calls are recorded in, reporting to
/// `health`.
///
/// With `kek`, each change touching a deployed module's data requirement
/// also marks that module for evaluation again.
///
/// A lane that does not build is logged and not started.
#[must_use]
pub fn start(
    store: &Store,
    settings: &Arc<SettingsCache>,
    lane: &Arc<Lane>,
    identity: Option<(PrivacyCdr, AccessLog)>,
    (lookup, kek): (Arc<LookupKeys>, Option<Arc<Kek>>),
    health: LaneHealth,
    stop: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    let (identity, access) = identity?;
    match ChangeLane::new(
        store.clone(),
        Arc::clone(settings),
        Arc::clone(lane),
        identity,
        Arc::clone(&lookup),
        match kek {
            // NOTE: docs/architecture.md section 10.1: a change touching a module's data requirement marks it for evaluation again.
            Some(kek) => Watches::new(lookup).reevaluating(store.pool().clone(), kek),
            None => Watches::new(lookup),
        },
        access,
    ) {
        Ok(changes) => Some(tokio::spawn(
            changes
                .reporting_narrowed(health.narrowed)
                .reporting(health.refusal)
                .reporting_gaps(health.gaps)
                .run(stop),
        )),
        Err(error) => {
            tracing::error!(error = %error, "the change lane does not start");
            None
        }
    }
}
