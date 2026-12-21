// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The pages around the sign-in: sign in, signed out and session expired.
//! None of them reads the server, and none has a prop beyond the shared
//! ones and whether a provider is configured.

use ferrohealth_session::record::Held;
use laravel::inertia::{self, props};
use laravel::prelude::*;

use crate::sign_in::SIGNED_OUT;

/// `GET /sign-in`: the sign-in page; an operator who is signed in goes home.
///
/// # Errors
/// Fails when the page cannot be rendered.
pub async fn sign_in(request: Request) -> laravel::Result<Response> {
    if matches!(request.extension::<Held>(), Some(Held::SignedIn(_))) {
        return Ok(Redirect::to("/").into_response());
    }
    Ok(page("Auth/SignIn"))
}

/// `GET /signed-out` and `GET /session-expired`: the page a sign-out, or a
/// request whose session ended, lands on. Each clears the encrypted
/// history, so the back button shows no page of the session.
///
/// # Errors
/// Fails when the page cannot be rendered.
pub async fn ended(request: Request) -> laravel::Result<Response> {
    let component = if request.uri().path() == SIGNED_OUT {
        "Auth/SignedOut"
    } else {
        "Auth/SessionExpired"
    };
    Ok(page(component))
}

fn page(component: &str) -> Response {
    // NOTE: laravel-rust 0.4 inertia.md, "History encryption": clearing the history
    // rotates its key, so no page of the ended session decrypts again.
    inertia::render(component, props! {})
        .clear_history()
        .into_response()
}
