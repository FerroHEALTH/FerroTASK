// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's HTTP service, under one set of browser security headers.
//!
//! It serves the health routes, FerroUI's stylesheet, themes and script
//! modules, the brand marks, the sign-in, preference and post routes, and
//! the pages, each drawn whole on the server. Every response carries the
//! browser security headers of `ferrohealth-server`'s `console` under the
//! strict policy of a server-rendered console
//! (`ConsoleHeaders::server_rendered`, FerroUI `docs/consoles.md`):
//! `default-src 'self'; script-src 'self'; style-src 'self'`. Only
//! FerroUI's assets are compressed. A request that is not a safe method is
//! taken only from the console's own pages (`same_origin` of
//! `ferrohealth-server`). The SMART App Launch 2.2.0 standalone and EHR
//! launches, the callback, the sign-out and session routes and the
//! middleware that renews an access token are `ferrohealth-session`'s. No
//! specification governs the console's HTTP surface: our own design.

use std::sync::Arc;

use axum::Extension;
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::Registry;
use ferrohealth_server::console::{self, ConsoleHeaders};
use ferrohealth_server::health::Health;
use ferrohealth_server::refusal::RefusalBody;
use ferrohealth_server::same_origin::{self, SameOrigin};
use ferrohealth_server::section::{ServerSection, TlsSection};
use ferrohealth_server::serve::{Drained, ServeError};
use ferrohealth_session::clock::Clock;
use ferrohealth_session::cookies::{CookieNames, HOST_PREFIX};
use ferrohealth_session::routes::{SignIn, keep_session};
use ferrohealth_session::sessions::Sessions;
use ferrohealth_smart::oidc::RelyingParty;
use ferrohealth_ui::serve::{PREFIX, axum_router};
use http::header::{CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderValue, StatusCode};
use tower_http::compression::CompressionLayer;

use crate::client::{ClientError, Ferrotask};
use crate::config::settings::Settings;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::{
    approvals, artefacts, authoring, compare, definition, halts, instances, lifecycle, operations,
    preferences, queues, settings, task_definitions,
};
use crate::paths::{self, Page};

pub mod session;
pub mod visit;

/// The base name of every cookie the console sets:
/// `ferrotask_console_session` carries the session,
/// `ferrotask_console_sign_in` a pending sign-in, and
/// `ferrotask_console_theme` the theme.
pub const COOKIES: &str = "ferrotask_console";

/// The FerroTASK favicon, the brand's own file.
const FAVICON_SVG: &str = include_str!("../../../../assets/brand/favicon.svg");

/// The FerroTASK mark in the light theme, the brand's own file.
const MARK_LIGHT_SVG: &str = include_str!("../../../../assets/brand/ferrotask-icon.svg");

/// The FerroTASK mark in the dark theme, the brand's own file.
const MARK_DARK_SVG: &str = include_str!("../../../../assets/brand/ferrotask-icon-dark.svg");

/// What every request handler shares.
#[derive(Debug, Clone)]
pub struct ConsoleState {
    settings: Arc<Settings>,
    sign_in: SignIn<session::SignInPages>,
    ferrotask: Ferrotask,
    health: Health,
}

/// Why the console's state could not be built.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    /// A client of the FerroTASK server could not be built.
    #[error(transparent)]
    Client(#[from] ClientError),
    /// The relying party at the OpenID Provider could not be built: its
    /// client, its discovery, or endpoints it cannot use.
    #[error("the OpenID Provider cannot be used")]
    Provider {
        /// What the relying party refused.
        #[source]
        source: Box<ferrohealth_session::config::ConfigError>,
    },
}

impl ConsoleState {
    /// The state for `settings`, with an empty session store; the relying
    /// party discovers the provider's endpoints first when the configuration
    /// does not name them.
    ///
    /// # Errors
    ///
    /// Returns [`StateError::Client`] when the client of the FerroTASK
    /// server cannot be built, and [`StateError::Provider`] for a relying
    /// party that cannot be built or a provider that cannot be read.
    pub async fn new(settings: Settings) -> Result<Self, StateError> {
        Self::with_clock(settings, Clock::system()).await
    }

    /// The state for `settings`, as [`ConsoleState::new`] builds it, with a
    /// session store that counts every lifetime on `clock`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`ConsoleState::new`].
    pub async fn with_clock(settings: Settings, clock: Clock) -> Result<Self, StateError> {
        let ferrotask = Ferrotask::new(&settings.ferrotask)?;
        let party =
            match &settings.oidc {
                Some(oidc) => Some(oidc.checked.relying_party().await.map_err(|source| {
                    StateError::Provider {
                        source: Box::new(source),
                    }
                })?),
                None => None,
            };
        let sessions = Sessions::with_clock(
            settings.session.clone(),
            CookieNames::for_console(COOKIES),
            clock,
        );
        let mut sign_in = SignIn::new(
            sessions,
            party,
            session::SignInPages::new(settings.locale.clone()),
        );
        if let Some(launch) = settings
            .oidc
            .as_ref()
            .and_then(|oidc| oidc.checked.launch())
        {
            sign_in = sign_in.with_launch(launch.clone());
        }
        let lifecycle = Lifecycle::default();
        lifecycle.booted();
        Ok(Self {
            settings: Arc::new(settings),
            sign_in,
            ferrotask,
            health: Health::new(Registry::default(), lifecycle),
        })
    }

    /// The indicators and the phase the health routes read.
    #[must_use]
    pub fn health(&self) -> &Health {
        &self.health
    }

    /// The phase of the console.
    #[must_use]
    pub fn lifecycle(&self) -> &Lifecycle {
        self.health.lifecycle()
    }

    /// The resolved configuration.
    #[must_use]
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The sign-in: the session store and the relying party.
    #[must_use]
    pub fn sign_in(&self) -> &SignIn<session::SignInPages> {
        &self.sign_in
    }

    /// The session store.
    #[must_use]
    pub fn sessions(&self) -> &Sessions {
        self.sign_in.sessions()
    }

    /// The client of the FerroTASK server.
    #[must_use]
    pub fn ferrotask(&self) -> &Ferrotask {
        &self.ferrotask
    }

    /// The relying party of the OpenID Provider; `None` when no provider is
    /// configured.
    #[must_use]
    pub fn relying_party(&self) -> Option<&RelyingParty> {
        self.sign_in.party()
    }

    /// The name every preference cookie starts with on this console, under
    /// the `__Host-` prefix when the cookies are `Secure`.
    #[must_use]
    pub fn preference_prefix(&self) -> String {
        let base = format!("{COOKIES}_");
        if self.settings.session.secure_cookie() {
            format!("{HOST_PREFIX}{base}")
        } else {
            base
        }
    }
}

/// Builds the console's whole HTTP service over `state`.
pub fn router(state: ConsoleState) -> axum::Router {
    let form_action = form_action(&state);
    let check = same_origin_check(state.settings());
    let health = ferrohealth_server::health::routes(state.health().clone());
    let pages = Page::ALL
        .into_iter()
        .map(|page| (page.route(), Some(page), page_handlers(page)))
        .chain(actions())
        .fold(axum::Router::new(), |router, (route, page, handlers)| {
            router.route(
                route,
                match page {
                    Some(page) => handlers.layer(Extension(page)),
                    None => handlers,
                },
            )
        })
        .fallback(crate::pages::not_found)
        .layer(axum::middleware::from_fn_with_state(
            state.sign_in().clone(),
            keep_session::<session::SignInPages>,
        ))
        .merge(ferrohealth_session::routes::router(state.sign_in().clone()))
        .merge(health)
        .route(paths::FAVICON, get(brand))
        .route(paths::MARK_LIGHT, get(brand))
        .route(paths::MARK_DARK, get(brand))
        .layer(axum::middleware::from_fn(move |request, next| {
            same_origin::only(check.clone(), request, next)
        }))
        .layer(Extension(state));
    // NOTE: FerroUI `docs/consoles.md`, "How a console builds": the library's assets
    // carry their own one-year immutable cache, which the console's headers keep.
    let assets = axum_router::router().layer(asset_compression());
    let headers = ConsoleHeaders::server_rendered(form_action);
    pages
        .nest(PREFIX, assets)
        .layer(axum::middleware::from_fn(move |request, next| {
            console::headers(headers.clone(), request, next)
        }))
}

/// The handlers of `page`: its `GET`, and the `POST` of a listing's pager
/// or a form that answers on the page itself.
fn page_handlers(page: Page) -> MethodRouter {
    match page {
        Page::Instances => get(instances::list).post(instances::list),
        Page::Instance => get(instances::execution::execution),
        Page::History => get(instances::history::history).post(instances::history::history),
        Page::Settings => get(settings::overview),
        Page::Setting => get(settings::group).post(settings::propose),
        Page::Halts => get(halts::page),
        Page::Artefacts => get(artefacts::list).post(artefacts::list),
        Page::Artefact
        | Page::ArtefactApprovals
        | Page::ArtefactAutomation
        | Page::ArtefactHistory => get(definition::page),
        Page::ArtefactEdit => get(authoring::edit),
        Page::ArtefactCompare => get(compare::page).post(compare::page),
        Page::TaskDefinitions => get(task_definitions::list).post(task_definitions::list),
        Page::TaskDefinition => get(task_definitions::definition),
        Page::Authoring => get(authoring::blank).post(authoring::post),
        Page::Deployments => get(operations::deployments).post(operations::deployments),
        Page::Queues => get(queues::page).post(queues::page),
        Page::Rates => get(operations::rates).post(operations::rates),
        Page::Audit => get(operations::audit).post(operations::audit),
        Page::SignIn | Page::SignInState => get(crate::pages::sign_in::page),
        Page::Preferences | Page::PreferencesSection => get(preferences::page),
    }
}

/// The routes a page's forms post to, each with the page it draws again on
/// a refusal, `None` for a post that only redirects.
fn actions() -> [(&'static str, Option<Page>, MethodRouter); 17] {
    [
        (
            paths::OPERATOR_ROLE,
            Some(Page::Settings),
            post(settings::name_operator),
        ),
        (
            paths::DECISION,
            Some(Page::Settings),
            post(settings::decide),
        ),
        (
            paths::WITHDRAW,
            Some(Page::Settings),
            post(settings::withdraw_request),
        ),
        (
            paths::AUTOMATION_SWITCH,
            Some(Page::Deployments),
            post(operations::switch),
        ),
        (paths::HALT_SET, Some(Page::Halts), post(halts::set)),
        (paths::HALT_LIFT, Some(Page::Halts), post(halts::lift)),
        (
            paths::HELD_DECISION,
            Some(Page::Queues),
            post(queues::decide),
        ),
        (
            paths::PENDING_RETRY,
            Some(Page::Queues),
            post(queues::retry),
        ),
        (
            paths::ARTEFACT_LIFECYCLE,
            Some(Page::Artefact),
            post(lifecycle::set_state),
        ),
        (
            paths::ARTEFACT_VERSION,
            Some(Page::Artefact),
            post(lifecycle::new_version),
        ),
        (
            paths::ARTEFACT_PUBLICATION,
            Some(Page::Artefact),
            post(lifecycle::publish),
        ),
        (
            paths::ARTEFACT_APPROVAL,
            Some(Page::ArtefactApprovals),
            post(approvals::posting::approve),
        ),
        (
            paths::ARTEFACT_GRANT,
            Some(Page::ArtefactAutomation),
            post(approvals::posting::grant),
        ),
        (
            paths::ARTEFACT_WITHDRAWAL,
            Some(Page::ArtefactAutomation),
            post(approvals::posting::withdraw),
        ),
        (
            paths::ARTEFACT_RETIREMENT,
            Some(Page::ArtefactApprovals),
            post(approvals::posting::retire),
        ),
        (paths::PREFERENCE, None, post(crate::preferences::choose)),
        (
            paths::PREFERENCES_RESET,
            None,
            post(crate::preferences::reset),
        ),
    ]
}

/// The same-origin check of the console's unsafe requests: the console's
/// origin is that of the OpenID Connect redirect URI, and a refusal is the
/// catalog's words in the console's locale.
fn same_origin_check(settings: &Settings) -> SameOrigin {
    let locale = settings.locale.clone();
    let body: RefusalBody = Arc::new(move |_uri, _ids, status, _reason| {
        (
            status,
            [(CACHE_CONTROL, "no-store")],
            tr(&locale, Msg::ForeignRequestRefused),
        )
            .into_response()
    });
    let check = SameOrigin::default().with_body(body);
    match settings.oidc.as_ref() {
        // NOTE: RFC 6454 §4: `oidc.redirect_uri` resolves only as an http or https URL,
        // whose origin is a tuple, so the fallback is never taken and stays closed.
        Some(oidc) => check
            .clone()
            .with_origin(oidc.redirect_uri())
            .unwrap_or(check),
        None => check,
    }
}

/// The sources of the policy's `form-action`: the console itself, and the
/// origin of the provider's end-session endpoint when one is configured.
///
/// A browser holds every redirect a form submission follows to
/// `form-action` (Content Security Policy Level 3, `form-action`), and the
/// sign-out form is answered with a redirect to that endpoint (OpenID
/// Connect RP-Initiated Logout 1.0 §2).
#[must_use]
pub fn form_action(state: &ConsoleState) -> String {
    let end_session = state
        .relying_party()
        .and_then(|party| party.provider().end_session_endpoint())
        .map(url::Url::origin)
        .filter(url::Origin::is_tuple);
    match end_session {
        Some(origin) => format!("'self' {}", origin.ascii_serialization()),
        None => String::from("'self'"),
    }
}

/// The brand marks the console serves, by route.
const BRAND: [(&str, &str); 3] = [
    (paths::FAVICON, FAVICON_SVG),
    (paths::MARK_LIGHT, MARK_LIGHT_SVG),
    (paths::MARK_DARK, MARK_DARK_SVG),
];

/// Serves the brand mark the request's path names as SVG, revalidated so a
/// rebuilt one is fetched again (RFC 9111 §5.2.2.4).
async fn brand(uri: http::Uri) -> Response {
    let Some((_, svg)) = BRAND.iter().find(|(route, _)| uri.path() == *route) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        [
            (CONTENT_TYPE, HeaderValue::from_static("image/svg+xml")),
            (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        *svg,
    )
        .into_response()
}

/// Compresses FerroUI's assets with brotli or gzip, as the request's
/// `Accept-Encoding` chooses.
///
/// Only the assets are compressed: a document can carry what the operator
/// entered beside data an attacker would want, so it is never compressed,
/// which keeps a compression side channel (BREACH) shut.
fn asset_compression() -> CompressionLayer {
    CompressionLayer::new().br(true).gzip(true)
}

/// Serves `router` on `listener`, over `tls` when it is set, until
/// `shutdown` resolves, then drains as `ferrohealth-server` does.
///
/// # Errors
///
/// Returns the [`ServeError`] of TLS files that do not read and of a
/// listener that fails.
pub async fn serve(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    tls: Option<TlsSection>,
    lifecycle: Lifecycle,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<Drained, ServeError> {
    let section = ServerSection {
        tls,
        ..ServerSection::default()
    };
    ferrohealth_server::serve::run(listener, router, &section, lifecycle, shutdown).await
}
