// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The cards an evaluation emitted, rendered as CDS Hooks 2.0.1 cards by the
//! CDS 3.0.0 draft's table (master09, "Card rendering to CDS Hooks").
//!
//! `uuid` is the version 5 UUID in the namespace of the result's `uid`
//! named by the card's name, so feedback joins the result; `summary`,
//! `detail`, `source.label`, each suggestion's and link's label are the
//! term texts in the rendering language, the detail with its placeholders
//! rendered and every character Markdown gives a meaning escaped; each
//! suggestion has its own version 5 UUID from the result's `uid` and its
//! name, and carries no actions; each override reason is the `Coding` of
//! its code reference. The rendering never produces `systemActions`.

use ferrotask_cds_hooks::coding::Coding;
use ferrotask_cds_hooks::response::{
    Card, Indicator, Link, LinkType, SelectionBehavior, Source, Suggestion,
};
use openehr_cds::draft::cds_3_0::output::card_definition::CardDefinition;
use openehr_cds::draft::cds_3_0::output::card_indicator::CardIndicator;
use openehr_cds::draft::cds_3_0::output::link_kind::LinkKind;
use openehr_cds::draft::cds_3_0::output::selection_behavior;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use uuid::Uuid;

use crate::card_text::{Segment, segments};
use crate::check::items;
use crate::evaluate::Placeholders;
use crate::set::LoadedModule;

/// The term every module that uses a placeholder defines, shown for a value
/// absent or unknown (master07, "Placeholders in card texts").
const NOT_AVAILABLE: &str = "not_available";

/// A card that cannot be rendered: an engine fault, since a loaded module's
/// texts and the result the engine made agree by the load checks.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    /// The result's `uid` is no UUID.
    #[error("the result uid is no UUID")]
    Uid,
    /// The result names a card the module does not define.
    #[error("the result emits `{0}`, which is no card of the module")]
    Card(String),
    /// A term has no text in the rendering language.
    #[error("the term `{code}` has no text in `{language}`")]
    Term {
        /// The term code.
        code: String,
        /// The rendering language.
        language: String,
    },
    /// A card text is off the `card-text` rule.
    #[error("a card text is off the card-text rule: {0}")]
    Text(String),
    /// An enumeration holds a value the draft does not define.
    #[error("the {0} is no value the draft defines")]
    Value(&'static str),
    /// An override reason names no code reference.
    #[error("the override reason `{0}` names no code reference")]
    Reason(String),
}

/// Returns the rendering language: the first of `preferred` the module has
/// term texts in, else its original language (`docs/architecture.md`
/// section 25.5).
#[must_use]
pub fn language<'a>(module: &LoadedModule, preferred: impl IntoIterator<Item = &'a str>) -> String {
    let definition = module.module();
    let languages = &definition.terminology.term_definitions;
    preferred
        .into_iter()
        .find(|wanted| languages.iter().any(|set| set.language == *wanted))
        .map_or_else(
            || definition.original_language.code_string.clone(),
            str::to_owned,
        )
}

/// Renders every card `result` emitted, in `language`, with the placeholder
/// display forms `placeholders`.
///
/// # Errors
///
/// A [`RenderError`] when the module and the result disagree, which the
/// load checks rule out.
pub fn cards(
    module: &LoadedModule,
    result: &EvaluationResult,
    placeholders: &Placeholders,
    language: &str,
) -> Result<Vec<Card>, RenderError> {
    let namespace = Uuid::parse_str(result.uid.value()).map_err(|_unread| RenderError::Uid)?;
    let terms = Terms { module, language };
    items(&result.cards)
        .iter()
        .map(|emitted| {
            let card = items(&module.module().cards)
                .iter()
                .find(|card| card.name == emitted.name)
                .ok_or_else(|| RenderError::Card(emitted.name.clone()))?;
            render(&terms, card, namespace, placeholders)
        })
        .collect()
}

/// The term texts of one module in one language.
struct Terms<'a> {
    module: &'a LoadedModule,
    language: &'a str,
}

impl Terms<'_> {
    /// Returns the text of the term `code`.
    fn text(&self, code: &str) -> Result<&str, RenderError> {
        self.module
            .module()
            .terminology
            .term_definitions
            .iter()
            .filter(|set| set.language == self.language)
            .flat_map(|set| set.terms.iter())
            .find(|term| term.code == code)
            .map(|term| term.text.as_str())
            .ok_or_else(|| RenderError::Term {
                code: code.to_owned(),
                language: self.language.to_owned(),
            })
    }
}

/// Renders one card.
fn render(
    terms: &Terms<'_>,
    card: &CardDefinition,
    namespace: Uuid,
    placeholders: &Placeholders,
) -> Result<Card, RenderError> {
    let detail = card
        .detail
        .as_deref()
        .map(|code| detail(terms, code, placeholders))
        .transpose()?;
    let suggestions = items(&card.suggestions)
        .iter()
        .map(|suggestion| {
            Ok(Suggestion {
                label: terms.text(&suggestion.label)?.to_owned(),
                uuid: Uuid::new_v5(&namespace, suggestion.name.as_bytes()),
                is_recommended: suggestion.recommended == Some(true),
            })
        })
        .collect::<Result<Vec<_>, RenderError>>()?;
    let codes = items(&terms.module.module().terminology.codes);
    let override_reasons = items(&card.override_reasons)
        .iter()
        .map(|name| {
            let code = codes
                .iter()
                .find(|code| &code.name == name)
                .ok_or_else(|| RenderError::Reason(name.clone()))?;
            // NOTE: CDS Hooks 2.0.1 Reasons for rejecting a card: a service MUST provide a display, so the term text stands in for a missing one.
            let display = match &code.display {
                Some(display) => display.clone(),
                None => terms.text(&code.name)?.to_owned(),
            };
            Ok(Coding {
                code: code.code.clone(),
                system: code.system.clone(),
                display: Some(display),
            })
        })
        .collect::<Result<Vec<_>, RenderError>>()?;
    let links = items(&card.links)
        .iter()
        .map(|link| {
            Ok(Link {
                label: terms.text(&link.label)?.to_owned(),
                url: link.url.clone(),
                kind: match link.kind {
                    LinkKind::Absolute => LinkType::Absolute,
                    LinkKind::Smart => LinkType::Smart,
                    LinkKind::Other(_) => return Err(RenderError::Value("link kind")),
                },
            })
        })
        .collect::<Result<Vec<_>, RenderError>>()?;
    let selection_behavior = match (suggestions.is_empty(), &card.selection_behavior) {
        (true, _) | (false, None) => None,
        (false, Some(selection_behavior::SelectionBehavior::AtMostOne)) => {
            Some(SelectionBehavior::AtMostOne)
        }
        (false, Some(selection_behavior::SelectionBehavior::Any)) => Some(SelectionBehavior::Any),
        (false, Some(selection_behavior::SelectionBehavior::Other(_))) => {
            return Err(RenderError::Value("selection behaviour"));
        }
    };
    Ok(Card {
        uuid: Some(Uuid::new_v5(&namespace, card.name.as_bytes())),
        summary: terms.text(&card.summary)?.to_owned(),
        detail,
        indicator: match card.indicator {
            CardIndicator::Info => Indicator::Info,
            CardIndicator::Warning => Indicator::Warning,
            CardIndicator::Critical => Indicator::Critical,
            CardIndicator::Other(_) => return Err(RenderError::Value("card indicator")),
        },
        source: Source {
            label: terms.text(&card.source_label)?.to_owned(),
            url: card.source_url.clone(),
        },
        suggestions,
        selection_behavior,
        override_reasons,
        links,
    })
}

/// The detail term `code` with its placeholders rendered, as Markdown that
/// reads as written.
fn detail(
    terms: &Terms<'_>,
    code: &str,
    placeholders: &Placeholders,
) -> Result<String, RenderError> {
    let mut text = String::new();
    for segment in segments(terms.text(code)?).map_err(RenderError::Text)? {
        match segment {
            Segment::Text(literal) => text.push_str(&literal),
            Segment::Placeholder(name) => {
                match placeholders.get(&name).and_then(Option::as_deref) {
                    Some(shown) => text.push_str(shown),
                    None => text.push_str(terms.text(NOT_AVAILABLE)?),
                }
            }
        }
    }
    Ok(escape_markdown(&text))
}

/// Escapes every ASCII punctuation character with a backslash, the set
/// GitHub Flavored Markdown lets a backslash escape (GFM §2.4), so the text
/// reads as written.
fn escape_markdown(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::escape_markdown;

    #[test]
    fn every_ascii_punctuation_character_is_escaped_and_nothing_else() {
        assert_eq!(
            r"Score 7\.5 \*high\* \[see\]\(x\) \# \_a\_ \< é",
            escape_markdown("Score 7.5 *high* [see](x) # _a_ < é")
        );
    }
}
