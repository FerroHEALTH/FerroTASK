// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The pages the console draws around `ferrohealth-session`'s sign-in.
//!
//! A stopped sign-in or launch is answered in the request's locale with
//! the catalog's words alone, never the provider's, as a FerroUI error
//! page with its status and the way back to the sign-in, and the sign-in
//! and the sign-out land on the console's own pages. No specification
//! governs the console: our own design.

use axum::response::{IntoResponse as _, Response};
use ferrohealth_session::routes::{Pages, Stopped};
use ferrohealth_smart::oidc::OidcError;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::view::error_page::{ErrorPage, Status, Way, error_page};
use http::header::CACHE_CONTROL;
use http::request::Parts;
use http::{HeaderValue, StatusCode};

use super::ConsoleState;
use super::visit::Guest;
use crate::app::{Drawn, centred_page};
use crate::locale::messages::Msg;
use crate::locale::{negotiated, tr};
use crate::paths::{INSTANCES, SIGN_IN, SIGNED_OUT};

/// The console's [`Pages`]: a stopped sign-in drawn as a page from the
/// catalog, in the locale the request negotiates.
#[derive(Debug, Clone)]
pub struct SignInPages {
    /// The locale a request falls back to.
    locale: Locale,
}

impl SignInPages {
    /// The pages of a console whose fallback locale is `locale`.
    #[must_use]
    pub const fn new(locale: Locale) -> Self {
        Self { locale }
    }
}

impl Pages for SignInPages {
    fn stopped(&self, parts: Parts, why: Stopped) -> impl Future<Output = Response> + Send {
        let msg = match &why {
            Stopped::NotConfigured => Msg::SignInNotConfigured,
            Stopped::NoSignInPending => Msg::NoSignInPending,
            Stopped::StateMismatch => Msg::SignInStateMismatch,
            Stopped::NoCode => Msg::RedirectCarriesNoCode,
            Stopped::NoLaunch => Msg::LaunchIncomplete,
            Stopped::UntrustedIssuer => Msg::LaunchNotTrusted,
            Stopped::Rejected(OidcError::Authorization { .. }) => Msg::ProviderDidNotSignIn,
            Stopped::Rejected(_) => Msg::IdTokenDidNotVerify,
            Stopped::NotCompleted(_) => Msg::SignInNotCompleted,
            Stopped::Full => Msg::SessionsFull,
            _ => Msg::SessionUnreadable,
        };
        let status = why.status();
        let page = parts
            .extensions
            .get::<ConsoleState>()
            .cloned()
            .zip(error_status(status))
            .map(|(state, shown)| stopped_page(&Guest::of(state, &parts), (shown, status), msg));
        // TODO(#1285): draw a 401, 502 or 503 stop as a console page once FerroUI's
        // `error_page::Status` draws them; until then it answers its status and the
        // catalog's words.
        let mut answer = page.unwrap_or_else(|| {
            let locale = negotiated(&parts.headers, self.locale.clone());
            (status, tr(&locale, msg)).into_response()
        });
        answer
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        std::future::ready(answer)
    }

    fn session_gone(&self, parts: &Parts) -> String {
        tr(
            &negotiated(&parts.headers, self.locale.clone()),
            Msg::SessionGone,
        )
    }

    fn sign_in_page(&self) -> &'static str {
        SIGN_IN
    }

    fn signed_out(&self) -> &'static str {
        SIGNED_OUT
    }

    fn home(&self) -> &'static str {
        INSTANCES
    }
}

/// The FerroUI error status that draws the HTTP status `status`, `None`
/// for one FerroUI draws no page for.
fn error_status(status: StatusCode) -> Option<Status> {
    [Status::BadRequest, Status::Forbidden, Status::Fault]
        .into_iter()
        .find(|shown| StatusCode::from_u16(shown.code()).is_ok_and(|code| code == status))
}

/// The page of a sign-in or a launch that stopped, in FerroUI's centred
/// layout for `guest`: its status `shown` and why in the catalog's words
/// `msg`, with the way back to the sign-in, answered with `answered`.
fn stopped_page(guest: &Guest, (shown, answered): (Status, StatusCode), msg: Msg) -> Response {
    let locale = &guest.locale;
    let title = tr(locale, Msg::SignInStoppedTitle);
    let drawn = error_page(
        locale,
        ErrorPage {
            status: shown,
            title: title.clone(),
            body: Html::text(tr(locale, msg)),
            hint: None,
            ways: vec![Way {
                label: tr(locale, Msg::BackToSignIn),
                href: String::from(SIGN_IN),
                glyph: Some(Glyph::LOG_IN),
            }],
            detail: None,
        },
    );
    centred_page(guest, Drawn::new(title, drawn).with_status(answered))
}
