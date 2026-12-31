// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console app: its configuration, middleware, routes and services.

use std::process::ExitCode;

use axum::middleware::from_fn;
use ferrohealth_server::console_page;
use ferrohealth_session::clock::Clock;
use ferrohealth_session::routes::{SessionLayer, SignIn};
use laravel::Application;
use laravel::crypt::Cipher;
use laravel::foundation::ApplicationBuilder;
use laravel::head::Head;
use laravel::http::layer;
use laravel::http::middleware::TokenMismatch;
use laravel::inertia;
use laravel::prelude::*;

use crate::config::error::Error;
use crate::config::{Config, Server, Site};
use crate::ferrotask::Ferrotask;
use crate::http::middleware::content_security_policy::ContentSecurityPolicy;
use crate::http::middleware::handle_inertia_requests::{HandleInertiaRequests, NOTICE};
use crate::http::middleware::privacy_headers::privacy_headers;
use crate::log::{self, error_line, keep_request_id, request_line};
use crate::routes;
use crate::sign_in::{self, ConsolePages};

/// Reads the console's file, reads the provider it names and builds the
/// app, ready to run.
///
/// # Errors
/// Returns the [`Error`] of the file, the provider or the client.
pub fn boot() -> Result<ApplicationBuilder, Error> {
    let settings = Config::load()?.resolve()?;
    install_tls_provider();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Error::Runtime)?;
    let sign_in = runtime.block_on(sign_in::sign_in(&settings, Clock::system()))?;
    let ferrotask = Ferrotask::new(&settings.ferrotask).map_err(Error::Client)?;
    Ok(configure(
        settings.server,
        settings.site,
        sign_in,
        ferrotask,
    ))
}

/// Runs the app of `builder` over the console's own log.
///
/// # Errors
/// Returns [`Error::App`] when the framework refuses the app, and
/// [`Error::Log`] when the log cannot start.
pub fn run(builder: ApplicationBuilder) -> Result<ExitCode, Error> {
    let application = builder
        .try_create()
        .map_err(|error| Error::App(Box::new(error)))?;
    let _log = log::start(&application.config().logging).map_err(Error::Log)?;
    Ok(application.run())
}

/// Installs the family TLS provider as the rustls process default, unless
/// one is installed already, so every client the console builds offers
/// X25519MLKEM768 first.
pub fn install_tls_provider() {
    // NOTE: RFC 10024; rustls 0.23.48 orders its default groups P-384 before
    // X25519, and reqwest builds every client over the process default.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // An `Err` means another caller installed one first, which serves.
        drop(rustls::crypto::CryptoProvider::install_default(
            std::sync::Arc::unwrap_or_clone(ferrohealth_server::tls::provider()),
        ));
    }
}

/// The console app behind the proxies of `server`, over `site`, `sign_in` and `ferrotask`.
pub fn configure(
    server: Server,
    site: Site,
    sign_in: SignIn<ConsolePages>,
    ferrotask: Ferrotask,
) -> ApplicationBuilder {
    Application::configure()
        .with_config(|config, _| {
            // NOTE: NIST SP 800-38D; laravel-rust 0.6 encryption.md, "Configuration": cookies
            // default to AES-256-CBC, so the console seals them with AES-256-GCM.
            config.app.cipher = Cipher::Aes256Gcm;
        })
        .with_head(|head, config| {
            head.defaults(Head::new().title_template(format!("%s - {}", config.app.name)));
        })
        .with_errors(|errors, _| {
            errors.report_all(error_line);
            // NOTE: laravel-rust 0.6 inertia.md, "Expired pages": a 303 sends an expired form
            // back with a GET, and the notice is a message key, never text.
            errors.render(|_: &TokenMismatch, request, _| {
                request
                    .header("X-Inertia")
                    .is_some()
                    .then(|| Redirect::back().status(303).with(NOTICE, "pageExpired"))
            });
        })
        .with_middleware({
            let policy = ContentSecurityPolicy::new(sign_in.party());
            let shared = HandleInertiaRequests { site: site.clone() };
            move |middleware, config| {
                // NOTE: RFC 7239 §8.1: a forwarded header is believed only from a proxy the
                // operator names; it says whether the browser is on https.
                middleware.trust_proxies(server.trusted_proxies.iter().map(ToString::to_string));
                // NOTE: laravel-rust 0.6 middleware.md, "Trusting proxies": a proxy that passes a client's
                // `X-Forwarded-Host` along would let the client choose the host of a redirect.
                middleware.trust_forwarded_headers(["X-Forwarded-For", "X-Forwarded-Proto"]);
                middleware.prepend(keep_request_id);
                middleware.append(policy.for_debug(config.app.debug));
                middleware.append(privacy_headers);
                middleware.web(move |web| {
                    web.append(request_line);
                    // A refused form goes back to its own page: `no-referrer` leaves the browser without a
                    // `Referer`, and the last page the session saw can be a page of another tab.
                    web.append(layer(from_fn(console_page::referer)))
                        .append(layer(SessionLayer::new(sign_in)))
                        .append(inertia::middleware(shared));
                });
            }
        })
        .with_routing(|routing, _| {
            routing.web(routes::web).health("/up");
        })
        .with_services(move |app| {
            app.instance(ferrotask);
            app.instance(site);
        })
}
