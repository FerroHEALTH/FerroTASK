// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator's sign-in and the gate in front of every page.

use laravel::testing::MakesHttpRequests as _;

use crate::support::{Console, SESSION_COOKIE};

#[tokio::test]
async fn a_guest_is_sent_to_the_sign_in_page() {
    let console = Console::start().await.expect("the console starts");
    console.app.get("/").await.assert_redirect_to("/sign-in");
}

#[tokio::test]
async fn a_cookie_that_names_no_session_is_sent_to_the_expired_page() {
    let console = Console::start().await.expect("the console starts");
    console
        .app
        .get("/")
        .cookie(SESSION_COOKIE, "synthetic-ended-session")
        .await
        .assert_redirect_to("/session-expired");
}

#[tokio::test]
async fn the_sign_in_page_is_its_inertia_page() {
    let console = Console::start().await.expect("the console starts");
    let page = console.app.get("/sign-in").await;
    page.assert_ok();
    page.assert_inertia().component("Auth/SignIn");
}

#[tokio::test]
async fn a_signed_in_operator_is_sent_home_from_the_sign_in_page() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    console
        .app
        .get("/sign-in")
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_redirect_to("/");
}

#[tokio::test]
async fn the_signed_out_and_expired_pages_clear_the_history() {
    let console = Console::start().await.expect("the console starts");
    for (path, component) in [
        ("/signed-out", "Auth/SignedOut"),
        ("/session-expired", "Auth/SessionExpired"),
    ] {
        let page = console.app.get(path).await;
        page.assert_ok();
        let page = page.assert_inertia();
        page.component(component);
        assert!(page.page().clear_history, "{path} clears the history");
    }
}

#[tokio::test]
async fn a_sign_out_ends_the_session() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    console
        .app
        .post("/logout")
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_cookie_expired(SESSION_COOKIE);
    console
        .app
        .get("/")
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_redirect_to("/session-expired");
}

#[tokio::test]
async fn an_unknown_path_answers_the_not_found_page() {
    let console = Console::start().await.expect("the console starts");
    let page = console.app.get("/no-such-page").await;
    page.assert_not_found();
    page.assert_inertia().component("Error");
}

#[tokio::test]
async fn an_ehr_launch_from_another_issuer_is_refused_before_the_authorization_request() {
    let console = Console::start().await.expect("the console starts");
    let page = console
        .app
        .get("/launch?iss=https%3A%2F%2Fother.example.org%2F&launch=synthetic-launch")
        .await;
    assert!(page.status().is_client_error(), "the launch is refused");
    page.assert_inertia()
        .component("Auth/Stopped")
        .equals("code", "untrusted_issuer");
}
