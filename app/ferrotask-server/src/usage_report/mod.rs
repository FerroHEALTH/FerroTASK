// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What FerroTASK puts into the installation report of
//! `ferrohealth-usage-report`.
//!
//! The crate carries `FerroPULSE`'s envelope v2, the reporter, the instance
//! id under `[usage_report] state_dir` and the window the request log fills.
//! FerroTASK adds its `status` (the profile and the store's and the
//! settings' readiness, [`status::Status`]) and its request groups by
//! matched route template ([`grouping`]). A report carries no clinical
//! content, no EHR id, no identifier other than the instance id, no URL and
//! no request path. No specification governs any of this: our own design.

pub mod status;

use std::sync::Arc;
use std::time::Instant;

use axum::http::Method;
use ferrohealth_health::document::State;
use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::Registry;
use ferrohealth_usage_report::envelope::{Key, LicenceGrant, Product, report_git_sha};
use ferrohealth_usage_report::reporter::{Identity, Notice, ProductSection};
use ferrohealth_usage_report::section::UsageReportSection;
use ferrohealth_usage_report::window::Window;
use tokio::task::JoinHandle;

use crate::config::Profile;
use crate::indicator::{self, SETTINGS};
use crate::usage_report::status::Status;

/// What the boot line says about the report.
pub const NOTICE: Notice = Notice {
    contents: "instance id, version, licence type, deployment, uptime, host size, profile, \
               store and settings readiness and coarse request latency per route group",
    switch: "FERROTASK__USAGE_REPORT__ENABLED=false",
    state_dir_variable: "FERROTASK__USAGE_REPORT__STATE_DIR",
    url: "https://ferrotask.eu/docs/operate/usage-report.html",
};

/// Returns the identity of this build.
///
/// The server installs no commercial licence, so it runs under what the
/// Business Source License grants everyone, the non-commercial grant.
#[must_use]
pub fn identity() -> Identity {
    Identity {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        // NOTE: FerroTASK #181: a build that names no revision reports 0000000, as
        // report_git_sha answers for anything the envelope does not admit.
        git_sha: report_git_sha(option_env!("FERROTASK_GIT_SHA").unwrap_or_default()),
        licence: LicenceGrant::NonCommercial,
    }
}

/// Returns an empty window that groups requests with [`grouping`].
#[must_use]
pub fn window() -> Window {
    Window::new(grouping)
}

/// What the report reads of this process: the profile, the readiness
/// indicators under the lifecycle, and the window the request log fills.
#[derive(Debug, Clone)]
pub struct Reported {
    profile: Profile,
    health: Registry,
    lifecycle: Lifecycle,
    window: Arc<Window>,
}

impl Reported {
    /// Returns what the report reads: the `profile`, the `health`
    /// indicators under `lifecycle`, and the request `window`.
    #[must_use]
    pub const fn new(
        profile: Profile,
        health: Registry,
        lifecycle: Lifecycle,
        window: Arc<Window>,
    ) -> Self {
        Self {
            profile,
            health,
            lifecycle,
            window,
        }
    }
}

/// Logs the boot line and, when the report runs, starts its background task
/// over `reported`.
///
/// `ci` is the CI variable the process environment sets, when one is
/// (`ferrohealth_usage_report::section::ci_of`). `None` when the report is
/// off; the report never fails boot.
pub async fn start(
    section: &UsageReportSection,
    reported: Reported,
    started: Instant,
    ci: Option<&'static str>,
) -> Option<JoinHandle<()>> {
    let window = Arc::clone(&reported.window);
    ferrohealth_usage_report::reporter::start(
        section,
        &NOTICE,
        identity(),
        Arc::new(reported),
        window,
        started,
        ci,
    )
    .await
}

impl ProductSection for Reported {
    type Status = Status;
    const PRODUCT: Product = Product::Task;

    fn status(&self) -> impl Future<Output = Status> + Send {
        status_of(self)
    }
}

/// Returns the status of this process as of now.
async fn status_of(state: &Reported) -> Status {
    let report = state.health.readiness(&state.lifecycle).await;
    let up = |name: &str| {
        report
            .indicators
            .iter()
            .find(|indicator| indicator.name == name)
            .map(|indicator| indicator.state == State::Up)
    };
    Status {
        profile: state.profile.into(),
        store_ok: up(indicator::NAME),
        settings_ok: up(SETTINGS),
    }
}

/// Returns the group of a request from its method and the route template it
/// matched, or `None` for a request the report does not count.
///
/// `template` is `None` for a request no route matched, which is `other`.
/// The health routes are probes and are not counted. The API routes join
/// this table with their issues.
#[must_use]
pub fn grouping(_method: &Method, template: Option<&str>) -> Option<Key> {
    let Some(template) = template else {
        return Key::new("other");
    };
    if template == "/" || template == "/health" || template.starts_with("/health/") {
        return None;
    }
    Key::new("other")
}

#[cfg(test)]
mod tests {
    use axum::http::Method;

    use super::grouping;

    fn group(template: Option<&str>) -> Option<String> {
        grouping(&Method::GET, template).map(|key| key.as_str().to_owned())
    }

    #[test]
    fn a_probe_is_not_counted_and_anything_else_is_other() {
        assert_eq!(None, group(Some("/health/readiness")), "readiness");
        assert_eq!(None, group(Some("/health")), "the summary");
        assert_eq!(None, group(Some("/")), "the root");
        assert_eq!(
            Some("other".to_owned()),
            group(None),
            "an unmatched request"
        );
        assert_eq!(
            Some("other".to_owned()),
            group(Some("/ferrotask/rest/openehr/v1/task_execution/{uid}")),
            "a route with no group yet"
        );
    }
}
