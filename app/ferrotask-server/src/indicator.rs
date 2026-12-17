// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The readiness indicators of the store, the settings, the value
//! snapshots and the CDR's location, and the facts of the info document.
//!
//! The store is down while no session reaches PostgreSQL or the schema
//! owner has not applied every migration of this build. The settings are
//! down while the replica cannot serve them. The snapshot indicator is
//! degraded while snapshots are on, so the health document says the store
//! holds priority-category data. The CDR indicator is degraded while the
//! `cdr` setting names no base URL, so nothing evaluates against a CDR.
//! The poll scope indicator is degraded while the AQL poller's granted
//! scope does not read every watched template (RFC 6749 §5.1).
//!
//! No specification governs health probes: our own design.

use ferrohealth_health::registry::{Check, HealthIndicator, Outcome};
use std::sync::Arc;

use ferrotask_store::store::{Schema, Store};

use crate::change::health::{AssuranceRefusal, FeedGaps, Refused};
use crate::change::scope::NarrowedScope;
use crate::settings::snapshot::SettingsCache;
use ferrotask_operator_api::settings::SCHEMA_VERSION;

/// The name the indicator answers under in the readiness document.
pub const NAME: &str = "store";

/// Asks the store which migrations are applied.
#[derive(Debug, Clone)]
pub struct StoreIndicator {
    store: Store,
}

impl StoreIndicator {
    /// Returns the indicator of `store`.
    #[must_use]
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

impl HealthIndicator for StoreIndicator {
    fn name(&self) -> &'static str {
        NAME
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move {
            match self.store.schema().await {
                Ok(Schema::Current) => Outcome::up(),
                Ok(Schema::Behind { missing }) => Outcome::down(format!(
                    "{missing} migration(s) are not applied; run ferrotask migrate"
                )),
                Ok(Schema::Ahead { unknown }) => Outcome::down(format!(
                    "the store holds {unknown} migration(s) this build does not carry"
                )),
                Ok(Schema::Changed { changed }) => Outcome::down(format!(
                    "{changed} applied migration(s) differ from the ones this build carries"
                )),
                // NOTE: no specification governs this: our own design; the driver's message may name the host, so only the fact goes out.
                Err(_unreachable) => Outcome::down("the store does not answer"),
            }
        })
    }
}

/// The name the settings indicator answers under.
pub const SETTINGS: &str = "settings";

/// The name the snapshot indicator answers under in the readiness document.
pub const SNAPSHOTS: &str = "value_snapshots";

/// What the start log and the health document say while snapshots are on.
pub const SNAPSHOT_NOTICE: &str =
    "value snapshots are on: decision records store each input's value, priority-category data";

/// Down while the replica cannot serve its settings: not read, not seeded,
/// unreadable, or in a schema version this build does not know
/// (`docs/architecture.md` section 25.11).
#[derive(Debug, Clone)]
pub struct SettingsIndicator {
    cache: Arc<SettingsCache>,
}

impl SettingsIndicator {
    /// Returns the indicator over `cache`.
    #[must_use]
    pub fn new(cache: Arc<SettingsCache>) -> Self {
        Self { cache }
    }
}

impl HealthIndicator for SettingsIndicator {
    fn name(&self) -> &'static str {
        SETTINGS
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move {
            match self.cache.current() {
                Ok(_) => Outcome::up(),
                Err(reason) => Outcome::down(reason.to_string()),
            }
        })
    }
}

/// Degraded while value snapshots are on, so the health document says the
/// store holds priority-category data; up otherwise, and so still ready
/// (`docs/architecture.md` section 8.4).
#[derive(Debug, Clone)]
pub struct SnapshotIndicator {
    cache: Arc<SettingsCache>,
}

impl SnapshotIndicator {
    /// Returns the indicator over `cache`.
    #[must_use]
    pub fn new(cache: Arc<SettingsCache>) -> Self {
        Self { cache }
    }
}

impl HealthIndicator for SnapshotIndicator {
    fn name(&self) -> &'static str {
        SNAPSHOTS
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move {
            if self
                .cache
                .current()
                .is_ok_and(|snapshot| snapshot.groups().decision_record.value_snapshots)
            {
                Outcome::degraded(SNAPSHOT_NOTICE)
            } else {
                Outcome::up()
            }
        })
    }
}

/// The name the CDR indicator answers under in the readiness document.
pub const CDR: &str = "cdr";

/// What the health document says while no CDR base URL is set.
pub const CDR_UNSET: &str =
    "no CDR base URL is set in the cdr runtime setting; nothing evaluates against a CDR";

/// Degraded while the `cdr` runtime setting names no base URL.
///
/// A fresh deployment names none; the indicator is up once one is set
/// (`docs/architecture.md` sections 9.1 and 25.11). Degraded keeps the
/// replica ready, since every other route still serves.
#[derive(Debug, Clone)]
pub struct CdrIndicator {
    cache: Arc<SettingsCache>,
}

impl CdrIndicator {
    /// Returns the indicator over `cache`.
    #[must_use]
    pub fn new(cache: Arc<SettingsCache>) -> Self {
        Self { cache }
    }
}

/// What the health document says while the settings, and so the CDR's
/// location, cannot be served.
pub const CDR_UNKNOWN: &str = "the CDR location is unknown while the settings cannot be served";

/// Returns the CDR indicator's outcome for the current settings `snapshot`,
/// `None` while they cannot be served.
#[must_use]
pub fn cdr_outcome(snapshot: Option<&crate::settings::snapshot::Snapshot>) -> Outcome {
    match snapshot.map(crate::cdr::base_url) {
        Some(Some(_)) => Outcome::up(),
        Some(None) => Outcome::degraded(CDR_UNSET),
        None => Outcome::degraded(CDR_UNKNOWN),
    }
}

impl HealthIndicator for CdrIndicator {
    fn name(&self) -> &'static str {
        CDR
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move { cdr_outcome(self.cache.current().ok().as_deref()) })
    }
}

/// The name the poll scope indicator answers under in the readiness
/// document.
pub const POLL_SCOPE: &str = "cdr_poll_scope";

/// Returns the poll scope indicator's outcome while the poller's grant
/// narrowed `templates` away: degraded naming each, up for none.
#[must_use]
pub fn poll_scope_outcome(templates: &std::collections::BTreeSet<String>) -> Outcome {
    if templates.is_empty() {
        return Outcome::up();
    }
    let names = templates
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    Outcome::degraded(format!(
        "the AQL poller's granted scope does not read the watched template(s) {names}; \
         their changes are missed until the CDR client's registered ceiling covers them"
    ))
}

/// Degraded while the AQL poller's granted scope narrowed a watched
/// template's read scope away, naming each such template.
///
/// Degraded keeps the replica ready, since every other template and route
/// still serves. No specification governs this: our own design.
#[derive(Debug, Clone)]
pub struct PollScopeIndicator {
    narrowed: NarrowedScope,
}

impl PollScopeIndicator {
    /// Returns the indicator over `narrowed`.
    #[must_use]
    pub fn new(narrowed: NarrowedScope) -> Self {
        Self { narrowed }
    }
}

impl HealthIndicator for PollScopeIndicator {
    fn name(&self) -> &'static str {
        POLL_SCOPE
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move { poll_scope_outcome(&self.narrowed.templates()) })
    }
}

/// The name the background assurance indicator answers under in the
/// readiness document.
pub const ASSURANCE: &str = "cdr_assurance";

/// Returns the background assurance indicator's outcome over the last
/// `cdr_assurance_refused` answer: degraded naming its status and request
/// id, up for none.
#[must_use]
pub fn assurance_outcome(refused: Option<&Refused>) -> Outcome {
    match refused {
        None => Outcome::up(),
        Some(refused) => Outcome::degraded(format!(
            "cdr_assurance_refused: the CDR answered {} (request {}) to the service identity's \
             background read, below its assurance minimum; list the service identity in the \
             CDR's strong clients",
            refused.status, refused.request_id
        )),
    }
}

/// Degraded while the CDR's assurance minimum refuses the service
/// identity's background reads (`docs/architecture.md` section 11.3).
///
/// Degraded keeps the replica ready, since a person's calls still serve
/// under their own token. No specification governs this: our own design.
#[derive(Debug, Clone)]
pub struct AssuranceIndicator {
    refusal: AssuranceRefusal,
}

impl AssuranceIndicator {
    /// Returns the indicator over `refusal`.
    #[must_use]
    pub fn new(refusal: AssuranceRefusal) -> Self {
        Self { refusal }
    }
}

impl HealthIndicator for AssuranceIndicator {
    fn name(&self) -> &'static str {
        ASSURANCE
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move { assurance_outcome(self.refusal.last().as_ref()) })
    }
}

/// The name the feed gap indicator answers under in the readiness document.
pub const FEED_GAP: &str = "cdr_feed_gap";

/// Returns the feed gap indicator's outcome over `gaps`: degraded naming
/// each domain and the oldest `seq` the CDR held, up for none.
#[must_use]
pub fn feed_gap_outcome(
    gaps: &std::collections::BTreeSet<crate::change::health::FeedGap>,
) -> Outcome {
    if gaps.is_empty() {
        return Outcome::up();
    }
    let named = gaps
        .iter()
        .map(|(domain, oldest)| match oldest {
            Some(oldest) => format!("{domain} (oldest held {oldest})"),
            None => format!("{domain} (none held)"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    Outcome::degraded(format!(
        "the CDR pruned change events FerroTASK had not read on {named}; the AQL reconciliation \
         read the gap again. Set the CDR's [record.change_feed] retention to at least the backup \
         horizon plus a week"
    ))
}

/// Degraded once the CDR answered `410` to a feed read: the change-feed
/// retention is shorter than the deployment needs (`docs/architecture.md`
/// section 9.3).
///
/// Degraded keeps the replica ready, since the AQL reconciliation covered
/// the gap. No specification governs this: our own design.
#[derive(Debug, Clone)]
pub struct FeedGapIndicator {
    gaps: FeedGaps,
}

impl FeedGapIndicator {
    /// Returns the indicator over `gaps`.
    #[must_use]
    pub fn new(gaps: FeedGaps) -> Self {
        Self { gaps }
    }
}

impl HealthIndicator for FeedGapIndicator {
    fn name(&self) -> &'static str {
        FEED_GAP
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move { feed_gap_outcome(&self.gaps.gaps()) })
    }
}

/// The facts `/health/info` names: the settings version, the schema
/// version, each group still at its default, and whether value snapshots
/// are on.
#[expect(
    clippy::disallowed_types,
    reason = "the info document is a wire seam whose facts ferrohealth-server takes as JSON values"
)]
pub fn facts(
    cache: Arc<SettingsCache>,
) -> impl Fn() -> serde_json::Map<String, serde_json::Value> + Send + Sync {
    move || {
        let mut facts = serde_json::Map::new();
        facts.insert("settings_schema_version".to_owned(), SCHEMA_VERSION.into());
        match cache.current() {
            Ok(snapshot) => {
                facts.insert("settings_version".to_owned(), snapshot.version().into());
                facts.insert(
                    "settings_at_default".to_owned(),
                    snapshot
                        .defaults()
                        .iter()
                        .map(|group| serde_json::Value::from(group.name()))
                        .collect::<Vec<_>>()
                        .into(),
                );
                facts.insert(
                    "value_snapshots".to_owned(),
                    snapshot.groups().decision_record.value_snapshots.into(),
                );
            }
            Err(reason) => {
                facts.insert("settings_unavailable".to_owned(), reason.to_string().into());
            }
        }
        facts
    }
}
