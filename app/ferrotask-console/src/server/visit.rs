// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a request is drawn from, read once: the operator's session and
//! token, the locale and the preferences.
//!
//! A page or a post that acts takes a [`Visit`], which a request with no
//! live session cannot make: it is sent to the sign-in instead, with the
//! page as its return. A page drawn with no session takes a [`Guest`]. No
//! specification governs the console's HTTP surface: our own design.

use axum::extract::{FromRequestParts, MatchedPath};
use axum::response::{IntoResponse as _, Redirect, Response};
use ferrohealth_session::record::{Credential, Held, Session};
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::theme::Preferences;
use ferrohealth_ui::view::session::{Left, sign_in_address};
use http::request::Parts;

use super::ConsoleState;
use crate::client::AccessToken;
use crate::locale::{chosen, negotiated};
use crate::paths::{EXPIRED, SIGN_IN, UNRENEWED};

/// A request with no session: its locale, its preferences and where it is.
#[derive(Debug, Clone)]
pub struct Guest {
    /// The console's state.
    pub state: ConsoleState,
    /// The locale the page is drawn in.
    pub locale: Locale,
    /// The locale `Accept-Language` negotiates, which Your preferences
    /// offers as the browser's language.
    pub browser: Locale,
    /// The preferences the request's cookies keep.
    pub preferences: Preferences,
    /// The preference cookies alone, as one `Cookie` header value.
    pub cookies: String,
    /// The request's path.
    pub path: String,
    /// The route of the router that matched the request, `None` for the
    /// fallback.
    pub route: Option<String>,
    /// The request's query, without its `?`.
    pub query: Option<String>,
}

impl Guest {
    /// The guest of the request whose parts are `parts`.
    #[must_use]
    pub fn of(state: ConsoleState, parts: &Parts) -> Self {
        let prefix = state.preference_prefix();
        let cookies = crate::preferences::kept_cookies(&parts.headers, &prefix);
        let preferences = Preferences::read(&cookies, &prefix);
        let configured = state.settings().locale.clone();
        let locale = chosen(&preferences, &parts.headers, configured.clone());
        let browser = negotiated(&parts.headers, configured);
        Self {
            locale,
            browser,
            preferences,
            cookies,
            path: parts.uri.path().to_owned(),
            route: parts
                .extensions
                .get::<MatchedPath>()
                .map(|matched| matched.as_str().to_owned()),
            query: parts.uri.query().map(str::to_owned),
            state,
        }
    }

    /// The value of the query parameter `name`, the last when it repeats.
    #[must_use]
    pub fn query_value(&self, name: &str) -> Option<String> {
        let query = self.query.as_deref()?;
        url::form_urlencoded::parse(query.as_bytes())
            .filter(|(key, _)| key == name)
            .last()
            .map(|(_, value)| value.into_owned())
    }
}

/// A request with a live session: what a [`Guest`] holds, the operator's
/// name and token, and what the session has left.
#[derive(Debug, Clone)]
pub struct Visit {
    /// What the request holds beside its session.
    pub guest: Guest,
    /// The operator's name as the provider gave it.
    pub operator: Option<String>,
    /// The operator's access token.
    pub token: AccessToken,
    /// What the session had left as the request found it.
    pub left: Left,
}

impl Visit {
    /// The locale the page is drawn in.
    #[must_use]
    pub const fn locale(&self) -> &Locale {
        &self.guest.locale
    }

    /// The console's state.
    #[must_use]
    pub const fn state(&self) -> &ConsoleState {
        &self.guest.state
    }

    /// The request's path.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.guest.path
    }
}

/// The access token `session` sends to the server.
fn bearer(session: &Session) -> Option<AccessToken> {
    match session.credential() {
        Credential::Bearer(token) => Some(AccessToken::new(token.to_secret_string())),
        // NOTE: no specification governs this: our own design; the console signs in through
        // its OpenID Provider alone, so a session carries a bearer token or no credential.
        Credential::Basic { .. } => None,
    }
}

/// Where a request holding `held` is sent when it has no live session, back
/// to `here` once the operator signs in again where the session lives on.
#[must_use]
pub fn away(held: &Held, here: &str) -> String {
    match held {
        Held::SignedIn(_) | Held::Absent => sign_in_address(SIGN_IN, here),
        Held::Ended => sign_in_address(EXPIRED, here),
        Held::TokenExpired => sign_in_address(UNRENEWED, here),
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Guest {
    type Rejection = Response;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        let guest = parts
            .extensions
            .get::<ConsoleState>()
            .cloned()
            .map(|state| Self::of(state, parts))
            .ok_or_else(|| http::StatusCode::INTERNAL_SERVER_ERROR.into_response());
        std::future::ready(guest)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Visit {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let guest = Guest::from_request_parts(parts, state).await?;
        let held = parts
            .extensions
            .get::<Held>()
            .cloned()
            .unwrap_or(Held::Absent);
        // NOTE: no specification governs this: our own design; a post returns to the page
        // it was posted from, which a sign-in cannot replay, so it leads back home.
        let here = if parts.method == http::Method::GET {
            parts
                .uri
                .path_and_query()
                .map_or_else(|| guest.path.clone(), |read| read.as_str().to_owned())
        } else {
            String::from(crate::paths::INSTANCES)
        };
        match &held {
            Held::SignedIn(session) => match bearer(session) {
                Some(token) => Ok(Self {
                    operator: session.operator().map(str::to_owned),
                    token,
                    left: session.left(),
                    guest,
                }),
                None => Err(Redirect::to(&away(&held, &here)).into_response()),
            },
            Held::TokenExpired | Held::Ended | Held::Absent => {
                Err(Redirect::to(&away(&held, &here)).into_response())
            }
        }
    }
}
