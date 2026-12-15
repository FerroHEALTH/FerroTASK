// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Your preferences at `/preferences` and `/preferences/{section}`:
//! FerroUI's page with its three tabs and the library's six preferences.
//! No specification governs the preferences: our own design.

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::calendar::Weekday;
use ferrohealth_ui::view::preferences::{
    PreferencesPage, Section, SectionRoutes, preferences_page,
};

use crate::app::{Drawn, framed_page};
use crate::locale::messages::Msg;
use crate::locale::{choices, tr};
use crate::paths::{PREFERENCE, PREFERENCES, PREFERENCES_RESET};
use crate::server::visit::Visit;

/// Draws Your preferences on the tab its address names.
pub async fn page(visit: Visit, section: Option<Path<String>>) -> Response {
    let section = section.map_or(Some(Section::Appearance), |Path(name)| {
        Section::parse(&name)
    });
    let Some(section) = section else {
        return crate::pages::not_found(Ok(visit)).await;
    };
    let routes = SectionRoutes {
        appearance: String::from(PREFERENCES),
        language: format!("{PREFERENCES}/language"),
        keyboard: format!("{PREFERENCES}/keyboard"),
    };
    let guest = &visit.guest;
    let saved = guest
        .query_value("saved")
        .filter(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    let browser = choices()
        .into_iter()
        .find(|locale| locale.tag() == guest.browser.tag())
        .unwrap_or_default();
    let locale = visit.locale();
    let drawn = preferences_page(
        locale,
        PreferencesPage {
            section,
            routes,
            reading: false,
            preferences: guest.preferences.clone(),
            action: String::from(PREFERENCE),
            saved,
            accent: tr(locale, Msg::Accent),
            languages: choices(),
            browser,
            week_from_language: Weekday::Monday,
            shortcuts: None,
            reset: String::from(PREFERENCES_RESET),
            own: Vec::new(),
        },
    );
    framed_page(&visit, Drawn::new(tr(locale, Msg::Preferences), drawn))
}
