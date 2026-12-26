// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator's choices: the Preferences page, its save into the
//! preferences cookie, and the language the user menu switches.

use std::collections::BTreeMap;

use laravel::testing::MakesHttpRequests as _;

use crate::support::{Console, SESSION_COOKIE};

/// The cookie the console keeps the operator's choices in.
const PREFERENCES_COOKIE: &str = "ferrotask_console_preferences";

#[tokio::test]
async fn the_preferences_page_is_behind_the_sign_in() {
    let console = Console::start().await.expect("the console starts");
    console
        .app
        .get("/preferences")
        .await
        .assert_redirect_to("/sign-in");
}

#[tokio::test]
async fn a_saved_choice_is_kept_and_the_operator_goes_back() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    let saved = console
        .app
        .put("/preferences")
        .form(BTreeMap::from([
            ("language", "nl"),
            ("density", "compact"),
            ("dateFormat", "iso"),
            ("timeZone", "Europe/Amsterdam"),
            ("singleKeyShortcuts", "false"),
        ]))
        .cookie(SESSION_COOKIE, &session)
        .await;
    saved.assert_redirect();
    let kept = saved
        .cookie(PREFERENCES_COOKIE)
        .expect("a preferences cookie");
    assert!(kept.contains("\"density\":\"compact\""), "{kept}");
    let page = console
        .app
        .get("/preferences")
        .cookie(SESSION_COOKIE, &session)
        .cookie(PREFERENCES_COOKIE, &kept)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Preferences")
        .equals("locale", "nl")
        .equals("preferences.dateFormat", "iso")
        .equals("preferences.timeZone", "Europe/Amsterdam");
}

#[tokio::test]
async fn a_time_zone_the_database_does_not_hold_is_refused() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    let saved = console
        .app
        .put("/preferences")
        .form(BTreeMap::from([
            ("language", "en"),
            ("density", "comfortable"),
            ("dateFormat", "medium"),
            ("timeZone", "Europe/Atlantis"),
            ("singleKeyShortcuts", "true"),
        ]))
        .cookie(SESSION_COOKIE, &session)
        .await;
    saved.assert_cookie_missing(PREFERENCES_COOKIE);
}

#[tokio::test]
async fn the_language_switch_keeps_the_language_alone() {
    let console = Console::start().await.expect("the console starts");
    let switched = console
        .app
        .put("/language")
        .form(BTreeMap::from([("locale", "nl")]))
        .await;
    switched.assert_redirect();
    let kept = switched
        .cookie(PREFERENCES_COOKIE)
        .expect("a preferences cookie");
    assert!(kept.contains("\"language\":\"nl\""), "{kept}");
}

#[tokio::test]
async fn a_language_the_console_does_not_ship_is_refused() {
    let console = Console::start().await.expect("the console starts");
    console
        .app
        .put("/language")
        .form(BTreeMap::from([("locale", "fr")]))
        .await
        .assert_cookie_missing(PREFERENCES_COOKIE);
}

/// The page a browser names as the one a form came from.
const PAGE: (&str, &str) = ("referer", "https://console.example.org/preferences");

/// Where a refused form lands: sent from `peer` over plain `http` with the
/// headers of a proxy that ends TLS and `name`, to a console that trusts
/// `10.0.0.0/8`.
async fn refused_form_from(peer: [u8; 4], (name, value): (&str, &str)) -> String {
    let console = Console::proxied().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    let refused = console
        .app
        .put("http://console.example.org/preferences")
        .with_ip(peer)
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-for", "203.0.113.7")
        .header("x-inertia", "true")
        .header(name, value)
        .form(BTreeMap::from([
            ("language", "en"),
            ("density", "invented"),
            ("dateFormat", "medium"),
            ("singleKeyShortcuts", "true"),
        ]))
        .cookie(SESSION_COOKIE, &session)
        .await;
    refused.header("location").expect("a redirect").to_owned()
}

#[tokio::test]
async fn a_refused_form_behind_a_trusted_proxy_goes_back_to_its_page_over_https() {
    assert_eq!(
        "https://console.example.org/preferences",
        refused_form_from([10, 0, 0, 5], PAGE).await
    );
}

// NOTE: laravel-rust 0.6 middleware.md, "Trusting proxies": a proxy may pass a client's
// `X-Forwarded-Host` along, and a redirect with no page to go back to is built from the host.
#[tokio::test]
async fn a_forged_forwarded_host_reaches_no_redirect() {
    assert_eq!(
        "https://console.example.org/",
        refused_form_from([10, 0, 0, 5], ("x-forwarded-host", "evil.example.org")).await
    );
}

// NOTE: RFC 7239 §8.1: a forwarded header anybody can send says nothing about the browser.
#[tokio::test]
async fn the_forwarded_headers_of_any_other_sender_are_ignored() {
    assert_eq!(
        "http://console.example.org/",
        refused_form_from([192, 0, 2, 9], PAGE).await,
        "the console takes the request as it came, over http"
    );
}

// The browser sends no `Referer`, so without the header the console goes by the pages the session saw.
#[tokio::test]
async fn a_refused_form_goes_back_to_the_page_it_names_with_another_tab_open() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    for page in ["/preferences", "/help"] {
        console
            .app
            .get(page)
            .cookie(SESSION_COOKIE, &session)
            .await
            .assert_ok();
    }
    let refused = console
        .app
        .put("/preferences")
        .header("x-inertia", "true")
        .header("console-page", "/preferences")
        .form(BTreeMap::from([
            ("language", "en"),
            ("density", "invented"),
            ("dateFormat", "medium"),
            ("singleKeyShortcuts", "true"),
        ]))
        .cookie(SESSION_COOKIE, &session)
        .await;
    let location = refused.header("location").expect("a redirect");
    assert!(location.ends_with("/preferences"), "it went to {location}");
}
