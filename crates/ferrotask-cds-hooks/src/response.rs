// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS Service Response and its cards (CDS Hooks 2.0.1, CDS Service
//! Response, Card Attributes).
//!
//! [`Response`] has a `cards` member and no `systemActions` member, since
//! CDS Hooks 2.0.1 defines those as "Actions that the CDS Service proposes
//! to auto-apply" and the CDS 3.0.0 draft's rendering never produces one
//! (master09, "Card rendering to CDS Hooks"). A [`Suggestion`] carries no
//! `actions`: FerroTASK acts on an accepted suggestion's actions as
//! proposals a person completes (`docs/architecture.md` section 11.2).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::coding::Coding;

/// The body of a successful service call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    /// The cards, empty when the service has no decision support.
    pub cards: Vec<Card>,
}

/// One card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Card {
    /// The card's identifier, which feedback names; a card without one draws
    /// no feedback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<Uuid>,
    /// The summary, under 140 characters.
    pub summary: String,
    /// The detail, as GitHub Flavored Markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The urgency.
    pub indicator: Indicator,
    /// The source of the guidance.
    pub source: Source,
    /// The suggestions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<Suggestion>,
    /// How many suggestions a user may choose; present exactly when there
    /// are suggestions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_behavior: Option<SelectionBehavior>,
    /// The reasons a user may give for overriding the card, each with a
    /// display text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub override_reasons: Vec<Coding>,
    /// The links.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
}

/// A card's urgency, in order of increasing urgency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Indicator {
    /// `info`.
    Info,
    /// `warning`.
    Warning,
    /// `critical`.
    Critical,
}

/// The source of a card's guidance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The label shown for the source.
    pub label: String,
    /// An absolute URL with more about the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// One suggestion of a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Suggestion {
    /// The label shown for the suggestion.
    pub label: String,
    /// The suggestion's identifier, which feedback names.
    pub uuid: Uuid,
    /// Whether the service recommends it.
    pub is_recommended: bool,
}

/// How many suggestions a user may choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SelectionBehavior {
    /// `at-most-one`.
    AtMostOne,
    /// `any`.
    Any,
}

/// A link of a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    /// The label shown for the link.
    pub label: String,
    /// The URL.
    pub url: String,
    /// Whether the URL is a page or a SMART app launch URL.
    #[serde(rename = "type")]
    pub kind: LinkType,
}

/// The type of a link's URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkType {
    /// `absolute`: the URL as it is.
    Absolute,
    /// `smart`: a SMART app launch URL.
    Smart,
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{Card, Indicator, Link, LinkType, Response, SelectionBehavior, Source, Suggestion};
    use crate::coding::Coding;

    #[test]
    fn a_response_has_the_card_members_of_cds_hooks_and_no_system_actions() {
        let response = Response {
            cards: vec![Card {
                uuid: Some(Uuid::nil()),
                summary: "Check the dose".to_owned(),
                detail: Some("A \\*detail\\*".to_owned()),
                indicator: Indicator::Warning,
                source: Source {
                    label: "Local protocol".to_owned(),
                    url: None,
                },
                suggestions: vec![Suggestion {
                    label: "Order a test".to_owned(),
                    uuid: Uuid::nil(),
                    is_recommended: true,
                }],
                selection_behavior: Some(SelectionBehavior::AtMostOne),
                override_reasons: vec![Coding {
                    code: "refused".to_owned(),
                    system: "http://example.org/reasons".to_owned(),
                    display: Some("Patient refused".to_owned()),
                }],
                links: vec![Link {
                    label: "Guideline".to_owned(),
                    url: "https://example.org/g".to_owned(),
                    kind: LinkType::Smart,
                }],
            }],
        };
        let json = serde_json::to_string(&response).unwrap();
        assert!(!json.contains("systemActions"), "{json}");
        assert!(!json.contains("\"actions\""), "{json}");
        for member in [
            "\"uuid\"",
            "\"summary\"",
            "\"detail\"",
            "\"indicator\":\"warning\"",
            "\"source\"",
            "\"isRecommended\":true",
            "\"selectionBehavior\":\"at-most-one\"",
            "\"overrideReasons\"",
            "\"type\":\"smart\"",
        ] {
            assert!(json.contains(member), "{member} in {json}");
        }
        assert_eq!(response, serde_json::from_str(&json).unwrap());
    }

    #[test]
    fn an_empty_response_is_an_empty_card_list() {
        assert_eq!(
            r#"{"cards":[]}"#,
            serde_json::to_string(&Response::default()).unwrap()
        );
    }
}
