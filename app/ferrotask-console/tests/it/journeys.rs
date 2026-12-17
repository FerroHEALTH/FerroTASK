// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's browser journeys, behind the `FERROTASK_JOURNEYS` gate.
//!
//! Each journey drives headless Chrome (`crate::browser`) against the
//! console served in process over a `wiremock` FerroTASK seeded with the
//! drafts' worked examples (`crate::screens`). The walk opens every screen
//! of [`screens`], so every page of the console's router is walked, and
//! holds each to its status, its heading, FerroUI's loader and the one
//! navigation entry it marks; the others follow an operator through the
//! console's own moves. Without `FERROTASK_JOURNEYS=1` each journey returns
//! at once, so the ordinary suite needs no browser; the `journeys` job of
//! `.github/workflows/ci.yml` sets it. No specification governs the
//! journeys: our own design, after FerroPIX's.

use crate::browser::Browser;
use crate::screens::{screens, seeded};

/// The environment variable that opts in to the browser journeys.
const JOURNEYS_GATE: &str = "FERROTASK_JOURNEYS";

/// The addresses of the navigation entries the page marks current, one per
/// line.
const MARKED: &str = r#"
return Array.from(document.querySelectorAll("a.fui-nav-entry[aria-current='page']"))
    .map((entry) => entry.getAttribute("href"))
    .join("\n");
"#;

/// The theme the document is drawn in.
const THEME: &str = "return document.documentElement.getAttribute('data-theme');";

/// The text of the page's heading.
const HEADING: &str = "return document.querySelector('h1').textContent.trim();";

/// Whether the browser journeys run: only when [`JOURNEYS_GATE`] is `1`.
#[expect(
    clippy::disallowed_methods,
    reason = "a test-run switch is an environment variable of the test runner, which is no configuration"
)]
fn journeys_enabled() -> bool {
    std::env::var(JOURNEYS_GATE).is_ok_and(|value| value == "1")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_operator_walks_every_page_of_the_console() {
    if !journeys_enabled() {
        return;
    }
    let (console, cookie) = seeded().await;
    let (origin, served) = console.serve().await;
    let browser = Browser::start().await;
    for screen in screens() {
        let session = screen
            .entry
            .cookie(&console, &cookie, &screen.address)
            .await;
        browser.session(&origin, &session).await;
        let address = format!("{origin}{}", screen.address);
        browser.open(&address).await;
        assert_eq!(
            address,
            browser.address().await,
            "{} is drawn at its own address",
            screen.address
        );
        assert!(
            !browser.text(HEADING, &[]).await.is_empty(),
            "{} draws its heading",
            screen.address
        );
        assert_eq!(
            screen.marked.unwrap_or_default(),
            browser.text(MARKED, &[]).await,
            "{} marks its navigation entry",
            screen.address
        );
    }
    browser.quit().await;
    served.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_navigation_leads_from_page_to_page() {
    if !journeys_enabled() {
        return;
    }
    let (console, cookie) = seeded().await;
    let (origin, served) = console.serve().await;
    let browser = Browser::start().await;
    browser.session(&origin, &cookie).await;
    browser.open(&format!("{origin}/")).await;
    for entry in [
        "/definitions",
        "/queues",
        "/halts",
        "/settings",
        "/audit",
        "/",
    ] {
        browser
            .press(
                &format!("a.fui-nav-entry[href='{entry}']"),
                &format!("the navigation entry {entry}"),
            )
            .await;
        assert_eq!(format!("{origin}{entry}"), browser.address().await);
        assert_eq!(
            entry,
            browser.text(MARKED, &[]).await,
            "the page {entry} marks its own entry"
        );
    }
    browser.quit().await;
    served.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signed_out_browser_is_sent_to_the_sign_in_page() {
    if !journeys_enabled() {
        return;
    }
    let (console, _) = seeded().await;
    let (origin, served) = console.serve().await;
    let browser = Browser::start().await;
    browser.session(&origin, "").await;
    browser.open(&format!("{origin}/halts")).await;
    let address = browser.address().await;
    assert!(
        address.starts_with(&format!("{origin}/sign-in")),
        "a page opened with no session lands on the sign-in page, not {address}"
    );
    assert_eq!(
        "",
        browser.text(MARKED, &[]).await,
        "the sign-in page draws no navigation"
    );
    browser.quit().await;
    served.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_user_menu_draws_the_console_in_the_theme_it_chooses() {
    if !journeys_enabled() {
        return;
    }
    let (console, cookie) = seeded().await;
    let (origin, served) = console.serve().await;
    let browser = Browser::start().await;
    browser.session(&origin, &cookie).await;
    browser.open(&format!("{origin}/queues")).await;
    for theme in ["dark", "light"] {
        browser
            .press(
                &format!(".fui-menu-theme button[value='{theme}']"),
                &format!("the user menu's {theme} theme"),
            )
            .await;
        assert_eq!(
            format!("{origin}/queues"),
            browser.address().await,
            "the theme's post returns to the page it was chosen on"
        );
        assert_eq!(theme, browser.text(THEME, &[]).await);
    }
    browser.open(&format!("{origin}/halts")).await;
    assert_eq!(
        "light",
        browser.text(THEME, &[]).await,
        "the chosen theme is kept for the next page"
    );
    browser.quit().await;
    served.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_artefact_opens_from_the_definitions_listing() {
    if !journeys_enabled() {
        return;
    }
    let (console, cookie) = seeded().await;
    let (origin, served) = console.serve().await;
    let browser = Browser::start().await;
    browser.session(&origin, &cookie).await;
    browser.open(&format!("{origin}/definitions")).await;
    browser
        .press(
            "main a[href^='/definitions/']",
            "the listing's first artefact",
        )
        .await;
    let address = browser.address().await;
    assert!(
        address.starts_with(&format!("{origin}/definitions/")),
        "the artefact opens at its own address, not {address}"
    );
    assert_eq!(
        "/definitions",
        browser.text(MARKED, &[]).await,
        "an artefact's page marks Artefacts"
    );
    browser.quit().await;
    served.abort();
}
