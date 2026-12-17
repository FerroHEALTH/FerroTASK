// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The document every page is drawn in, and the shell around a signed-in
//! page.
//!
//! The document links FerroUI's stylesheet, a brand theme and its one
//! loader script, served under FerroUI's versioned path, and carries the
//! operator's preferences on `<html>`, so a page arrives in its theme
//! before any script runs (FerroUI `docs/consoles.md`, "How a console
//! builds"). The shell is FerroUI's: the top bar with the operator's menu,
//! the navigation of `docs/architecture.md` section 12, the toasts, the
//! footer and the session watch. No specification governs the console's
//! pages: our own design.

use axum::response::{IntoResponse, Response};
use ferrohealth_ui::html::Html;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::serve::Assets;
use ferrohealth_ui::style::Brand;
use ferrohealth_ui::view::menu::{ThemeChoice, UserMenu, user_menu};
use ferrohealth_ui::view::nav::{Entry, Group, Sidebar, sidebar};
use ferrohealth_ui::view::session::{Watch, session_watch};
use ferrohealth_ui::view::shell::{
    Document, Footer, Shell, TopBar, brand_mark, centred, document, lockup, shell, topbar,
};
use ferrohealth_ui::view::toast::{Flash, toast_region};
use http::StatusCode;

use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::paths::{
    ARTEFACT, ARTEFACT_APPROVAL, ARTEFACT_EDIT, ARTEFACT_GRANT, ARTEFACT_LIFECYCLE,
    ARTEFACT_PUBLICATION, ARTEFACT_RETIREMENT, ARTEFACT_VERSION, ARTEFACT_WITHDRAWAL, ARTEFACTS,
    AUDIT, AUTHORING, DECISION, DEPLOYMENTS, EXPIRED, FAVICON, HALT_LIFT, HALT_SET, HALTS,
    HELD_DECISION, HISTORY, INSTANCE, INSTANCES, MARK_DARK, MARK_LIGHT, OPERATOR_ROLE, PREFERENCE,
    PREFERENCES, QUEUES, RATES, SETTING, SETTINGS, WITHDRAW,
};
use crate::server::visit::{Guest, Visit};

/// The console's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The id of the navigation, which the drawer button opens.
const SIDEBAR_ID: &str = "sidebar";

/// The brand theme the document links: FerroTASK's Emerald & Iron.
const BRAND: Brand = Brand::Task;

/// A page's content, before the document and the shell are drawn around it.
#[derive(Debug)]
pub struct Drawn {
    /// The status the page is answered with.
    pub status: StatusCode,
    /// The page's own title, before the console's name.
    pub title: String,
    /// The page's content.
    pub body: Html,
    /// The outcome a redirect named, drawn as a toast.
    pub flash: Vec<Flash>,
}

impl Drawn {
    /// A page answered `200` with no toast.
    #[must_use]
    pub const fn new(title: String, body: Html) -> Self {
        Self {
            status: StatusCode::OK,
            title,
            body,
            flash: Vec::new(),
        }
    }

    /// The page answered with `status`.
    #[must_use]
    pub fn with_status(self, status: StatusCode) -> Self {
        Self { status, ..self }
    }

    /// The page with `flash` drawn as a toast.
    #[must_use]
    pub fn with_flash(mut self, flash: Option<Flash>) -> Self {
        self.flash.extend(flash);
        self
    }
}

/// The footer every page carries.
fn footer(guest: &Guest) -> Footer {
    Footer {
        product: tr(&guest.locale, Msg::ConsoleName).into(),
        version: VERSION.into(),
        about: INSTANCES.into(),
    }
}

/// The whole document of `drawn` in `guest`'s locale and preferences.
fn whole(guest: &Guest, title: &str, body: Html) -> Html {
    let name = tr(&guest.locale, Msg::ConsoleName);
    document(Document {
        locale: guest.locale.clone(),
        preferences: guest.preferences.clone(),
        title: if title.is_empty() {
            name
        } else {
            format!("{title} · {name}")
        },
        assets: Assets::of(BRAND),
        nonce: None,
        head: Html::raw(format!(
            "<link rel=\"icon\" type=\"image/svg+xml\" href=\"{}\">",
            Html::text(FAVICON)
        )),
        body,
    })
}

/// The answer of `body` with `status`, a document no cache keeps.
fn answer(status: StatusCode, body: &Html) -> Response {
    (status, axum::response::Html(String::from(body.as_str()))).into_response()
}

/// The page `drawn` for a reader with no session, in FerroUI's centred
/// layout.
#[must_use]
pub fn centred_page(guest: &Guest, drawn: Drawn) -> Response {
    let body = centred(
        &guest.locale,
        drawn.body,
        toast_region(&guest.locale, drawn.flash),
        footer(guest),
    );
    answer(drawn.status, &whole(guest, &drawn.title, body))
}

/// The navigation entry the page drawn by `route` belongs to, `None` for a
/// page outside the navigation (Your preferences, the fallback): an
/// execution and its history are the instances', an artefact's pages and
/// the authoring forms the artefacts', and a post that draws its page on a
/// refusal is its page's.
fn section(route: Option<&str>) -> Option<&'static str> {
    match route? {
        INSTANCES | INSTANCE | HISTORY => Some(INSTANCES),
        ARTEFACTS | ARTEFACT | ARTEFACT_EDIT | AUTHORING | ARTEFACT_LIFECYCLE
        | ARTEFACT_VERSION | ARTEFACT_PUBLICATION | ARTEFACT_APPROVAL | ARTEFACT_GRANT
        | ARTEFACT_WITHDRAWAL | ARTEFACT_RETIREMENT => Some(ARTEFACTS),
        SETTINGS | SETTING | OPERATOR_ROLE | DECISION | WITHDRAW => Some(SETTINGS),
        HALTS | HALT_SET | HALT_LIFT | HELD_DECISION => Some(HALTS),
        QUEUES => Some(QUEUES),
        DEPLOYMENTS => Some(DEPLOYMENTS),
        RATES => Some(RATES),
        AUDIT => Some(AUDIT),
        _ => None,
    }
}

/// The navigation's groups: the definitions area's, then the operations
/// area's, each the pages of one part of section 12.
fn navigation(visit: &Visit) -> Vec<Group> {
    let locale = visit.locale();
    let entry = |href: &'static str, label: Msg, glyph: Glyph| Entry {
        href: href.into(),
        label: tr(locale, label).into(),
        glyph,
        exact: true,
        count: None,
    };
    vec![
        Group {
            id: "nav-definitions",
            title: tr(locale, Msg::NavDefinitions).into(),
            entries: vec![entry(ARTEFACTS, Msg::Artefacts, Glyph::FILE_CODE)],
        },
        Group {
            id: "nav-run",
            title: tr(locale, Msg::NavRun).into(),
            entries: vec![
                entry(INSTANCES, Msg::Instances, Glyph::ACTIVITY),
                entry(QUEUES, Msg::Queues, Glyph::INBOX),
                entry(HALTS, Msg::Halts, Glyph::SHIELD_OFF),
            ],
        },
        Group {
            id: "nav-configure",
            title: tr(locale, Msg::NavConfigure).into(),
            entries: vec![
                entry(DEPLOYMENTS, Msg::Deployments, Glyph::LAYERS),
                entry(SETTINGS, Msg::Settings, Glyph::SLIDERS_HORIZONTAL),
            ],
        },
        Group {
            id: "nav-review",
            title: tr(locale, Msg::NavReview).into(),
            entries: vec![
                entry(RATES, Msg::Rates, Glyph::CHART_LINE),
                entry(AUDIT, Msg::Audit, Glyph::SCROLL_TEXT),
            ],
        },
    ]
}

/// The page `drawn` in FerroUI's shell, for the signed-in `visit`.
#[must_use]
pub fn framed_page(visit: &Visit, drawn: Drawn) -> Response {
    let locale = visit.locale();
    let guest = &visit.guest;
    let here = visit.path().to_owned();
    let nav = sidebar(
        locale,
        Sidebar {
            id: SIDEBAR_ID,
            label: tr(locale, Msg::NavLabel),
            groups: navigation(visit),
            current: section(guest.route.as_deref())
                .unwrap_or_default()
                .to_owned(),
            rail: None,
            nest: None,
        },
    );
    let operator = visit
        .operator
        .clone()
        .unwrap_or_else(|| tr(locale, Msg::OperatorUnnamed));
    let menu = user_menu(
        locale,
        UserMenu {
            id: "user-menu",
            label: operator.clone(),
            name: Some(operator.clone()),
            who: operator,
            line: tr(locale, Msg::MenuLine),
            preferences: String::from(PREFERENCES),
            theme: ThemeChoice {
                current: guest.preferences.theme,
                action: String::from(PREFERENCE),
                back: here,
            },
            choices: Vec::new(),
            links: Vec::new(),
            shortcuts: None,
            sign_out: Some(String::from(ferrohealth_session::paths::LOGOUT)),
        },
    );
    let framed = shell(
        locale,
        Shell {
            topbar: topbar(
                locale,
                TopBar {
                    sidebar: SIDEBAR_ID,
                    lockup: lockup(
                        INSTANCES,
                        brand_mark(MARK_LIGHT, MARK_DARK),
                        tr(locale, Msg::Product),
                        tr(locale, Msg::ConsoleWord),
                    ),
                    search: None,
                    end: menu,
                },
            ),
            banner: None,
            sidebar: nav,
            content: drawn.body,
            dock: None,
            toasts: toast_region(locale, drawn.flash),
            footer: footer(guest),
        },
    );
    // NOTE: FerroUI `docs/consoles.md`, "The session's end": the watch is drawn once
    // in the shell of a signed-in page, from what the session had left.
    let watch = session_watch(&Watch::new(
        locale,
        ferrohealth_session::paths::SESSION,
        EXPIRED,
        ferrohealth_session::paths::LOGOUT,
        visit.left,
    ));
    answer(
        drawn.status,
        &whole(guest, &drawn.title, framed.then(watch)),
    )
}
