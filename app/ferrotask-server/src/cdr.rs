// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Where the CDR is: the `cdr` runtime setting's base URL
//! (`docs/architecture.md` sections 9.1 and 25.11).
//!
//! The CDR adapter reads the base URL on every call through [`location`],
//! so an approved change applies to the next call with no restart, and a
//! deployment with none set reaches no CDR. No specification governs this:
//! our own design.

use std::sync::Arc;

use url::Url;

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
