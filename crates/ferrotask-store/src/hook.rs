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

use ferrotask_operator_api::governance::{ArtefactRate, RatePage};
use ferrotask_operator_api::sort::{RateKey, Sort};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::page;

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

/// The current version of a deployment of a decision module whose latest
/// approval is in force: what a CDS Service may answer for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Serving {
    /// The deployment id.
    pub deployment_id: String,
    /// The deployment's current version.
    pub version: i32,
    /// The module's content hash.
    pub artefact_hash: Vec<u8>,
    /// The module's complete identifier.
    pub declared_id: String,
    /// What the deployment serves, as JSON.
    pub settings: String,
    /// The OPTs its approval names, each as the bytes the upload stored.
    pub templates: Vec<Vec<u8>>,
    /// The content hash of each of those OPTs, in the approval's order.
    pub template_hashes: Vec<Vec<u8>>,
    /// The id of the store's latest lifecycle move, 0 before any: a move
    /// changes it, and with it what a module is evaluated in.
    pub latest_move: i64,
}

/// Returns the current version of every deployment of a decision module
/// whose latest approval is in force, in deployment id order.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn serving(conn: &mut PgConnection) -> Result<Vec<Serving>, sqlx::Error> {
    type Row = (String, i32, Vec<u8>, String, String, Vec<Vec<u8>>, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT current.deployment_id::text, current.version, current.artefact_hash, \
         artefact.declared_id, current.settings::text, latest.template_hashes, \
         (SELECT coalesce(max(lifecycle_id), 0) FROM artefact_lifecycle) \
         FROM (SELECT DISTINCT ON (deployment_id) deployment_id, version, artefact_hash, settings, \
               withdrawn FROM deployment ORDER BY deployment_id, version DESC) current \
         JOIN artefact ON artefact.content_hash = current.artefact_hash AND artefact.kind = 'cds' \
         JOIN LATERAL (SELECT state, template_hashes FROM approval \
                       WHERE approval.artefact_hash = current.artefact_hash \
                       ORDER BY approval_id DESC LIMIT 1) latest ON latest.state = 'approved' \
         WHERE NOT current.withdrawn \
         ORDER BY current.deployment_id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut found = Vec::with_capacity(rows.len());
    for (deployment_id, version, artefact_hash, declared_id, settings, hashes, latest_move) in rows
    {
        let templates: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT content FROM template WHERE content_hash = ANY($1) ORDER BY content_hash",
        )
        .bind(&hashes)
        .fetch_all(&mut *conn)
        .await?;
        found.push(Serving {
            deployment_id,
            version,
            artefact_hash,
            declared_id,
            settings,
            templates,
            template_hashes: hashes,
            latest_move,
        });
    }
    Ok(found)
}

/// One stored decision module, the first upload under its identifier.
#[derive(Debug)]
pub struct Module {
    /// Its complete identifier.
    pub declared_id: String,
    /// Its canonical bytes.
    pub canonical: Vec<u8>,
    /// Its `authentication` as RFC 8785 JSON, `None` when it carries none.
    pub authentication: Option<Vec<u8>>,
    /// The state its latest `set_lifecycle_state` move set, `None` before
    /// any.
    pub moved: Option<String>,
}

/// A row of [`modules`]: the identifier, the canonical bytes, the
/// `authentication` and the latest move.
type ModuleRow = (String, Vec<u8>, Option<Vec<u8>>, Option<String>);

/// Returns every stored decision module, the first upload of each
/// identifier, with its latest lifecycle move, in identifier order.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn modules(conn: &mut PgConnection) -> Result<Vec<Module>, sqlx::Error> {
    let rows: Vec<ModuleRow> = sqlx::query_as(
        "SELECT DISTINCT ON (declared_id) declared_id, canonical, authentication, \
         (SELECT state FROM artefact_lifecycle \
          WHERE artefact_lifecycle.artefact_hash = artefact.content_hash \
          ORDER BY lifecycle_id DESC LIMIT 1) \
         FROM artefact WHERE kind = 'cds' ORDER BY declared_id, uploaded_at",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(declared_id, canonical, authentication, moved)| Module {
            declared_id,
            canonical,
            authentication,
            moved,
        })
        .collect())
}

/// Returns the canonical bytes of every stored Task Planning definition,
/// which a decision module's `plan_activation` names.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn definitions(conn: &mut PgConnection) -> Result<Vec<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT canonical FROM artefact WHERE kind = 'tp' ORDER BY uploaded_at")
        .fetch_all(&mut *conn)
        .await
}

/// One feedback item to record for a card.
#[derive(Debug)]
pub struct NewFeedback<'a> {
    /// The card it answers.
    pub card_uuid: Uuid,
    /// `accepted` or `overridden`.
    pub outcome: &'a str,
    /// The suggestions accepted, none for an override.
    pub accepted: &'a [Uuid],
    /// The override reason's code system and code, when one was chosen.
    pub override_reason: Option<(&'a str, &'a str)>,
    /// When the user acted, as RFC 3339 in UTC.
    pub outcome_timestamp: &'a str,
}

/// Records `item` inside `tx`.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn feedback(tx: &mut PgConnection, item: &NewFeedback<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO hook_feedback (card_uuid, outcome, accepted_suggestions, override_system, \
         override_code, outcome_at) VALUES ($1, $2, $3, $4, $5, $6::timestamptz)",
    )
    .bind(item.card_uuid)
    .bind(item.outcome)
    .bind(item.accepted)
    .bind(item.override_reason.map(|(system, _)| system))
    .bind(item.override_reason.map(|(_, code)| code))
    .bind(item.outcome_timestamp)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Offers an accepted suggestion's action on a clinician's worklist.
///
/// The action `action` of the suggestion `suggestion_uuid` of the card
/// `card_uuid` is offered to `cdr_subject` inside `tx`. Returns whether the
/// offer is new: an action already offered for that suggestion of that card
/// is offered no second time.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn offer(
    tx: &mut PgConnection,
    card_uuid: Uuid,
    suggestion_uuid: Uuid,
    action: &str,
    cdr_subject: &str,
) -> Result<bool, sqlx::Error> {
    let inserted = sqlx::query(
        "INSERT INTO action_offer (offer_id, card_uuid, suggestion_uuid, action_name, cdr_subject) \
         VALUES (gen_random_uuid(), $1, $2, $3, $4) \
         ON CONFLICT (card_uuid, suggestion_uuid, action_name) DO NOTHING",
    )
    .bind(card_uuid)
    .bind(suggestion_uuid)
    .bind(action)
    .bind(cdr_subject)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    Ok(inserted == 1)
}

/// A pending offer of an accepted suggestion's action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The offer's id.
    pub id: Uuid,
    /// The card the suggestion was on.
    pub card_uuid: Uuid,
    /// The accepted suggestion.
    pub suggestion_uuid: Uuid,
    /// The module's action it offers.
    pub action_name: String,
    /// The decision record the card renders, whose `uid` the action's
    /// subject and values are read from.
    pub decision_uid: Uuid,
    /// The module's content hash.
    pub artefact_hash: Vec<u8>,
    /// The subject key the decision record is sealed under, which holds a
    /// patient-compartment caller to the offers over its own EHR.
    pub key_id: Uuid,
}

/// Returns the pending offers on the worklist of `cdr_subject`, oldest
/// first, each over an EHR whose key no erasure removed.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn offers(pool: &PgPool, cdr_subject: &str) -> Result<Vec<Offer>, sqlx::Error> {
    type Row = (Uuid, Uuid, Uuid, String, Uuid, Vec<u8>, Uuid);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT offer.offer_id, offer.card_uuid, offer.suggestion_uuid, offer.action_name, \
         card.decision_uid, card.artefact_hash, record.key_id FROM action_offer offer \
         JOIN hook_card card ON card.card_uuid = offer.card_uuid \
         JOIN history record ON record.instance_id = card.decision_uid \
           AND record.event_kind = 'decision_record' \
         WHERE offer.cdr_subject = $1 AND offer.state = 'pending' \
           AND EXISTS (SELECT 1 FROM subject_key k WHERE k.key_id = record.key_id) \
         ORDER BY offer.offered_at, offer.offer_id",
    )
    .bind(cdr_subject)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, card_uuid, suggestion_uuid, action_name, decision_uid, artefact_hash, key_id)| {
                Offer {
                    id,
                    card_uuid,
                    suggestion_uuid,
                    action_name,
                    decision_uid,
                    artefact_hash,
                    key_id,
                }
            },
        )
        .collect())
}

/// Returns, per decision module, the cards its hook calls issued and how
/// many drew an `accepted` or an `overridden` feedback item.
///
/// The modules are in the order `sort` names, the complete identifier and
/// the content hash after a count (`docs/architecture.md` section 10.5).
/// The counts are computed per module, so no index holds their order.
///
/// # Errors
///
/// Returns the store's error when the read fails.
pub async fn rates(pool: &PgPool, sort: Sort<RateKey>) -> Result<RatePage, sqlx::Error> {
    let direction = page::keyword(sort.direction);
    let lead = match sort.key {
        RateKey::Definition => String::new(),
        RateKey::Cards => format!("3 {direction}, "),
        RateKey::Accepted => format!("4 {direction}, "),
        RateKey::Overridden => format!("5 {direction}, "),
    };
    let rows: Vec<(String, Vec<u8>, i64, i64, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT a.declared_id, a.content_hash, count(DISTINCT c.card_uuid), \
         count(DISTINCT c.card_uuid) FILTER (WHERE f.outcome = 'accepted'), \
         count(DISTINCT c.card_uuid) FILTER (WHERE f.outcome = 'overridden') \
         FROM hook_card c JOIN artefact a ON a.content_hash = c.artefact_hash \
         LEFT JOIN hook_feedback f ON f.card_uuid = c.card_uuid \
         GROUP BY a.declared_id, a.content_hash \
         ORDER BY {lead}a.declared_id {direction}, a.content_hash {direction}",
    )))
    .fetch_all(pool)
    .await?;
    Ok(RatePage {
        artefacts: rows
            .into_iter()
            .map(
                |(definition, hash, cards, accepted, overridden)| ArtefactRate {
                    definition,
                    content_hash: hex::encode(hash),
                    cards,
                    accepted,
                    overridden,
                },
            )
            .collect(),
    })
}
