// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The addresses the console serves.
//!
//! An address carries no patient identifier and no listing position: an
//! instance is named by its own uid alone, and a listing posts its page,
//! size and filter (FerroUI `.claude/rules/console-ui.md` §0). The
//! sign-in, callback, sign-out and session routes are
//! `ferrohealth_session::paths`. No specification governs the console's
//! addresses: our own design.

/// The running executions, the console's home.
pub const INSTANCES: &str = "/";

/// One execution, `/instances/{uid}`.
pub const INSTANCE: &str = "/instances/{uid}";

/// The history of one execution, `/instances/{uid}/history`.
pub const HISTORY: &str = "/instances/{uid}/history";

/// The runtime settings of `docs/architecture.md` section 25.11.
pub const SETTINGS: &str = "/settings";

/// One settings group and its open change requests, `/settings/{group}`.
pub const SETTING: &str = "/settings/{group}";

/// The form that names the operator role's claim at first start.
pub const OPERATOR_ROLE: &str = "/settings/roles/operator";

/// A decision on a change request, `/change-requests/{uid}/decision`.
pub const DECISION: &str = "/change-requests/{uid}/decision";

/// The withdrawal of a change request, `/change-requests/{uid}/withdraw`.
pub const WITHDRAW: &str = "/change-requests/{uid}/withdraw";

/// The halt switches and the commit points they hold.
pub const HALTS: &str = "/halts";

/// The form that sets a halt.
pub const HALT_SET: &str = "/halts/set";

/// The form that lifts a halt.
pub const HALT_LIFT: &str = "/halts/lift";

/// The form that releases or discards a held commit point.
pub const HELD_DECISION: &str = "/halts/held";

/// The definitions area's artefacts with their approval state.
pub const ARTEFACTS: &str = "/definitions";

/// One artefact of the definitions area with its approval records and its
/// load report, `/definitions/{id}`.
pub const ARTEFACT: &str = "/definitions/{id}";

/// The deployments and the automation policy in force.
pub const DEPLOYMENTS: &str = "/deployments";

/// The work queues and the scheduler's health.
pub const QUEUES: &str = "/queues";

/// The acceptance and override rates per artefact.
pub const RATES: &str = "/rates";

/// The audit of operator actions.
pub const AUDIT: &str = "/audit";

/// The sign-in page.
pub const SIGN_IN: &str = "/sign-in";

/// The sign-in page a request whose session has ended is sent to.
pub const EXPIRED: &str = "/sign-in/expired";

/// The sign-in page a request is sent to whose access token the OpenID
/// Provider could not renew yet.
pub const UNRENEWED: &str = "/sign-in/unrenewed";

/// Where a sign-out lands when the provider has no end-session endpoint.
pub const SIGNED_OUT: &str = "/sign-in/signed-out";

/// Your preferences, on its Appearance tab.
pub const PREFERENCES: &str = "/preferences";

/// One tab of Your preferences, `/preferences/{section}`.
pub const PREFERENCES_SECTION: &str = "/preferences/{section}";

/// The route every preference posts to.
pub const PREFERENCE: &str = "/preference";

/// The route Reset to defaults posts to.
pub const PREFERENCES_RESET: &str = "/preferences/reset";

/// The favicon.
pub const FAVICON: &str = "/favicon.svg";

/// The brand mark in the light theme.
pub const MARK_LIGHT: &str = "/ferrotask-icon.svg";

/// The brand mark in the dark theme.
pub const MARK_DARK: &str = "/ferrotask-icon-dark.svg";

/// The address of the execution `uid`.
#[must_use]
pub fn instance(uid: &str) -> String {
    format!("/instances/{}", segment(uid))
}

/// The address of the history of the execution `uid`.
#[must_use]
pub fn history(uid: &str) -> String {
    format!("/instances/{}/history", segment(uid))
}

/// The address of the artefact loaded under `id`.
#[must_use]
pub fn artefact(id: &str) -> String {
    format!("/definitions/{}", segment(id))
}

/// The address of the settings group `group`.
#[must_use]
pub fn setting(group: &str) -> String {
    format!("/settings/{}", segment(group))
}

/// The address a decision on the change request `uid` posts to.
#[must_use]
pub fn decision(uid: i64) -> String {
    format!("/change-requests/{uid}/decision")
}

/// The address the withdrawal of the change request `uid` posts to.
#[must_use]
pub fn withdraw(uid: i64) -> String {
    format!("/change-requests/{uid}/withdraw")
}

/// Whether `path` is a sign-in page, drawn for a reader with no session.
#[must_use]
pub fn is_sign_in(path: &str) -> bool {
    path == SIGN_IN
        || path
            .strip_prefix(SIGN_IN)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `text` percent-encoded as one path segment (RFC 3986 §3.3).
#[must_use]
pub fn segment(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// The page `back` names when it is one of the console's own, plain path
/// segments of visible ASCII, and `/` for anything else, so a post never
/// redirects off the console.
#[must_use]
pub fn return_path(back: &str) -> &str {
    let plain = back.starts_with('/')
        && !back.starts_with("//")
        && back
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '\\' | '?' | '#'))
        && !back.split('/').any(|segment| segment == "..");
    if plain { back } else { "/" }
}

#[cfg(test)]
mod tests {
    use super::{instance, is_sign_in, return_path, segment};

    #[test]
    fn a_segment_escapes_every_reserved_character() {
        assert_eq!("a%2Fb%20c%3F", segment("a/b c?"));
        assert_eq!("/instances/x%2F..", instance("x/.."));
    }

    #[test]
    fn a_return_path_never_leaves_the_console() {
        assert_eq!("/halts", return_path("/halts"));
        for hostile in [
            "//evil.example",
            "https://evil.example",
            "/a/../b",
            "/a?b",
            "",
            "/a b",
        ] {
            assert_eq!("/", return_path(hostile), "{hostile}");
        }
    }

    #[test]
    fn only_the_sign_in_pages_are_sign_in_pages() {
        assert!(is_sign_in("/sign-in"));
        assert!(is_sign_in("/sign-in/expired"));
        assert!(!is_sign_in("/sign-inside"));
    }
}
