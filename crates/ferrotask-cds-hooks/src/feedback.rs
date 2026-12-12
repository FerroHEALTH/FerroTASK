// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Feedback request (CDS Hooks 2.0.1, Feedback): what a user did with a
//! card, posted to `{baseUrl}/cds-services/{id}/feedback`.
//!
//! A Feedback item names the card and the accepted suggestions by the UUIDs
//! the response gave them, and names no user. [`Feedback::check`] holds an
//! item to the conditions the attribute table states.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::coding::Coding;

/// The body of a feedback call: "an object containing an array".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackRequest {
    /// The feedback items.
    pub feedback: Vec<Feedback>,
}

/// One feedback item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Feedback {
    /// The `card.uuid` of the card the item answers.
    pub card: Uuid,
    /// What the user did.
    pub outcome: Outcome,
    /// The suggestions the user accepted; required for `accepted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_suggestions: Option<Vec<AcceptedSuggestion>>,
    /// Why the user overrode the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_reason: Option<OverrideReason>,
    /// When the user acted, in UTC (RFC 3339 §5.6).
    pub outcome_timestamp: String,
}

/// What a user did with a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// One or more suggestions were accepted.
    Accepted,
    /// The card was dismissed, with or without a reason.
    Overridden,
}

impl Outcome {
    /// Returns the outcome as the wire names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Overridden => "overridden",
        }
    }
}

/// One accepted suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptedSuggestion {
    /// The `card.suggestion.uuid` of the suggestion.
    pub id: Uuid,
}

/// Why a user overrode a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverrideReason {
    /// The reason the user chose from the card's override reasons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Coding>,
    /// The user's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_comment: Option<String>,
}

/// A feedback item off the conditions of CDS Hooks 2.0.1, Feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Malformed {
    /// An `accepted` item names no accepted suggestion.
    #[error("an accepted outcome names no accepted suggestion")]
    NoAcceptedSuggestion,
    /// An `overridden` item names accepted suggestions.
    #[error("an overridden outcome names accepted suggestions")]
    SuggestionsOverridden,
    /// An `accepted` item carries an override reason.
    #[error("an accepted outcome carries an override reason")]
    ReasonAccepted,
    /// `outcomeTimestamp` is no RFC 3339 date and time in UTC.
    #[error("the outcome timestamp is no RFC 3339 instant in UTC")]
    Timestamp,
}

impl Feedback {
    /// Returns the instant the user acted, once the item holds to the
    /// conditions of its attribute table.
    ///
    /// # Errors
    ///
    /// The first [`Malformed`] condition the item breaks.
    pub fn check(&self) -> Result<Timestamp, Malformed> {
        let accepted = self
            .accepted_suggestions
            .as_ref()
            .is_some_and(|accepted| !accepted.is_empty());
        match self.outcome {
            Outcome::Accepted if !accepted => return Err(Malformed::NoAcceptedSuggestion),
            Outcome::Accepted if self.override_reason.is_some() => {
                return Err(Malformed::ReasonAccepted);
            }
            Outcome::Overridden if accepted => return Err(Malformed::SuggestionsOverridden),
            Outcome::Accepted | Outcome::Overridden => {}
        }
        // NOTE: CDS Hooks 2.0.1 Feedback, outcomeTimestamp: "in Coordinated Universal Time (UTC)", so an offset other than Z is refused.
        if !self.outcome_timestamp.ends_with(['Z', 'z']) {
            return Err(Malformed::Timestamp);
        }
        self.outcome_timestamp
            .parse::<Timestamp>()
            .map_err(|_unread| Malformed::Timestamp)
    }
}

#[cfg(test)]
mod tests {
    use super::{FeedbackRequest, Malformed, Outcome};

    fn item(json: &str) -> super::Feedback {
        let request: FeedbackRequest =
            serde_json::from_str(&format!(r#"{{"feedback": [{json}]}}"#)).unwrap();
        request.feedback.into_iter().next().unwrap()
    }

    #[test]
    fn the_examples_of_the_specification_read_and_check() {
        let accepted = item(
            r#"{"card": "4e0a3a1e-3283-4575-ab82-028d55fe2719", "outcome": "accepted",
                "acceptedSuggestions": [{"id": "e56e1945-20b3-4393-8503-a1a20fd73152"}],
                "outcomeTimestamp": "2021-12-11T10:05:31Z"}"#,
        );
        assert_eq!(Outcome::Accepted, accepted.outcome);
        assert!(accepted.check().is_ok());
        let overridden = item(
            r#"{"card": "9368d37b-283f-44a0-93ea-547cebab93ed", "outcome": "overridden",
                "overrideReason": {"reason": {"code": "d7ecf885", "system": "https://example.com/cds-hooks/override-reason-system"},
                "userComment": "A comment entered by the clinician."},
                "outcomeTimestamp": "2020-12-11T00:00:00Z"}"#,
        );
        assert!(overridden.check().is_ok());
    }

    #[test]
    fn an_item_off_its_conditions_is_refused() {
        let card = r#""card": "4e0a3a1e-3283-4575-ab82-028d55fe2719""#;
        assert_eq!(
            Err(Malformed::NoAcceptedSuggestion),
            item(&format!(
                r#"{{{card}, "outcome": "accepted", "outcomeTimestamp": "2021-12-11T10:05:31Z"}}"#
            ))
            .check()
        );
        assert_eq!(
            Err(Malformed::SuggestionsOverridden),
            item(&format!(
                r#"{{{card}, "outcome": "overridden", "acceptedSuggestions": [{{"id": "e56e1945-20b3-4393-8503-a1a20fd73152"}}], "outcomeTimestamp": "2021-12-11T10:05:31Z"}}"#
            ))
            .check()
        );
        assert_eq!(
            Err(Malformed::Timestamp),
            item(&format!(
                r#"{{{card}, "outcome": "overridden", "outcomeTimestamp": "2021-12-11T10:05:31+01:00"}}"#
            ))
            .check()
        );
    }

    #[test]
    fn an_unknown_outcome_or_a_card_that_is_no_uuid_does_not_read() {
        assert!(
            serde_json::from_str::<FeedbackRequest>(
                r#"{"feedback": [{"card": "4e0a3a1e-3283-4575-ab82-028d55fe2719", "outcome": "ignored", "outcomeTimestamp": "2021-12-11T10:05:31Z"}]}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<FeedbackRequest>(
                r#"{"feedback": [{"card": "card-1", "outcome": "overridden", "outcomeTimestamp": "2021-12-11T10:05:31Z"}]}"#
            )
            .is_err()
        );
    }
}
