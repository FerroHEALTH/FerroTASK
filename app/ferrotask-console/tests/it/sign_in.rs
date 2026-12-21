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

// NOTE: SMART App Launch 2.2.0, App Launch, Launch App: Standalone Launch: the authorization
// request names the resource server the token is for as `aud`, here FerroTASK's own address.
#[tokio::test]
async fn a_standalone_sign_in_asks_for_a_token_for_ferrotask() {
    let console = Console::start().await.expect("the console starts");
    let page = console.app.get("/login").await;
    let location = url::Url::parse(page.header("location").expect("a redirect"))
        .expect("the redirect is a URL");
    assert_eq!(
        format!("{}/authorize", console.provider.uri()),
        format!(
            "{}{}",
            location.origin().ascii_serialization(),
            location.path()
        )
    );
    let aud = location
        .query_pairs()
        .find(|(name, _)| name == "aud")
        .map(|(_, value)| value.into_owned());
    assert_eq!(
        Some(format!("{}/", console.ferrotask.uri())),
        aud,
        "the request's aud is FerroTASK's base"
    );
}

// NOTE: SMART App Launch 2.2.0, App Launch, Obtain authorization code: an EHR launch's request
// carries its `launch` and the `aud` equal to its `iss`, FerroTASK's own address.
#[tokio::test]
async fn an_ehr_launch_from_ferrotask_asks_for_a_token_for_ferrotask() {
    let console = Console::start().await.expect("the console starts");
    let iss = format!("{}/", console.ferrotask.uri());
    let provider = console.provider.uri();
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path("/.well-known/smart-configuration"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"authorization_endpoint":"{provider}/authorize","token_endpoint":"{provider}/token","capabilities":["launch-ehr"]}}"#
        )),
        )
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get(format!(
            "/launch?iss={}&launch=synthetic-launch",
            url::form_urlencoded::byte_serialize(iss.as_bytes()).collect::<String>()
        ))
        .await;
    let location = url::Url::parse(page.header("location").expect("a redirect"))
        .expect("the redirect is a URL");
    let parameter = |wanted: &str| {
        location
            .query_pairs()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.into_owned())
    };
    assert_eq!(Some(iss.clone()), parameter("aud"), "the aud is the iss");
    assert_eq!(
        Some(String::from("synthetic-launch")),
        parameter("launch"),
        "the launch is passed on"
    );
}
