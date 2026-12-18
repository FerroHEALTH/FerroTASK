// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's own words, one Fluent catalog per language under
//! `locales/`.
//!
//! Each catalog is embedded at build time and looked up in the locale the
//! request chose, so the console's words and FerroUI's follow one choice
//! (FerroUI `.claude/rules/console-ui.md` §13). English is the one catalog
//! that ships and the one every lookup falls back to. No specification
//! governs the catalog layout: our own design; the message syntax is
//! Project Fluent's.

use ferrohealth_ui::i18n::{Arg, Locale};
use ferrohealth_ui::theme::Preferences;
use fluent_templates::Loader;

use messages::Msg;

pub mod messages;

fluent_templates::static_loader! {
    static SHIPPED = {
        locales: "./locales",
        fallback_language: "en",
        // NOTE: Project Fluent's guide, "Bidirectionality": the isolation marks around a
        // placeable are for mixed-direction text; the English catalog draws none.
        customise: |bundle| {
            bundle.set_use_isolating(false);
            bundle.set_formatter(Some(ferrohealth_ui::i18n::number::format_number));
        },
    };
}

/// The console's catalog, every language it ships.
#[must_use]
pub fn catalog() -> &'static (dyn Loader + Send + Sync) {
    &*SHIPPED
}

/// The console's message `msg` in `locale`.
#[must_use]
pub fn tr(locale: &Locale, msg: Msg) -> String {
    locale.lookup(catalog(), msg.id())
}

/// The console's message `msg` in `locale`, with the placeables `args`
/// filled in.
#[must_use]
pub fn tr_with(locale: &Locale, msg: Msg, args: &[(&'static str, Arg)]) -> String {
    locale.lookup_with(catalog(), msg.id(), args)
}

/// The locales the language preference offers: every catalog the console
/// ships, English first.
#[must_use]
pub fn choices() -> Vec<Locale> {
    let mut tags: Vec<String> = catalog().locales().map(ToString::to_string).collect();
    tags.sort();
    // NOTE: no specification governs this: our own design; a directory under
    // `locales/` that is no language tag is a build defect the catalog test reports.
    let mut found: Vec<Locale> = tags
        .iter()
        .filter(|tag| tag.as_str() != "en")
        .filter_map(|tag| Locale::parse(tag).ok())
        .collect();
    found.insert(0, Locale::default());
    found
}

/// The locale of a request with `headers`: the best language of its
/// `Accept-Language` the catalog holds, else `configured`.
#[must_use]
pub fn negotiated(headers: &http::HeaderMap, configured: Locale) -> Locale {
    // NOTE: RFC 9110 §12.5.4: a header that is no visible ASCII names no
    // language, so the request falls to the configured one.
    let header = headers
        .get(http::header::ACCEPT_LANGUAGE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    Locale::negotiate_with(header, catalog(), configured)
}

/// The locale a page is drawn in: the language the operator chose in Your
/// preferences when the console ships it, else the request's negotiated
/// one.
#[must_use]
pub fn chosen(preferences: &Preferences, headers: &http::HeaderMap, configured: Locale) -> Locale {
    preferences
        .language
        .tag()
        .and_then(|tag| choices().into_iter().find(|locale| locale.tag() == tag))
        .unwrap_or_else(|| negotiated(headers, configured))
}

#[cfg(test)]
mod tests {
    use super::catalog;
    use super::messages::Msg;
    use ferrohealth_ui::i18n::Locale;
    use fluent_templates::fluent_bundle::FluentValue;
    use std::borrow::Cow;
    use std::collections::HashMap;

    #[test]
    fn every_message_is_in_the_english_catalog() {
        let english = fluent_templates::langid!("en");
        let args: HashMap<Cow<'static, str>, FluentValue<'_>> = [
            "count",
            "value",
            "uid",
            "status",
            "from",
            "hold",
            "item",
            "most",
            "point",
            "time",
            "since",
            "definition",
            "number",
            "due",
        ]
        .into_iter()
        .map(|name| (Cow::Borrowed(name), FluentValue::from(1)))
        .collect();
        for msg in Msg::ALL {
            assert!(
                catalog()
                    .try_lookup_with_args(&english, msg.id(), &args)
                    .is_some_and(|words| !words.trim().is_empty()),
                "{} is missing",
                msg.id()
            );
        }
        assert_eq!("en", Locale::default().tag());
    }
}
