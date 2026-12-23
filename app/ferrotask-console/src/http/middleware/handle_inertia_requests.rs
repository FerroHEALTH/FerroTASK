// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The props every page shares, and the Inertia settings that keep a page's
//! data out of the browser's history.

use ferrohealth_session::record::Held;
use laravel::inertia::{self, Props, props};
use laravel::prelude::*;

use crate::config::Site;
use crate::ferrotask::Failure;
use crate::preferences::{Locale, Preferences};
use crate::views::operator::Operator;

/// The session key of the notice a page shows once, such as an expired form.
pub const NOTICE: &str = "notice";

/// The session key of the failure of an action, which the page it returns
/// to draws once.
pub const ACTION_FAILURE: &str = "actionFailure";

/// What the session has left, for the page's session watch.
#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionReport {
    /// The seconds before the idle or the absolute lifetime ends, whichever is first.
    pub seconds_left: u32,
}

/// This build of the console, as the frame and Help name it.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct Product {
    /// The release the console was built as.
    pub version: &'static str,
}

/// The console's Inertia middleware.
#[derive(Debug, Clone)]
pub struct HandleInertiaRequests {
    /// What the frame names.
    pub site: Site,
}

impl inertia::Middleware for HandleInertiaRequests {
    fn share(&self, request: &Request) -> impl Future<Output = laravel::Result<Props>> + Send {
        let held = request.extension::<Held>();
        let left = match held {
            Some(Held::SignedIn(session)) => Some(session.left()),
            _ => None,
        };
        std::future::ready(Ok(props! {
            locale => Locale::of(request),
            preferences => Preferences::of(request),
            product => Product { version: env!("CARGO_PKG_VERSION") },
            site => self.site.clone(),
            operator => held.and_then(Operator::of),
            session => left.map(|left| SessionReport { seconds_left: left.idle.min(left.absolute) }),
            notice => request.session().ok().and_then(|session| session.get::<String>(NOTICE)),
            actionFailure => request.session().ok().and_then(|session| session.get::<Failure>(ACTION_FAILURE)),
            requestId => request.id().map(str::to_owned),
        }))
    }

    // NOTE: laravel-rust 0.5 inertia.md, "History encryption": a page's props reach the
    // browser's history encrypted, and the sign-out clears the key.
    fn configure(&self, config: inertia::Config) -> inertia::Config {
        config.encrypt_history(true)
    }

    fn error_page(&self) -> Option<&str> {
        Some("Error")
    }
}
