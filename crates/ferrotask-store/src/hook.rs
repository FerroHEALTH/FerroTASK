// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The cards and suggestions each CDS Hooks call issued
//! (`docs/architecture.md` sections 8.4 and 11.2).
//!
//! A version 5 UUID cannot be read back to its namespace, so the store
//! keeps, beside the decision record of each hook call, the UUID of every
//! card and suggestion the call issued, with the calling client's `iss`,
//! the hook instance and the CDR subject the call's user mapping named.
//! Feedback joins the decision record by these rows. They hold no patient
//! identifier, and the retention purge removes them with their decision
//! record. No specification governs this: our own design.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// What one hook call issued.
#[derive(Debug)]
pub struct Issued<'a> {
    /// The `uid` of the result, the decision record's key.
    pub decision_uid: Uuid,
    /// The content hash of the module evaluated.
    pub artefact_hash: &'a [u8; 32],
    /// The CDS Service that was called.
    pub service_id: &'a str,
    /// The `iss` of the CDS client that called.
    pub client_iss: &'a str,
    /// The call's `hookInstance`.
    pub hook_instance: &'a str,
    /// The CDR subject the call's user mapping named.
    pub cdr_subject: &'a str,
    /// The cards, each with its suggestions.
    pub cards: &'a [IssuedCard],
}

/// One card a call issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedCard {
    /// The card's UUID.
    pub uuid: Uuid,
    /// The card's name in the module.
    pub name: String,
    /// Each suggestion's UUID and name.
    pub suggestions: Vec<(Uuid, String)>,
}

/// A card as the store keeps it, read back by its UUID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptCard {
    /// The `uid` of the decision record.
    pub decision_uid: Uuid,
    /// The card's name in the module.
    pub card_name: String,
    /// The content hash of the module evaluated.
    pub artefact_hash: Vec<u8>,
    /// The CDS Service that was called.
    pub service_id: String,
    /// The `iss` of the CDS client the card was issued to.
    pub client_iss: String,
    /// The call's `hookInstance`.
    pub hook_instance: String,
    /// The CDR subject the call's user mapping named.
    pub cdr_subject: String,
    /// Each suggestion's UUID and name.
    pub suggestions: Vec<(Uuid, String)>,
}

/// Records what one call issued, inside `tx`, the transaction that writes
/// its decision record.
///
/// # Errors
///
/// Returns the failing statement's error; a UUID issued before is refused.
pub async fn record(tx: &mut PgConnection, issued: &Issued<'_>) -> Result<(), sqlx::Error> {
    for card in issued.cards {
        sqlx::query(
            "INSERT INTO hook_card (card_uuid, decision_uid, card_name, artefact_hash, \
             service_id, client_iss, hook_instance, cdr_subject) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(card.uuid)
        .bind(issued.decision_uid)
        .bind(&card.name)
        .bind(issued.artefact_hash.as_slice())
        .bind(issued.service_id)
        .bind(issued.client_iss)
        .bind(issued.hook_instance)
        .bind(issued.cdr_subject)
        .execute(&mut *tx)
        .await?;
        for (uuid, name) in &card.suggestions {
            sqlx::query(
                "INSERT INTO hook_suggestion (card_uuid, suggestion_uuid, suggestion_name) \
                 VALUES ($1, $2, $3)",
            )
            .bind(card.uuid)
            .bind(uuid)
            .bind(name)
            .execute(&mut *tx)
            .await?;
        }
    }
    Ok(())
}

/// Returns the card issued under `card_uuid`, `None` when none was.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn card(pool: &PgPool, card_uuid: Uuid) -> Result<Option<KeptCard>, sqlx::Error> {
    type Row = (Uuid, String, Vec<u8>, String, String, String, String);
    let row: Option<Row> = sqlx::query_as(
        "SELECT decision_uid, card_name, artefact_hash, service_id, client_iss, \
         hook_instance, cdr_subject FROM hook_card WHERE card_uuid = $1",
    )
    .bind(card_uuid)
    .fetch_optional(pool)
    .await?;
    let Some((
        decision_uid,
        card_name,
        artefact_hash,
        service_id,
        client_iss,
        hook_instance,
        cdr_subject,
    )) = row
    else {
        return Ok(None);
    };
    let suggestions: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT suggestion_uuid, suggestion_name FROM hook_suggestion \
         WHERE card_uuid = $1 ORDER BY suggestion_name",
    )
    .bind(card_uuid)
    .fetch_all(pool)
    .await?;
    Ok(Some(KeptCard {
        decision_uid,
        card_name,
        artefact_hash,
        service_id,
        client_iss,
        hook_instance,
        cdr_subject,
        suggestions,
    }))
}
