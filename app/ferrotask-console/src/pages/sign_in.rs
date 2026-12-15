// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The sign-in page at `/sign-in` and `/sign-in/{state}`.
//!
//! FerroUI's sign-in card in the centred layout, whose provider action
//! starts the OpenID Connect sign-in at `GET /login`. `/sign-in/signed-out`
//! is where a sign-out leads and `/sign-in/expired` where a request with an
//! ended session is sent; both tell every other tab that the session has
//! ended. `/sign-in/unrenewed` is where a request is sent whose access
//! token the provider could not renew or the server no longer takes. A
//! `return` in the query, one of the console's own pages, rides the
//! provider's action, so the sign-in leads back to it. No specification
//! governs the console: our own design.

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_session::return_path::ReturnPath;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::view::session::{RETURN, session_ended, sign_in_address};
use ferrohealth_ui::view::shell::{brand_mark, lockup_plain};
use ferrohealth_ui::view::sign_in::{Notice, Provider, SignIn, State, sign_in};

use crate::app::{Drawn, centred_page};
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::paths::{MARK_DARK, MARK_LIGHT, SIGN_IN};
use crate::server::visit::Guest;

/// Draws the sign-in page in the state its address names.
pub async fn page(guest: Guest, named: Option<Path<String>>) -> Response {
    let locale = &guest.locale;
    let named = named.map(|Path(state)| state);
    // NOTE: FerroUI `docs/consoles.md`, "The session's end": the signed-out page tells every
    // other tab the session has ended, as the page an ended session is sent to does here.
    let ended = if matches!(named.as_deref(), Some("signed-out" | "expired")) {
        session_ended()
    } else {
        Html::empty()
    };
    let back = guest
        .query_value(RETURN)
        .and_then(|back| ReturnPath::parse(&back, SIGN_IN))
        .map(|back| back.as_str().to_owned());
    let login = back.as_deref().map_or_else(
        || String::from(ferrohealth_session::paths::LOGIN),
        |back| sign_in_address(ferrohealth_session::paths::LOGIN, back),
    );
    let state = if guest.state.settings().oidc.is_some() {
        match named.as_deref() {
            Some("signed-out") => State::SignedOut(Notice::new(tr(locale, Msg::SignedOut))),
            Some("expired") => State::Expired(Notice::new(tr(locale, Msg::SessionExpired))),
            Some("unrenewed") => {
                State::ProviderUnreachable(Notice::new(tr(locale, Msg::TokenNotRenewed)))
            }
            _ => State::Ready,
        }
    } else {
        State::Unavailable(Notice::new(tr(locale, Msg::SignInUnavailable)))
    };
    let card = sign_in(
        locale,
        SignIn {
            lockup: lockup_plain(
                brand_mark(MARK_LIGHT, MARK_DARK),
                tr(locale, Msg::Product),
                tr(locale, Msg::ConsoleWord),
            ),
            title: Some(tr(locale, Msg::SignInTitle)),
            state,
            provider: Some(Provider {
                href: login,
                label: tr(locale, Msg::SignInWith),
                busy: tr(locale, Msg::SignInTaking),
                glyph: Glyph::LOG_IN,
            }),
            basic: None,
            line: None,
            note: None,
            links: vec![(
                tr(locale, Msg::Documentation),
                String::from("https://ferrotask.eu/docs/"),
            )],
            caption: Some(tr(locale, Msg::SignInCaption)),
        },
    );
    centred_page(
        &guest,
        Drawn::new(tr(locale, Msg::SignIn), card.then(ended)),
    )
}
