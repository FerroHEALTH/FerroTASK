// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! CDS Hooks 2.0.1 Feedback, `POST {base}/cds-services/{id}/feedback`
//! (`docs/architecture.md` sections 10.5 and 11.2).
//!
//! The client authenticates as Trusting CDS Clients sets out ("The CDS
//! Client authenticates to the CDS service as described in Trusting CDS
//! Clients", CDS Hooks 2.0.1, Feedback). An item is recorded only for a card
//! FerroTASK issued to that same `iss` through that service, naming only
//! suggestions the card carried; any other item is refused and logged. A
//! recorded item joins the card's decision record as the `CARD_FEEDBACK` it
//! reads as (CDS 3.0.0 draft master14, "The CDS Hooks adapter"), sealed into
//! its chain with the user's comment, so the card's outcome stays on record
//! against the artefact that issued it.
//!
//! A Feedback object names no user, so it is no person's act, while a
//! `draft_entry` is committed only by a clinician under their own identity
//! and a `plan_activation` only by a person's act (CDS 3.0.0 draft master03).
//! Each action of an accepted suggestion is therefore offered once, as a
//! proposal on the worklist of the clinician the card was issued to; the
//! feedback commits nothing and activates nothing. CDS Hooks 2.0.1 says a
//! service "may receive feedback for the same card instance multiple times",
//! so every item is recorded with its `outcomeTimestamp` and a repeated
//! acceptance offers no action twice. FerroTASK's own design.

use ferrotask_cds_hooks::feedback::{Feedback, FeedbackRequest, Outcome};
use ferrotask_store::hook::{self, KeptCard, NewFeedback};
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::card_feedback::CardFeedback;
use openehr_cds::draft::cds_3_0::result::feedback_outcome::FeedbackOutcome;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use uuid::Uuid;

use crate::evaluation::record_feedback;
use crate::hooks::Hooks;
use crate::hooks::answer::Failure;
use crate::hooks::catalog::Service;

/// Why one feedback item is not recorded. No variant names a value of the
/// item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Refused {
    /// The item is off the conditions of its attribute table.
    #[error("the item is off the Feedback attribute table: {0}")]
    Malformed(#[from] ferrotask_cds_hooks::feedback::Malformed),
    /// FerroTASK issued no card under its `card` UUID.
    #[error("the item names a card FerroTASK never issued")]
    NeverIssued,
    /// The card was issued to another client.
    #[error("the item names a card issued to another CDS client")]
    OtherClient,
    /// The card was issued by another service.
    #[error("the item names a card of another CDS Service")]
    OtherService,
    /// An accepted suggestion is none the card carried.
    #[error("the item accepts a suggestion the card did not carry")]
    UnknownSuggestion,
}

/// Records the items of `body`, a Feedback request of the verified client
/// `client_iss` to the service `id`, and returns the number refused and
/// the number sent.
///
/// # Errors
///
/// [`Failure::Malformed`] for a body that is no Feedback request, and
/// [`Failure::Store`] when the store does not answer; the items recorded
/// before stay recorded.
pub(crate) async fn record(
    hooks: &Hooks,
    id: &str,
    client_iss: &str,
    body: &[u8],
) -> Result<(usize, usize), Failure> {
    let request: FeedbackRequest = serde_json::from_slice(body)
        .map_err(|error| Failure::unread("Feedback request", &error))?;
    let mut refused = 0_usize;
    for (index, item) in request.feedback.iter().enumerate() {
        if let Err(why) = one(hooks, id, client_iss, item).await? {
            tracing::warn!(
                cds_client = client_iss,
                service = id,
                item = index,
                reason = %why,
                "a CDS Hooks feedback item is refused"
            );
            refused = refused.saturating_add(1);
        }
    }
    Ok((refused, request.feedback.len()))
}

/// Records one item, or says why it is refused.
async fn one(
    hooks: &Hooks,
    id: &str,
    client_iss: &str,
    item: &Feedback,
) -> Result<Result<(), Refused>, Failure> {
    if let Err(malformed) = item.check() {
        return Ok(Err(malformed.into()));
    }
    let store = |error: Box<dyn std::error::Error + Send + Sync>| Failure::Store(error);
    let pool = hooks.store.pool();
    let Some(card) = hook::card(pool, item.card)
        .await
        .map_err(|error| store(Box::new(error)))?
    else {
        return Ok(Err(Refused::NeverIssued));
    };
    if card.client_iss != client_iss {
        return Ok(Err(Refused::OtherClient));
    }
    if card.service_id != id {
        return Ok(Err(Refused::OtherService));
    }
    let accepted: Vec<Uuid> = item
        .accepted_suggestions
        .iter()
        .flatten()
        .map(|suggestion| suggestion.id)
        .collect();
    let mut names = Vec::with_capacity(accepted.len());
    for uuid in &accepted {
        match card.suggestions.iter().find(|(issued, _)| issued == uuid) {
            Some((_, name)) => names.push((*uuid, name.as_str())),
            None => return Ok(Err(Refused::UnknownSuggestion)),
        }
    }
    let offers = offers(hooks, &card, &names).await?;
    let given = card_feedback(item, &card, &names);
    let reason = item
        .override_reason
        .as_ref()
        .and_then(|reason| reason.reason.as_ref())
        .map(|coding| (coding.system.as_str(), coding.code.as_str()));
    let mut tx = pool.begin().await.map_err(|error| store(Box::new(error)))?;
    hook::feedback(
        &mut tx,
        &NewFeedback {
            card_uuid: item.card,
            outcome: item.outcome.as_str(),
            accepted: &accepted,
            override_reason: reason,
            outcome_timestamp: &item.outcome_timestamp,
        },
    )
    .await
    .map_err(|error| store(Box::new(error)))?;
    record_feedback(&mut tx, card.decision_uid, &given, &hooks.kek)
        .await
        .map_err(|error| store(Box::new(error)))?;
    if item.outcome == Outcome::Accepted {
        for (suggestion, action) in &offers {
            hook::offer(&mut tx, item.card, *suggestion, action, &card.cdr_subject)
                .await
                .map_err(|error| store(Box::new(error)))?;
        }
    }
    tx.commit().await.map_err(|error| store(Box::new(error)))?;
    Ok(Ok(()))
}

/// The actions each accepted suggestion of `card` carries, by the module
/// the card was rendered from; none, logged, once no deployment serves
/// that module any more.
async fn offers(
    hooks: &Hooks,
    card: &KeptCard,
    accepted: &[(Uuid, &str)],
) -> Result<Vec<(Uuid, String)>, Failure> {
    if accepted.is_empty() {
        return Ok(Vec::new());
    }
    let services = hooks
        .catalog
        .services()
        .await
        .map_err(|error| Failure::Store(Box::new(error)))?;
    let Some(service) = services
        .iter()
        .find(|service| service.artefact_hash().as_slice() == card.artefact_hash.as_slice())
    else {
        tracing::warn!(
            service = card.service_id.as_str(),
            "no deployment serves the module of an accepted card; its actions are not offered"
        );
        return Ok(Vec::new());
    };
    Ok(accepted
        .iter()
        .flat_map(|(uuid, name)| {
            actions(service, &card.card_name, name)
                .into_iter()
                .map(move |action| (*uuid, action))
        })
        .collect())
}

/// The actions the suggestion `suggestion` of the card `card` carries in
/// the module `service` serves.
fn actions(service: &Service, card: &str, suggestion: &str) -> Vec<String> {
    service
        .module
        .module()
        .cards
        .iter()
        .flatten()
        .filter(|definition| definition.name == card)
        .flat_map(|definition| definition.suggestions.iter().flatten())
        .filter(|definition| definition.name == suggestion)
        .flat_map(|definition| definition.actions.iter().flatten().cloned())
        .collect()
}

/// The `CARD_FEEDBACK` the item `item` on `card` reads as, its accepted
/// suggestions `names` by their names in the module (master14, "The CDS
/// Hooks adapter").
fn card_feedback(item: &Feedback, card: &KeptCard, names: &[(Uuid, &str)]) -> CardFeedback {
    let override_reason = item.override_reason.as_ref();
    CardFeedback {
        card: card.card_name.clone(),
        outcome: match item.outcome {
            Outcome::Accepted => FeedbackOutcome::Accepted,
            Outcome::Overridden => FeedbackOutcome::Overridden,
        },
        accepted_suggestions: (!names.is_empty())
            .then(|| names.iter().map(|(_, name)| (*name).to_owned()).collect()),
        override_reason: override_reason
            .and_then(|reason| reason.reason.as_ref())
            .map(|coding| {
                Box::new(DvCodedText {
                    value: coding
                        .display
                        .clone()
                        .unwrap_or_else(|| coding.code.clone()),
                    hyperlink: None,
                    formatting: None,
                    mappings: None,
                    language: None,
                    encoding: None,
                    defining_code: CodePhrase {
                        terminology_id: TerminologyId {
                            value: coding.system.clone(),
                        },
                        code_string: coding.code.clone(),
                        preferred_term: None,
                    },
                })
            }),
        comment: override_reason.and_then(|reason| reason.user_comment.clone()),
        outcome_time: Iso8601DateTime {
            value: item.outcome_timestamp.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_cds_hooks::feedback::Feedback;
    use ferrotask_store::hook::KeptCard;
    use openehr_cds::draft::cds_3_0::result::feedback_outcome::FeedbackOutcome;
    use uuid::Uuid;

    use super::card_feedback;

    fn card() -> KeptCard {
        KeptCard {
            decision_uid: Uuid::from_u128(1),
            card_name: "sepsis_card".to_owned(),
            artefact_hash: vec![0xaa],
            service_id: "sepsis".to_owned(),
            client_iss: "https://ehr.example".to_owned(),
            hook_instance: "hook-1".to_owned(),
            cdr_subject: "clinician-1".to_owned(),
            suggestions: vec![(Uuid::from_u128(2), "order_lactate".to_owned())],
        }
    }

    // NOTE: CDS 3.0.0 draft master14, The CDS Hooks adapter: a feedback item is recorded as the CARD_FEEDBACK it reads as.
    #[test]
    fn a_feedback_item_reads_as_the_card_feedback_of_its_card() {
        let overridden: Feedback = serde_json::from_str(
            r#"{"card": "00000000-0000-0000-0000-000000000003", "outcome": "overridden",
                "overrideReason": {"reason": {"system": "http://example.org/reasons", "code": "declined", "display": "Declined"}, "userComment": "Not now"},
                "outcomeTimestamp": "2026-12-12T10:06:00Z"}"#,
        )
        .unwrap();
        let given = card_feedback(&overridden, &card(), &[]);
        assert_eq!("sepsis_card", given.card);
        assert_eq!(FeedbackOutcome::Overridden, given.outcome);
        assert_eq!(None, given.accepted_suggestions);
        let reason = given.override_reason.unwrap();
        assert_eq!("Declined", reason.value);
        assert_eq!(
            "http://example.org/reasons",
            reason.defining_code.terminology_id.value
        );
        assert_eq!("declined", reason.defining_code.code_string);
        assert_eq!(Some("Not now".to_owned()), given.comment);
        assert_eq!("2026-12-12T10:06:00Z", given.outcome_time.value);

        let accepted: Feedback = serde_json::from_str(
            r#"{"card": "00000000-0000-0000-0000-000000000003", "outcome": "accepted",
                "acceptedSuggestions": [{"id": "00000000-0000-0000-0000-000000000002"}],
                "outcomeTimestamp": "2026-12-12T10:05:00Z"}"#,
        )
        .unwrap();
        let given = card_feedback(&accepted, &card(), &[(Uuid::from_u128(2), "order_lactate")]);
        assert_eq!(FeedbackOutcome::Accepted, given.outcome);
        assert_eq!(
            Some(vec!["order_lactate".to_owned()]),
            given.accepted_suggestions
        );
        assert!(given.override_reason.is_none() && given.comment.is_none());
    }
}
