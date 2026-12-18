// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every screen of the console, over the seed of the drafts' worked
//! examples: the one list the journeys walk and the screenshots take, held
//! to the console's own list of its pages, [`Page::ALL`], so a page the
//! router serves with no journey or no screenshot fails the suite.

use ferrohealth_session::paths::{CALLBACK, LAUNCH, LOGIN};
use ferrotask_console::paths::Page;
use http::StatusCode;

use crate::seed::{self, EXECUTION, SEPSIS, SETTING, STROKE, TASK_DEFINITION, WORK_PLAN, encoded};
use crate::support::{Console, FIRST_TOKEN, marked_entries, smart_configuration};

/// One screen: its image's name, without the theme suffix and the
/// extension, the page it shows (`None` for the fallback), the address the
/// browser opens, how the browser enters it, the status the page
/// answers and the navigation entry it marks current.
#[derive(Debug)]
pub(crate) struct Screen {
    /// The image's name.
    pub(crate) image: &'static str,
    /// The page of the console's router it shows.
    pub(crate) page: Option<Page>,
    /// The address the browser opens.
    pub(crate) address: String,
    /// How the browser enters it.
    pub(crate) entry: Entry,
    /// The status the page answers.
    pub(crate) status: StatusCode,
    /// The address of the one navigation entry the page marks current,
    /// `None` for a page outside the navigation.
    pub(crate) marked: Option<&'static str>,
}

/// The opaque launch value the EHR launch screen sends.
const LAUNCH_VALUE: &str = "synthetic-launch-screen";

/// How the browser enters a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    /// With the seeded operator's session.
    Operator,
    /// With no session.
    Guest,
    /// With a standalone sign-in pending and no session.
    SignInPending,
    /// Through a SMART App Launch 2.2.0 sign-in at the `wiremock` OpenID
    /// Provider, the screen being the page it lands on.
    Launch(Launch),
}

/// A SMART App Launch 2.2.0 launch the console signs in through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Launch {
    /// The standalone launch.
    Standalone,
    /// The EHR launch from FerroTASK's own address.
    Ehr,
}

impl Launch {
    /// Every launch the console signs in through.
    pub(crate) const ALL: [Self; 2] = [Self::Standalone, Self::Ehr];

    /// The console's route the launch starts at.
    pub(crate) const fn route(self) -> &'static str {
        match self {
            Self::Standalone => LOGIN,
            Self::Ehr => LAUNCH,
        }
    }

    /// The address the launch starts at for `console`: the EHR launch
    /// names FerroTASK as `iss` (SMART App Launch 2.2.0, App Launch, Launch
    /// App: EHR Launch).
    fn start(self, console: &Console) -> String {
        match self {
            Self::Standalone => String::from(LOGIN),
            Self::Ehr => format!(
                "{LAUNCH}?iss={}&launch={LAUNCH_VALUE}",
                console.ferrotask.uri()
            ),
        }
    }
}

impl Entry {
    /// The session cookie the browser carries into the screen at
    /// `address`, empty for a guest: `operator` for the operator, and the
    /// cookie a launch through `console` ends with, which lands on
    /// `address`.
    pub(crate) async fn cookie(self, console: &Console, operator: &str, address: &str) -> String {
        match self {
            Self::Operator => operator.to_owned(),
            Self::Guest => String::new(),
            Self::SignInPending => console.begin_sign_in().await,
            Self::Launch(launch) => {
                let (cookie, _, landing) = console
                    .sign_in_through(&launch.start(console), "Example Operator", FIRST_TOKEN, "")
                    .await;
                assert_eq!(
                    address, landing,
                    "the {launch:?} launch lands on its screen"
                );
                cookie
            }
        }
    }
}

/// The screens of a sign-in or a launch the console stops, each the page
/// that says why with its status: an EHR launch with no `iss` or `launch`,
/// one from an `iss` FerroTASK does not trust (SMART App Launch 2.2.0, App
/// Launch, Launch App: EHR Launch), and a callback whose `state` is not
/// the pending sign-in's.
fn refusal_screens() -> Vec<Screen> {
    [
        (
            "launch-incomplete",
            String::from(LAUNCH),
            Entry::Guest,
            StatusCode::BAD_REQUEST,
        ),
        (
            "launch-untrusted",
            format!("{LAUNCH}?iss=https://ehr.example.org/fhir&launch={LAUNCH_VALUE}"),
            Entry::Guest,
            StatusCode::FORBIDDEN,
        ),
        (
            "sign-in-state-mismatch",
            format!("{CALLBACK}?code=synthetic-code&state=synthetic-other-state"),
            Entry::SignInPending,
            StatusCode::BAD_REQUEST,
        ),
    ]
    .into_iter()
    .map(|(image, address, entry, status)| Screen {
        image,
        page: None,
        address,
        entry,
        status,
        marked: None,
    })
    .collect()
}

/// The screens of the two launches, each the page it lands on.
fn launch_screens() -> Vec<Screen> {
    Launch::ALL
        .into_iter()
        .map(|launch| Screen {
            image: match launch {
                Launch::Standalone => "launch-standalone",
                Launch::Ehr => "launch-ehr",
            },
            page: Some(Page::Instances),
            address: String::from("/"),
            entry: Entry::Launch(launch),
            status: StatusCode::OK,
            marked: Some("/"),
        })
        .collect()
}

/// A page an operator opens signed in, which marks the navigation entry
/// `marked`.
fn signed_in(
    image: &'static str,
    page: Page,
    address: String,
    marked: Option<&'static str>,
) -> Screen {
    Screen {
        image,
        page: Some(page),
        address,
        entry: Entry::Operator,
        status: StatusCode::OK,
        marked,
    }
}

/// The screens of the definitions area: its listing, an artefact of each
/// kind, the new-version form, the comparison of the work plan with its
/// published version, the three authoring forms and the task definition
/// library with one of its definitions.
fn definition_screens() -> Vec<Screen> {
    let plan = encoded(WORK_PLAN);
    let module = encoded(SEPSIS);
    let artefacts = Some("/definitions");
    vec![
        signed_in(
            "definitions",
            Page::Artefacts,
            String::from("/definitions"),
            artefacts,
        ),
        signed_in(
            "definition-work-plan",
            Page::Artefact,
            format!("/definitions/{plan}"),
            artefacts,
        ),
        signed_in(
            "definition-module",
            Page::Artefact,
            format!("/definitions/{module}"),
            artefacts,
        ),
        signed_in(
            "definition-release-candidate",
            Page::Artefact,
            format!("/definitions/{}", encoded(STROKE)),
            artefacts,
        ),
        signed_in(
            "definition-approvals",
            Page::ArtefactApprovals,
            format!("/definitions/{module}/approvals"),
            artefacts,
        ),
        signed_in(
            "definition-approvals-draft",
            Page::ArtefactApprovals,
            format!("/definitions/{}/approvals", encoded(STROKE)),
            artefacts,
        ),
        signed_in(
            "definition-automation",
            Page::ArtefactAutomation,
            format!("/definitions/{module}/automation"),
            artefacts,
        ),
        signed_in(
            "definition-history",
            Page::ArtefactHistory,
            format!("/definitions/{plan}/history"),
            artefacts,
        ),
        signed_in(
            "definition-edit",
            Page::ArtefactEdit,
            format!("/definitions/{plan}/edit"),
            artefacts,
        ),
        signed_in(
            "definition-compare",
            Page::ArtefactCompare,
            format!("/definitions/{plan}/compare"),
            artefacts,
        ),
        signed_in(
            "authoring-work-plan",
            Page::Authoring,
            String::from("/authoring/work-plan"),
            artefacts,
        ),
        signed_in(
            "authoring-task-definition",
            Page::Authoring,
            String::from("/authoring/task-definition"),
            artefacts,
        ),
        signed_in(
            "authoring-decision-module",
            Page::Authoring,
            String::from("/authoring/decision-module"),
            artefacts,
        ),
        signed_in(
            "task-definitions",
            Page::TaskDefinitions,
            String::from("/task-definitions"),
            Some("/task-definitions"),
        ),
        signed_in(
            "task-definition",
            Page::TaskDefinition,
            format!("/task-definitions/{}", encoded(TASK_DEFINITION)),
            Some("/task-definitions"),
        ),
    ]
}

/// The screens of the operations area.
fn operation_screens() -> Vec<Screen> {
    vec![
        signed_in("instances", Page::Instances, String::from("/"), Some("/")),
        signed_in(
            "instance",
            Page::Instance,
            format!("/instances/{EXECUTION}"),
            Some("/"),
        ),
        signed_in(
            "history",
            Page::History,
            format!("/instances/{EXECUTION}/history"),
            Some("/"),
        ),
        signed_in(
            "settings",
            Page::Settings,
            String::from("/settings"),
            Some("/settings"),
        ),
        signed_in(
            "setting",
            Page::Setting,
            format!("/settings/{SETTING}"),
            Some("/settings"),
        ),
        signed_in("halts", Page::Halts, String::from("/halts"), Some("/halts")),
        signed_in(
            "deployments",
            Page::Deployments,
            String::from("/deployments"),
            Some("/deployments"),
        ),
        signed_in(
            "queues",
            Page::Queues,
            String::from("/queues"),
            Some("/queues"),
        ),
        signed_in("rates", Page::Rates, String::from("/rates"), Some("/rates")),
        signed_in("audit", Page::Audit, String::from("/audit"), Some("/audit")),
    ]
}

/// Every screen, one or more for each page of the console, and the
/// fallback.
pub(crate) fn screens() -> Vec<Screen> {
    let mut screens = operation_screens();
    screens.extend(definition_screens());
    screens.extend([
        signed_in(
            "preferences",
            Page::Preferences,
            String::from("/preferences"),
            None,
        ),
        signed_in(
            "preferences-language",
            Page::PreferencesSection,
            String::from("/preferences/language"),
            None,
        ),
        Screen {
            image: "not-found",
            page: None,
            address: String::from("/no-such-page"),
            entry: Entry::Operator,
            status: StatusCode::NOT_FOUND,
            marked: None,
        },
    ]);
    for (image, page, address) in [
        ("sign-in", Page::SignIn, "/sign-in"),
        ("sign-in-expired", Page::SignInState, "/sign-in/expired"),
    ] {
        screens.push(Screen {
            image,
            page: Some(page),
            address: String::from(address),
            entry: Entry::Guest,
            status: StatusCode::OK,
            marked: None,
        });
    }
    screens.extend(launch_screens());
    screens.extend(refusal_screens());
    screens
}

/// A console seeded with the drafts' worked examples and an operator
/// signed in to it, with the operator's session cookie as `name=value`.
pub(crate) async fn seeded() -> (Console, String) {
    let console = Console::start().await;
    seed::mount(&console.ferrotask).await;
    smart_configuration(&console.ferrotask, &console.issuer()).await;
    let cookie = console.sign_in("Example Operator", FIRST_TOKEN).await;
    (console, cookie)
}

/// The pages of the console no screen of `screens` shows.
fn unscreened(screens: &[Screen]) -> Vec<Page> {
    Page::ALL
        .into_iter()
        .filter(|page| !screens.iter().any(|screen| screen.page == Some(*page)))
        .collect()
}

#[test]
fn every_page_of_the_console_has_a_screen_the_journeys_walk_and_the_screenshots_take() {
    let screens = screens();
    assert_eq!(
        Vec::<Page>::new(),
        unscreened(&screens),
        "each page named has no screen in screens::screens, so no journey walks it and no screenshot shows it"
    );
    let mut images: Vec<&str> = screens.iter().map(|screen| screen.image).collect();
    images.sort_unstable();
    let count = images.len();
    images.dedup();
    assert_eq!(count, images.len(), "every screen names its own image");
}

#[test]
fn a_page_with_no_screen_is_named() {
    let screens: Vec<Screen> = screens()
        .into_iter()
        .filter(|screen| screen.page != Some(Page::Audit))
        .collect();
    assert_eq!(vec![Page::Audit], unscreened(&screens));
}

/// The launch routes of the console no screen of `screens` enters through.
fn unlaunched(screens: &[Screen]) -> Vec<&'static str> {
    Launch::ALL
        .into_iter()
        .filter(|launch| {
            !screens
                .iter()
                .any(|screen| screen.entry == Entry::Launch(*launch))
        })
        .map(Launch::route)
        .collect()
}

#[test]
fn every_launch_route_of_the_console_has_a_screen() {
    assert_eq!(
        Vec::<&str>::new(),
        unlaunched(&screens()),
        "each launch route named has no screen in screens::screens"
    );
}

#[test]
fn a_launch_route_with_no_screen_is_named() {
    let screens: Vec<Screen> = screens()
        .into_iter()
        .filter(|screen| screen.entry != Entry::Launch(Launch::Ehr))
        .collect();
    assert_eq!(vec![LAUNCH], unlaunched(&screens));
}

#[test]
fn every_page_is_served_at_its_own_route() {
    let mut routes: Vec<&str> = Page::ALL.iter().map(|page| page.route()).collect();
    routes.sort_unstable();
    let count = routes.len();
    routes.dedup();
    assert_eq!(count, routes.len(), "no two pages share a route");
}

#[tokio::test]
async fn every_screen_draws_its_page_from_the_seed() {
    let (console, cookie) = seeded().await;
    for screen in screens() {
        let session = screen
            .entry
            .cookie(&console, &cookie, &screen.address)
            .await;
        let (response, body) = console.get(&screen.address, &session).await;
        assert_eq!(screen.status, response.status(), "{}", screen.address);
        assert!(body.contains("<h1"), "{} draws no heading", screen.address);
        assert!(
            !drawn_words(&body).contains("could not be read"),
            "{} draws a notice of a read the seed does not answer",
            screen.address
        );
    }
}

#[tokio::test]
async fn every_screen_marks_one_navigation_entry_or_none_outside_it() {
    let (console, cookie) = seeded().await;
    for screen in screens() {
        let session = screen
            .entry
            .cookie(&console, &cookie, &screen.address)
            .await;
        let (_, body) = console.get(&screen.address, &session).await;
        let marked: Vec<&str> = screen.marked.into_iter().collect();
        assert_eq!(
            marked,
            marked_entries(&body),
            "{} marks the navigation entries",
            screen.address
        );
    }
}

#[tokio::test]
async fn the_seeded_work_plan_draws_its_graph() {
    let (console, cookie) = seeded().await;
    for address in [
        format!("/definitions/{}", encoded(WORK_PLAN)),
        format!("/instances/{EXECUTION}"),
    ] {
        let (_, body) = console.get(&address, &cookie).await;
        assert!(
            body.contains("fui-plangraph"),
            "{address} draws the example's plan graph"
        );
        assert!(
            body.contains("Task: blood_cultures"),
            "{address} draws the example's tasks"
        );
        assert!(
            body.contains("A person confirms: choice"),
            "{address} draws the choice a person confirms"
        );
    }
}

#[tokio::test]
async fn the_seeded_module_shows_its_grant_in_force() {
    let (console, cookie) = seeded().await;
    let (_, body) = console
        .get(&format!("/definitions/{}", encoded(SEPSIS)), &cookie)
        .await;
    assert!(
        !body.contains("No grant is in force"),
        "the module page draws its grant in force"
    );
}

/// `body` without the words a FerroUI module carries for its script in a
/// `data-fui-words` attribute, which the page does not draw until the
/// module needs them (an upload's warning of a file read lossily).
fn drawn_words(body: &str) -> String {
    const WORDS: &str = "data-fui-words=\"";
    let mut drawn = String::new();
    let mut rest = body;
    while let Some((before, after)) = rest.split_once(WORDS) {
        drawn.push_str(before);
        rest = after.split_once('"').map_or("", |(_, tail)| tail);
    }
    drawn.push_str(rest);
    drawn
}

#[test]
fn a_module_s_words_are_not_drawn_words() {
    let body = "<div data-fui-words=\"{&quot;w&quot;:&quot;could not be read&quot;}\" class=\"x\">ok</div>";
    assert!(!drawn_words(body).contains("could not be read"));
    assert!(drawn_words("<p>could not be read</p>").contains("could not be read"));
}
