// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Change detection in `serve` (`docs/architecture.md` section 9.3).
//!
//! The change lane reads the reference CDR's change feed, an extension of
//! that CDR, under FerroTASK's service identity as the reader the `cdr`
//! runtime setting names. Once the replica has read its settings, and
//! every `poll_interval_seconds` after, it reads both feed domains after
//! FerroTASK's own position, applies each page with the position in one
//! store transaction, then acknowledges the page's last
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

use std::sync::Arc;

use ferrohealth_smart::client::ClientCredentials;
use ferrohealth_smart::scope::{ScopeError, ScopeSet};
use ferrotask_cdr::adapter::{self, ItsRestCdr};
use ferrotask_cdr::credentials::ServiceToken;
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::change::poll;
use ferrotask_store::feed::FeedError;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::store::Store;
use tokio::sync::{Mutex, watch};

use crate::audit::AccessLog;
use crate::audit::cdr::Recorder;
use crate::change::health::{AssuranceRefusal, FeedGaps, LaneHealth};
use crate::change::scope::NarrowedScope;
use crate::config::credentials::PrivacyCdr;
use crate::journal::Lane;
use crate::settings::snapshot::SettingsCache;
use crate::watch::Watches;

pub mod health;
pub mod lane;
mod round;
pub mod scope;

/// What the reference CDR needs for the change lane to read its feed, as
/// `config check` states it (section 9.3).
pub const REQUIREMENTS: &str = "ferrotask: the change lane reads the CDR's change feed under \
[credentials.service_cdr] as the reader the `cdr` runtime setting's change_feed_reader names. \
On the reference CDR the identity's AGENT needs a read_change_feed grant naming that reader, \
[authz.grants] allowed must admit read_change_feed, the token asks for the scope \
__ferroehr.outbox, with [authz.rbac] on the identity needs the CDR's admin role, and \
[record.change_feed] retention must be at least the store's backup horizon plus a week \
(the CDR's default 42d covers a 35-day horizon). Where it polls with AQL instead, the token \
asks for system/aql-eu.ferrotask::<hash>.crs, the hash being that of the change query's text, \
and system/composition-<template>.r for \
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
    /// The client that asks for the lifecycle states of a contribution, each
    /// call under its own scope.
    states: ItsRestCdr,
    poller: Poller,
    lookup: Arc<LookupKeys>,
    sink: S,
    narrowed: NarrowedScope,
    refusal: AssuranceRefusal,
    gaps: FeedGaps,
    recorder: Recorder,
    /// Whether the query for a contribution's lifecycle states is
    /// registered.
    committed: Mutex<bool>,
}

/// The service identity's grant and the poller's client and token per
/// scope set.
struct Identity {
    grant: ClientCredentials,
    config: adapter::Config,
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
    /// The answer for one contribution runs past the last offset.
    #[error("a contribution holds more versions than a paged read reaches")]
    TooMany,
    /// The poller's token source does not build.
    #[error("the poller's token source does not build")]
    Token(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The poller's client does not build.
    #[error("the poller's CDR client does not build")]
    Client(#[source] adapter::BuildError),
    /// The stored `change_feed_reader` names no reader.
    #[error("the stored change feed reader name names no reader")]
    Reader(#[source] CdrError),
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
            Some(kek) => Watches::new(lookup).reevaluating(kek),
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
