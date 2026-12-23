// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console app as its tests build it: the files under this crate, no
//! SSR and Laravel's session in memory.

use ferrohealth_session::routes::SignIn;
use laravel::foundation::ApplicationBuilder;

use crate::config::{Server, Site};
use crate::ferrotask::Ferrotask;
use crate::sign_in::ConsolePages;

/// The console behind the proxies of `server`, over `site`, `sign_in` and `ferrotask`, configured for a test.
pub fn configure(
    server: Server,
    site: Site,
    sign_in: SignIn<ConsolePages>,
    ferrotask: Ferrotask,
) -> ApplicationBuilder {
    crate::console::configure(server, site, sign_in, ferrotask)
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("APP_DEBUG", "false"),
            ("APP_URL", "https://console.example.org"),
            ("CACHE_STORE", "memory"),
            ("INERTIA_SSR", "false"),
            ("SESSION_DRIVER", "memory"),
        ])
}
