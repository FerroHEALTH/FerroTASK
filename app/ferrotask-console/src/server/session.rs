// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The pages the console draws around `ferrohealth-session`'s sign-in.
//!
//! A stopped sign-in is answered in the request's locale with the
//! catalog's words alone, never the provider's, and the sign-in and the
//! sign-out land on the console's own pages. No specification governs the
//! console: our own design.

use axum::response::{IntoResponse as _, Response};
use ferrohealth_session::routes::{Pages, Stopped};
use ferrohealth_smart::oidc::OidcError;
use ferrohealth_ui::i18n::Locale;
use http::header::CACHE_CONTROL;
use http::request::Parts;

use crate::locale::messages::Msg;
use crate::locale::{negotiated, tr};
use crate::paths::{INSTANCES, SIGN_IN, SIGNED_OUT};

/// The console's [`Pages`]: a stopped sign-in answered in plain text from
/// the catalog, in the locale the request negotiates.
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
        let locale = negotiated(&parts.headers, self.locale.clone());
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
        let text = tr(&locale, msg);
        std::future::ready((why.status(), [(CACHE_CONTROL, "no-store")], text).into_response())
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
