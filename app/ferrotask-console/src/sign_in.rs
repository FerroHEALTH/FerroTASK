// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator's sign-in: `ferrohealth-session`'s code flow with PKCE, its
//! store in this process and the pages the console draws around it.
//!
//! The access, refresh and ID tokens stay in [`Sessions`]; the browser holds
//! only the `__Host-ferrotask_console_session` cookie with an opaque id.

use std::future::Future;

use ferrohealth_session::clock::Clock;
use ferrohealth_session::cookies::CookieNames;
use ferrohealth_session::routes::{Pages, SignIn, Stopped};
use ferrohealth_session::sessions::Sessions;
use http::request::Parts;
use laravel::http::IntoResponse as _;
use laravel::inertia::{self, props};

use crate::config::Settings;
use crate::config::error::Error;

/// The base name of the console's cookies.
pub const COOKIES: &str = "ferrotask_console";

/// The console's sign-in page.
pub const SIGN_IN: &str = "/sign-in";

/// Where a sign-out lands.
pub const SIGNED_OUT: &str = "/signed-out";

/// Where a request whose session ended lands.
pub const EXPIRED: &str = "/session-expired";

/// The pages around the sign-in: a stopped sign-in is the Inertia page
/// `Auth/Stopped` whose props say why and whether to try again.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConsolePages;

impl Pages for ConsolePages {
    fn stopped(
        &self,
        _parts: Parts,
        why: Stopped,
    ) -> impl Future<Output = axum::response::Response> + Send {
        let page = inertia::render(
            "Auth/Stopped",
            props! { code => why.code(), retry => why.retry() },
        )
        .with_status(why.status());
        std::future::ready(page.into_response().into_http())
    }

    fn sign_in_page(&self) -> &'static str {
        SIGN_IN
    }

    fn signed_out(&self) -> &'static str {
        SIGNED_OUT
    }

    fn home(&self) -> &'static str {
        "/"
    }
}

/// The sign-in of `settings`, its session store counting on `clock`, taking
/// the launches `[oidc.launch]` configures; the relying party reads the
/// provider's metadata first.
///
/// # Errors
/// Returns [`Error::Provider`] when the relying party cannot be built or the
/// provider cannot be read.
pub async fn sign_in(settings: &Settings, clock: Clock) -> Result<SignIn<ConsolePages>, Error> {
    let party = match &settings.oidc {
        Some(oidc) => Some(
            oidc.relying_party()
                .await
                .map_err(|source| Error::Provider(Box::new(source)))?,
        ),
        None => None,
    };
    let sessions = Sessions::with_clock(
        settings.session.clone(),
        CookieNames::for_console(COOKIES),
        clock,
    );
    let sign_in = SignIn::new(sessions, party, ConsolePages);
    Ok(
        match settings.oidc.as_ref().and_then(|oidc| oidc.launch()) {
            Some(launch) => sign_in.with_launch(launch.clone()),
            None => sign_in,
        },
    )
}
