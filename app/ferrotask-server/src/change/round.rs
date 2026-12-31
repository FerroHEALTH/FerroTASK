// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A round of the change lane: the feed read from its floor, polled or read
//! through the CDR client, and its erasures.

use super::{
    ChangeLane, Identity, PAGE, PAGES_PER_ROUND, Polled, Poller, Round, RoundError, Stopped,
    unpositioned,
};
use crate::audit::cdr::Recorded;
use crate::settings::snapshot::SettingsCache;
use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_cdr::error::CdrError;
use ferrotask_cdr::feed::Reader;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort, PagedError};
use ferrotask_engine::change::{ChangeEvent, ChangeFeed, EventKind, FeedDomain, FeedRead, poll};
use ferrotask_store::feed::{self, ChangeSink, Erasures};
use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::sync::Arc;

impl<S: ChangeSink> ChangeLane<S> {
    /// Returns `port`, each call that reaches patient data recorded in the
    /// lane's access log (`docs/architecture.md` section 11.5).
    pub(super) fn recorded<P>(&self, port: P) -> Recorded<P> {
        self.recorder.wrap(port)
    }

    /// Whether the poller's token could read no template, so no change could
    /// come back; a fixed client's grant is not this lane's to judge.
    fn watches_nothing(&self, templates: &BTreeSet<String>) -> bool {
        match &self.poller {
            #[cfg(feature = "harness")]
            Poller::Fixed { .. } => false,
            Poller::Identity(_) => templates.is_empty(),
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
    /// Under the service identity, no watched template means no change to
    /// look for: the CDR is asked nothing, and the position stays, recorded
    /// on the first poll so the next one with a template reads from there.
    /// Otherwise each watched template the token's granted scope narrowed
    /// away is then reported.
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
        if self.watches_nothing(&templates) {
            ferrotask_store::poll::since(self.store.pool()).await?;
            self.narrowed.observe(&requested, &requested);
            return Ok(Polled::default());
        }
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
            if page.rows < usize::try_from(PAGE).unwrap_or(usize::MAX) {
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

    /// The bound on the deployment's AQL queries in flight the `cdr`
    /// settings in force name.
    fn in_flight(&self) -> u32 {
        self.settings.in_force(|groups| groups.cdr.poll_in_flight)
    }

    /// The backoff of the `poll_interval_seconds` in force, at least one
    /// second.
    pub(super) fn rounds(&self) -> Backoff {
        let seconds = self
            .settings
            .in_force(|groups| groups.cdr.poll_interval_seconds);
        Backoff::rounds(NonZeroU64::new(u64::from(seconds)).unwrap_or(NonZeroU64::MIN))
    }

    pub(super) fn erasures(&self) -> Erasures<'_> {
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
    /// store's [`FeedError`](ferrotask_store::feed::FeedError); what was applied before it stays applied.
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
                FeedRead::Page(events) if safe || domain == FeedDomain::Party => events,
                FeedRead::Page(events) => self.finished(events).await?,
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

    /// Returns `events` without the composition versions that are
    /// incomplete or abandoned, which are no change; each event stays, so
    /// the position moves past it. The event carries no lifecycle state, so
    /// the CDR is asked for those of each contribution that commits a
    /// version of a watched template (`docs/architecture.md` section 9.3).
    ///
    /// # Errors
    ///
    /// Returns [`RoundError`] when the watched templates are not read, or
    /// the query is not registered, does not run or does not read.
    async fn finished(&self, mut events: Vec<ChangeEvent>) -> Result<Vec<ChangeEvent>, RoundError> {
        let watched = ferrotask_store::poll::watched_templates(self.store.pool()).await?;
        for event in &mut events {
            let (EventKind::Commit, Some(ehr), Some(contribution)) =
                (event.kind, &event.ehr_id, &event.contribution)
            else {
                continue;
            };
            if !event.versions.iter().any(|version| {
                version
                    .template_id
                    .as_ref()
                    .is_some_and(|template| watched.contains(template))
            }) {
                continue;
            }
            let cdr = self.recorded(self.states.clone());
            let mut registered = self.committed.lock().await;
            if !*registered {
                cdr.register_query(&poll::committed()).await?;
                *registered = true;
            }
            drop(registered);
            let rows =
                ferrotask_engine::cdr::query_all(&cdr, &poll::committed_request(ehr, contribution))
                    .await
                    .map_err(|failed| match failed {
                        PagedError::Cdr(error) => RoundError::Cdr(error),
                        PagedError::TooMany => RoundError::TooMany,
                    })?;
            let unfinished = poll::unfinished_objects(&rows)?;
            event.versions.retain(|version| {
                version
                    .vo_id
                    .as_ref()
                    .is_none_or(|object| !unfinished.contains(object))
            });
        }
        Ok(events)
    }

    /// Reads the floor of `domain` after a safe mode: the first `seq` a
    /// read after the CDR's cursor serves, which moves no cursor; while
    /// that read serves nothing the floor stays to be read.
    ///
    /// # Errors
    ///
    /// Returns the read's [`CdrError`] or the store's [`FeedError`](ferrotask_store::feed::FeedError).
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
}

/// The reader the `cdr` settings in force name, if any.
///
/// The settings validation refuses a name that names no reader, so a stored
/// name that does not read is a defect the lane reports, never a fallback
/// to the AQL poll.
///
/// # Errors
///
/// Returns [`RoundError::Reader`] when the stored name names no reader.
pub(super) fn reader(settings: &SettingsCache) -> Result<Option<Reader>, RoundError> {
    settings
        .in_force(|groups| groups.cdr.change_feed_reader.clone())
        .map(|name| Reader::new(&name).map_err(RoundError::Reader))
        .transpose()
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::settings::schema::Groups;

    use super::{RoundError, reader};
    use crate::settings::snapshot::SettingsCache;

    fn naming(name: Option<&str>) -> Groups {
        let mut groups = Groups::default();
        groups.cdr.change_feed_reader = name.map(str::to_owned);
        groups
    }

    #[tokio::test]
    async fn a_stored_reader_name_names_the_reader() {
        let settings = SettingsCache::unread().await;
        settings.serve(naming(Some("ferrotask-1")));
        let named = reader(&settings).unwrap();
        assert_eq!(
            Some("ferrotask-1"),
            named.as_ref().map(ferrotask_cdr::feed::Reader::as_str)
        );
    }

    #[tokio::test]
    async fn no_stored_reader_name_names_no_reader() {
        let settings = SettingsCache::unread().await;
        settings.serve(naming(None));
        assert!(
            reader(&settings).unwrap().is_none(),
            "the lane polls by AQL"
        );
    }

    #[tokio::test]
    async fn a_stored_reader_name_that_names_no_reader_is_a_typed_error() {
        let settings = SettingsCache::unread().await;
        for bad in ["", "Ferrotask", "a_b", "1abc"] {
            settings.serve(naming(Some(bad)));
            assert!(
                matches!(reader(&settings), Err(RoundError::Reader(_))),
                "{bad:?} is refused, never read as no reader"
            );
        }
    }
}
