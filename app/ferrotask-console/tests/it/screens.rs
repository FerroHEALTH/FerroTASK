// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every screen of the console, over the seed of the drafts' worked
//! examples: the one list the journeys walk and the screenshots take, held
//! to the console's own list of its pages, [`Page::ALL`], so a page the
//! router serves with no journey or no screenshot fails the suite.

use ferrotask_console::paths::Page;
use http::StatusCode;

use crate::seed::{self, EXECUTION, SEPSIS, SETTING, WORK_PLAN, encoded};
use crate::support::{Console, FIRST_TOKEN, marked_entries};

/// One screen: its image's name, without the theme suffix and the
/// extension, the page it shows (`None` for the fallback), the address the
/// browser opens, whether it opens it signed in, the status the page
/// answers and the navigation entry it marks current.
#[derive(Debug)]
pub(crate) struct Screen {
    /// The image's name.
    pub(crate) image: &'static str,
    /// The page of the console's router it shows.
    pub(crate) page: Option<Page>,
    /// The address the browser opens.
    pub(crate) address: String,
    /// Whether the browser carries the session cookie.
    pub(crate) signed_in: bool,
    /// The status the page answers.
    pub(crate) status: StatusCode,
    /// The address of the one navigation entry the page marks current,
    /// `None` for a page outside the navigation.
    pub(crate) marked: Option<&'static str>,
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
        signed_in: true,
        status: StatusCode::OK,
        marked,
    }
}

/// The screens of the definitions area: its listing, an artefact of each
/// kind, the new-version form and the three authoring forms.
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
            "definition-edit",
            Page::ArtefactEdit,
            format!("/definitions/{plan}/edit"),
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
            signed_in: true,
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
            signed_in: false,
            status: StatusCode::OK,
            marked: None,
        });
    }
    screens
}

/// A console seeded with the drafts' worked examples and an operator
/// signed in to it, with the operator's session cookie as `name=value`.
pub(crate) async fn seeded() -> (Console, String) {
    let console = Console::start().await;
    seed::mount(&console.ferrotask).await;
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
        let session = if screen.signed_in {
            cookie.as_str()
        } else {
            ""
        };
        let (response, body) = console.get(&screen.address, session).await;
        assert_eq!(screen.status, response.status(), "{}", screen.address);
        assert!(body.contains("<h1"), "{} draws no heading", screen.address);
        assert!(
            !body.contains("could not be read"),
            "{} draws a notice of a read the seed does not answer",
            screen.address
        );
    }
}

#[tokio::test]
async fn every_screen_marks_one_navigation_entry_or_none_outside_it() {
    let (console, cookie) = seeded().await;
    for screen in screens() {
        let session = if screen.signed_in {
            cookie.as_str()
        } else {
            ""
        };
        let (_, body) = console.get(&screen.address, session).await;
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
            body.contains("Take blood cultures"),
            "{address} draws the example's tasks"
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
