// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Where the CDR is: the `cdr` runtime setting's base URL
//! (`docs/architecture.md` sections 9.1 and 25.11).
//!
//! The CDR adapter reads the base URL on every call through [`location`],
//! so an approved change applies to the next call with no restart, and a
//! deployment with none set reaches no CDR. The token exchange of a
//! person's calls reads the scope ceiling the same way, at each exchange
//! ([`onward`]). No specification governs this: our own design.

use std::sync::Arc;

use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::onward::CdrOnward;
use url::Url;

use crate::config::credentials::OnwardCdr;

use crate::settings::snapshot::{SettingsCache, Snapshot};

/// Returns the CDR base URL `snapshot` names, `None` while none is set.
#[must_use]
pub fn base_url(snapshot: &Snapshot) -> Option<Url> {
    // NOTE: docs/architecture.md section 25.11; the settings validation admits only an https URL with a host, so a stored value always parses.
    snapshot
        .groups()
        .cdr
        .base_url
        .as_deref()
        .and_then(|url| Url::parse(url).ok())
}

/// Returns the location the CDR adapter reads per call: the base URL of the
/// replica's current settings, `None` while they cannot be served or name
/// none.
pub fn location(cache: Arc<SettingsCache>) -> impl Fn() -> Option<Url> + Send + Sync + 'static {
    // NOTE: docs/architecture.md section 25.11; settings that cannot be served name no CDR, and the settings indicator reports why.
    move || {
        cache
            .current()
            .ok()
            .and_then(|snapshot| base_url(&snapshot))
    }
}

/// Returns the scope ceiling of the token exchange `snapshot` names, `None`
/// while it names none.
#[must_use]
pub fn scope_ceiling(snapshot: &Snapshot) -> Option<ScopeSet> {
    // NOTE: docs/architecture.md section 25.11; the settings validation admits only RFC 6749 §3.3 scope tokens, so a stored ceiling always parses.
    ScopeSet::parse(&snapshot.groups().cdr.scope_ceiling.join(" "))
        .ok()
        .filter(|scope| !scope.is_empty())
}

/// Returns the onward lane of a person's CDR calls over `table`, asking at
/// each exchange for the ceiling of the replica's current settings.
#[must_use]
pub fn onward(table: OnwardCdr, cache: Arc<SettingsCache>) -> CdrOnward {
    CdrOnward::new(table.lane, table.issuer, move || {
        cache
            .current()
            .ok()
            .and_then(|snapshot| scope_ceiling(&snapshot))
    })
}
