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

/// The form that releases or discards the selected held commit points.
pub const HELD_DECISION: &str = "/queues/held";

/// The retry now of a commit point in `commit pending`.
pub const PENDING_RETRY: &str = "/queues/retry";

/// The definitions area's artefacts with their approval state.
pub const ARTEFACTS: &str = "/definitions";

/// One artefact of the definitions area on its Overview tab,
/// `/definitions/{id}`.
pub const ARTEFACT: &str = "/definitions/{id}";

/// The Approvals tab of an artefact, `/definitions/{id}/approvals`.
pub const ARTEFACT_APPROVALS: &str = "/definitions/{id}/approvals";

/// The Automation tab of an artefact, `/definitions/{id}/automation`.
pub const ARTEFACT_AUTOMATION: &str = "/definitions/{id}/automation";

/// The History tab of an artefact, `/definitions/{id}/history`.
pub const ARTEFACT_HISTORY: &str = "/definitions/{id}/history";

/// A lifecycle move of an artefact, `/definitions/{id}/lifecycle`.
pub const ARTEFACT_LIFECYCLE: &str = "/definitions/{id}/lifecycle";

/// A new version of an artefact in another state, `/definitions/{id}/version`.
pub const ARTEFACT_VERSION: &str = "/definitions/{id}/version";

/// The upload of an artefact's signed published version,
/// `/definitions/{id}/publication`.
pub const ARTEFACT_PUBLICATION: &str = "/definitions/{id}/publication";

/// An approval of an artefact, `/definitions/{id}/approval`.
pub const ARTEFACT_APPROVAL: &str = "/definitions/{id}/approval";

/// A grant on an artefact, `/definitions/{id}/grant`.
pub const ARTEFACT_GRANT: &str = "/definitions/{id}/grant";

/// The withdrawal of a grant on an artefact, `/definitions/{id}/withdrawal`.
pub const ARTEFACT_WITHDRAWAL: &str = "/definitions/{id}/withdrawal";

/// The task definition library: the loaded task definitions.
pub const TASK_DEFINITIONS: &str = "/task-definitions";

/// One task definition of the library with the plans that use it,
/// `/task-definitions/{id}`.
pub const TASK_DEFINITION: &str = "/task-definitions/{id}";

/// The authoring form of a new definition of one kind, `/authoring/{form}`.
pub const AUTHORING: &str = "/authoring/{form}";

/// The authoring form of a new version of an artefact,
/// `/definitions/{id}/edit`.
pub const ARTEFACT_EDIT: &str = "/definitions/{id}/edit";
/// The retirement of an artefact, `/definitions/{id}/retirement`.
pub const ARTEFACT_RETIREMENT: &str = "/definitions/{id}/retirement";

/// The comparison of two versions of an artefact, `/definitions/{id}/compare`.
pub const ARTEFACT_COMPARE: &str = "/definitions/{id}/compare";

/// The deployments and the automation policy in force.
pub const DEPLOYMENTS: &str = "/deployments";

/// The form that turns the automation policy's deployment switch on or
/// off.
pub const AUTOMATION_SWITCH: &str = "/deployments/automation";

/// The work queues and the scheduler's health.
pub const QUEUES: &str = "/queues";

/// The acceptance and override rates per artefact.
pub const RATES: &str = "/rates";

/// The audit of operator actions.
pub const AUDIT: &str = "/audit";

/// The sign-in page.
pub const SIGN_IN: &str = "/sign-in";

/// The sign-in page in one of its states, `/sign-in/{state}`.
pub const SIGN_IN_STATE: &str = "/sign-in/{state}";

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

/// The address of the tab `tab` of the artefact loaded under `id`.
#[must_use]
pub fn artefact_tab(id: &str, tab: ArtefactTab) -> String {
    match tab.segment() {
        Some(last) => format!("/definitions/{}/{last}", segment(id)),
        None => artefact(id),
    }
}

/// A tab of an artefact's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtefactTab {
    /// [`ARTEFACT`]: the state, the facts and the next step.
    Overview,
    /// [`ARTEFACT_APPROVALS`]: the approval records and the approval.
    Approvals,
    /// [`ARTEFACT_AUTOMATION`]: the load report and the grants.
    Automation,
    /// [`ARTEFACT_HISTORY`]: the versions and the dated records.
    History,
}

impl ArtefactTab {
    /// Every tab, in the order the page draws them.
    pub const ALL: [Self; 4] = [
        Self::Overview,
        Self::Approvals,
        Self::Automation,
        Self::History,
    ];

    /// The last segment of the tab's route, `None` for the Overview.
    #[must_use]
    pub const fn segment(self) -> Option<&'static str> {
        match self {
            Self::Overview => None,
            Self::Approvals => Some("approvals"),
            Self::Automation => Some("automation"),
            Self::History => Some("history"),
        }
    }

    /// The page the tab is.
    #[must_use]
    pub const fn page(self) -> Page {
        match self {
            Self::Overview => Page::Artefact,
            Self::Approvals => Page::ArtefactApprovals,
            Self::Automation => Page::ArtefactAutomation,
            Self::History => Page::ArtefactHistory,
        }
    }
}

/// The address of the task definition loaded under `id` in the library.
#[must_use]
pub fn task_definition(id: &str) -> String {
    format!("/task-definitions/{}", segment(id))
}

/// The address of the authoring form whose segment is `form`.
#[must_use]
pub fn authoring(form: &str) -> String {
    format!("/authoring/{}", segment(form))
}

/// The address of the form of a new version of the artefact loaded under
/// `id`.
#[must_use]
pub fn artefact_edit(id: &str) -> String {
    format!("/definitions/{}/edit", segment(id))
}

/// The address of the comparison of the artefact loaded under `id` with
/// another version of it.
#[must_use]
pub fn artefact_compare(id: &str) -> String {
    format!("/definitions/{}/compare", segment(id))
}

/// The address the change `action` on the artefact loaded under `id`
/// posts to, one of the `ARTEFACT_` routes by its last segment.
#[must_use]
pub fn artefact_change(id: &str, action: ArtefactChange) -> String {
    format!("/definitions/{}/{}", segment(id), action.segment())
}

/// A change posted on an artefact's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtefactChange {
    /// [`ARTEFACT_LIFECYCLE`].
    Lifecycle,
    /// [`ARTEFACT_VERSION`].
    Version,
    /// [`ARTEFACT_PUBLICATION`].
    Publication,
    /// [`ARTEFACT_APPROVAL`].
    Approval,
    /// [`ARTEFACT_GRANT`].
    Grant,
    /// [`ARTEFACT_WITHDRAWAL`].
    Withdrawal,
    /// [`ARTEFACT_RETIREMENT`].
    Retirement,
}

impl ArtefactChange {
    /// The last segment of the change's route.
    const fn segment(self) -> &'static str {
        match self {
            Self::Lifecycle => "lifecycle",
            Self::Version => "version",
            Self::Publication => "publication",
            Self::Approval => "approval",
            Self::Grant => "grant",
            Self::Withdrawal => "withdrawal",
            Self::Retirement => "retirement",
        }
    }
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

/// A page of the console: a route at which the router draws a whole page
/// on a `GET`.
///
/// [`Page::ALL`] is the one list of them: the router serves each, the
/// navigation marks each page's entry by it, and the console's journeys
/// and screenshots are held to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Page {
    /// [`INSTANCES`].
    Instances,
    /// [`INSTANCE`].
    Instance,
    /// [`HISTORY`].
    History,
    /// [`SETTINGS`].
    Settings,
    /// [`SETTING`].
    Setting,
    /// [`HALTS`].
    Halts,
    /// [`ARTEFACTS`].
    Artefacts,
    /// [`ARTEFACT`].
    Artefact,
    /// [`ARTEFACT_APPROVALS`].
    ArtefactApprovals,
    /// [`ARTEFACT_AUTOMATION`].
    ArtefactAutomation,
    /// [`ARTEFACT_HISTORY`].
    ArtefactHistory,
    /// [`ARTEFACT_EDIT`].
    ArtefactEdit,
    /// [`ARTEFACT_COMPARE`].
    ArtefactCompare,
    /// [`TASK_DEFINITIONS`].
    TaskDefinitions,
    /// [`TASK_DEFINITION`].
    TaskDefinition,
    /// [`AUTHORING`].
    Authoring,
    /// [`DEPLOYMENTS`].
    Deployments,
    /// [`QUEUES`].
    Queues,
    /// [`RATES`].
    Rates,
    /// [`AUDIT`].
    Audit,
    /// [`SIGN_IN`].
    SignIn,
    /// [`SIGN_IN_STATE`].
    SignInState,
    /// [`PREFERENCES`].
    Preferences,
    /// [`PREFERENCES_SECTION`].
    PreferencesSection,
}

impl Page {
    /// Every page of the console.
    pub const ALL: [Self; 24] = [
        Self::Instances,
        Self::Instance,
        Self::History,
        Self::Settings,
        Self::Setting,
        Self::Halts,
        Self::Artefacts,
        Self::Artefact,
        Self::ArtefactApprovals,
        Self::ArtefactAutomation,
        Self::ArtefactHistory,
        Self::ArtefactEdit,
        Self::ArtefactCompare,
        Self::TaskDefinitions,
        Self::TaskDefinition,
        Self::Authoring,
        Self::Deployments,
        Self::Queues,
        Self::Rates,
        Self::Audit,
        Self::SignIn,
        Self::SignInState,
        Self::Preferences,
        Self::PreferencesSection,
    ];

    /// The route the router serves the page at.
    #[must_use]
    pub const fn route(self) -> &'static str {
        match self {
            Self::Instances => INSTANCES,
            Self::Instance => INSTANCE,
            Self::History => HISTORY,
            Self::Settings => SETTINGS,
            Self::Setting => SETTING,
            Self::Halts => HALTS,
            Self::Artefacts => ARTEFACTS,
            Self::Artefact => ARTEFACT,
            Self::ArtefactApprovals => ARTEFACT_APPROVALS,
            Self::ArtefactAutomation => ARTEFACT_AUTOMATION,
            Self::ArtefactHistory => ARTEFACT_HISTORY,
            Self::ArtefactEdit => ARTEFACT_EDIT,
            Self::ArtefactCompare => ARTEFACT_COMPARE,
            Self::TaskDefinitions => TASK_DEFINITIONS,
            Self::TaskDefinition => TASK_DEFINITION,
            Self::Authoring => AUTHORING,
            Self::Deployments => DEPLOYMENTS,
            Self::Queues => QUEUES,
            Self::Rates => RATES,
            Self::Audit => AUDIT,
            Self::SignIn => SIGN_IN,
            Self::SignInState => SIGN_IN_STATE,
            Self::Preferences => PREFERENCES,
            Self::PreferencesSection => PREFERENCES_SECTION,
        }
    }

    /// The page whose navigation entry this page marks as current, `None`
    /// for a page outside the navigation: an execution and its history are
    /// the instances', an artefact's pages and the authoring forms (whose
    /// breadcrumb is Artefacts) the artefacts', a task definition the
    /// library's, and a settings group the settings'.
    #[must_use]
    pub const fn section(self) -> Option<Self> {
        match self {
            Self::Instances | Self::Instance | Self::History => Some(Self::Instances),
            Self::Artefacts
            | Self::Artefact
            | Self::ArtefactApprovals
            | Self::ArtefactAutomation
            | Self::ArtefactHistory
            | Self::ArtefactEdit
            | Self::ArtefactCompare
            | Self::Authoring => Some(Self::Artefacts),
            Self::TaskDefinitions | Self::TaskDefinition => Some(Self::TaskDefinitions),
            Self::Settings | Self::Setting => Some(Self::Settings),
            Self::Halts => Some(Self::Halts),
            Self::Deployments => Some(Self::Deployments),
            Self::Queues => Some(Self::Queues),
            Self::Rates => Some(Self::Rates),
            Self::Audit => Some(Self::Audit),
            Self::SignIn | Self::SignInState | Self::Preferences | Self::PreferencesSection => None,
        }
    }
}
