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
    use fluent_syntax::ast::{
        Entry, Expression, InlineExpression, Pattern, PatternElement, Resource,
    };
    use fluent_templates::fluent_bundle::{FluentArgs, FluentBundle, FluentResource, FluentValue};
    use std::borrow::Cow;
    use std::collections::{BTreeSet, HashMap};

    /// The English catalog's source.
    const ENGLISH: &str = include_str!("../../locales/en/ferrotask-console.ftl");

    /// Adds to `into` the placeholder of every variable `pattern` reads,
    /// through the messages it references in `resource`.
    fn placeholders<'s>(
        resource: &Resource<&'s str>,
        pattern: &Pattern<&'s str>,
        into: &mut BTreeSet<&'s str>,
    ) {
        for element in &pattern.elements {
            if let PatternElement::Placeable { expression } = element {
                expression_placeholders(resource, expression, into);
            }
        }
    }

    /// Adds to `into` the placeholders `expression` reads.
    fn expression_placeholders<'s>(
        resource: &Resource<&'s str>,
        expression: &Expression<&'s str>,
        into: &mut BTreeSet<&'s str>,
    ) {
        match expression {
            Expression::Inline(inline) => inline_placeholders(resource, inline, into),
            Expression::Select { selector, variants } => {
                inline_placeholders(resource, selector, into);
                for variant in variants {
                    placeholders(resource, &variant.value, into);
                }
            }
        }
    }

    /// Adds to `into` the placeholders `inline` reads.
    fn inline_placeholders<'s>(
        resource: &Resource<&'s str>,
        inline: &InlineExpression<&'s str>,
        into: &mut BTreeSet<&'s str>,
    ) {
        match inline {
            InlineExpression::VariableReference { id } => {
                into.insert(id.name);
            }
            InlineExpression::FunctionReference { arguments, .. }
            | InlineExpression::TermReference {
                arguments: Some(arguments),
                ..
            } => {
                for argument in arguments
                    .positional
                    .iter()
                    .chain(arguments.named.iter().map(|named| &named.value))
                {
                    inline_placeholders(resource, argument, into);
                }
            }
            InlineExpression::MessageReference { id, .. } => {
                into.extend(placeholders_of(resource, id.name));
            }
            InlineExpression::Placeable { expression } => {
                expression_placeholders(resource, expression, into);
            }
            InlineExpression::StringLiteral { .. }
            | InlineExpression::NumberLiteral { .. }
            | InlineExpression::TermReference {
                arguments: None, ..
            } => {}
        }
    }

    /// The placeholders the message `id` of `resource` reads.
    fn placeholders_of<'s>(resource: &Resource<&'s str>, id: &str) -> BTreeSet<&'s str> {
        let mut read = BTreeSet::new();
        for entry in &resource.body {
            if let Entry::Message(message) = entry
                && message.id.name == id
                && let Some(value) = &message.value
            {
                placeholders(resource, value, &mut read);
            }
        }
        read
    }

    #[test]
    fn every_message_is_in_the_english_catalog() {
        let english = fluent_templates::langid!("en");
        let resource = fluent_syntax::parser::parse(ENGLISH).expect("the English catalog parses");
        for msg in Msg::ALL {
            // NOTE: no specification governs this: our own design; the number one fills a
            // plural selector and a text placeholder alike.
            let args: HashMap<Cow<'static, str>, FluentValue<'_>> =
                placeholders_of(&resource, msg.id())
                    .into_iter()
                    .map(|name| (Cow::Owned(name.to_owned()), FluentValue::from(1)))
                    .collect();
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

    #[test]
    fn a_message_formats_with_a_placeholder_of_any_name() {
        let source = "synthetic-reason = Held { $reason } for { $count ->\n    [one] one point\n   *[other] { $count } points\n}, as { synthetic-cause }.\nsynthetic-cause = { $cause }\n";
        let resource = fluent_syntax::parser::parse(source).expect("the synthetic catalog parses");
        let names = placeholders_of(&resource, "synthetic-reason");
        assert_eq!(
            vec!["cause", "count", "reason"],
            names.iter().copied().collect::<Vec<_>>()
        );
        let mut bundle = FluentBundle::new(vec![fluent_templates::langid!("en")]);
        bundle
            .add_resource(
                FluentResource::try_new(source.to_owned()).expect("the synthetic catalog reads"),
            )
            .expect("the synthetic catalog joins the bundle");
        let pattern = bundle
            .get_message("synthetic-reason")
            .and_then(|message| message.value())
            .expect("the synthetic message has a value");
        let mut args = FluentArgs::new();
        for name in names {
            args.set(name, FluentValue::from(1));
        }
        let mut errors = Vec::new();
        let words = bundle.format_pattern(pattern, Some(&args), &mut errors);
        assert!(errors.is_empty(), "no placeholder is missing: {errors:?}");
        assert!(
            !words.contains("{$"),
            "every placeholder is filled: {words}"
        );
    }
}
