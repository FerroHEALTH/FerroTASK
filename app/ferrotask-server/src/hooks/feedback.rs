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
//! recorded item joins the card's decision record, sealed into its chain
//! with the user's comment, and the card's outcome counts toward its
//! artefact's acceptance and override rates (`ferrotask_store::hook::rates`).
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
use ferrotask_store::decision::{CDS_FEEDBACK, append};
use ferrotask_store::hook::{self, KeptCard, NewFeedback};
use uuid::Uuid;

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
    let request: FeedbackRequest =
        serde_json::from_slice(body).map_err(|error| Failure::Malformed(error.to_string()))?;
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
    let body = canonical(item).map_err(|error| store(Box::new(error)))?;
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
    append(&mut tx, card.decision_uid, CDS_FEEDBACK, &body, &hooks.kek)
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

/// Returns the RFC 8785 bytes of `item`.
#[expect(
    clippy::disallowed_types,
    reason = "a feedback item's JSON form is the seam its canonical bytes are taken over"
)]
fn canonical(item: &Feedback) -> Result<Vec<u8>, CanonicalError> {
    let value: serde_json::Value = serde_json::to_value(item).map_err(CanonicalError::Json)?;
    ferrotask_cds::canonical::jcs_data(&value).map_err(CanonicalError::Number)
}

/// A feedback item with no canonical form.
#[derive(Debug, thiserror::Error)]
enum CanonicalError {
    /// The item does not serialise.
    #[error("the feedback item does not serialise")]
    Json(#[source] serde_json::Error),
    /// The item holds a number RFC 8785 has no form for.
    #[error(transparent)]
    Number(ferrotask_cds::canonical::NotCanonicalisable),
}
