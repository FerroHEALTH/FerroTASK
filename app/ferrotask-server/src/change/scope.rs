// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The watched templates the poller's grant narrows away: the read scope a
//! change query asks for per template, compared with the scope granted
//! (RFC 6749 §5.1).

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError};

use ferrohealth_smart::scope::ScopeSet;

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
