// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `grants` routes: enable an A2b grant on an approved artefact,
//! withdraw it, and list the grants (`docs/architecture.md` sections 10.2
//! and 11.1).
//!
//! A grant covers the program the artefact's approval names, only actions
//! the approved artefact can produce, and is enabled by a clinical approver
//! who is neither a named author nor the uploader, with the controller's
//! recorded basis (CDS 3.0.0 draft master03, "What authorises an unattended
//! act"); the engine's [`Grant::enable`] holds those checks. A named author
//! is matched to a token subject through the `roles.authors` table. A
//! withdrawal ends the grant at once: every A2b priority an unattended act
//! set under it reverts once it commits (section 10.1). No specification
//! governs the binding: our own design.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ferrotask_engine::artefact::{ContentHash, ProgramKey};
use ferrotask_engine::automation::approval::{
    Author, BasisRequest, Grant, GrantRequest, approve as policy,
};
use ferrotask_engine::automation::class::A2bAction;
use ferrotask_store::approval::{self, Enabling, GrantRow, Withdrawal};
use ferrotask_store::artefact::ApprovalState;
use ferrotask_store::library;
use openehr_cds::draft::cds_3_0::module::art9_ground::Art9Ground;
use openehr_cds::draft::cds_3_0::module::art22_ground::Art22Ground;
use serde::{Deserialize, Serialize};

use crate::api::approvals::{content_hash, holding, policy_refusal, refusal};
use crate::api::problem::{ApiError, Kind};
use crate::api::{Principal, Shared};
use crate::settings::rights::Role;

/// The controller's basis a grant records (section 10.2).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Basis {
    /// The GDPR Art 22(2) ground, as `ART22_GROUND` spells it.
    pub art22: Option<String>,
    /// The GDPR Art 9(2) ground, as `ART9_GROUND` spells it.
    pub art9: Option<String>,
    /// The reference to the suitable measures.
    pub measures_reference: Option<String>,
    /// The reference to the controller's Art 35 assessment.
    pub assessment_reference: Option<String>,
}

/// A grant the caller asks for.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enable {
    /// The approved artefact's content hash, in hexadecimal.
    pub artefact: String,
    /// The A2b actions granted: `score`, `worklist_priority`.
    pub actions: Vec<A2bAction>,
    /// Why it is granted.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
    /// The controller's recorded basis.
    #[serde(default)]
    pub basis: Basis,
}

/// A withdrawal the caller asks for.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Withdraw {
    /// Why it is withdrawn.
    pub reason: String,
}

/// A grant row as the API describes it.
#[derive(Debug, Serialize)]
struct Described {
    id: i64,
    artefact: String,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    withdraws: Option<i64>,
    actions: Vec<String>,
    approver: String,
    at: String,
    reason: String,
    risk_reference: String,
    art22: String,
    art9: String,
    measures_reference: String,
    assessment_reference: String,
    templates: Vec<String>,
}

impl Described {
    fn of(row: GrantRow) -> Result<Self, ApiError> {
        let at = jiff::Timestamp::from_microsecond(row.at_micros)
            .map_err(|error| ApiError::store(&error))?;
        Ok(Self {
            id: row.id,
            artefact: hex::encode(row.artefact),
            state: row.state,
            withdraws: row.withdraws,
            actions: row.actions,
            approver: row.approver,
            at: at.to_string(),
            reason: row.reason,
            risk_reference: row.risk_reference,
            art22: row.art22_ground,
            art9: row.art9_ground,
            measures_reference: row.measures_reference,
            assessment_reference: row.dpia_reference,
            templates: row.templates.iter().map(hex::encode).collect(),
        })
    }
}

/// How the store spells an A2b action.
const fn action_name(action: A2bAction) -> &'static str {
    match action {
        A2bAction::Score => "score",
        A2bAction::WorklistPriority => "worklist_priority",
    }
}

/// The grant `body` asks for on the artefact `hash`, enabled by the
/// engine's checks on its approved program.
async fn checked(
    api: &Shared,
    principal: &Principal,
    body: &Enable,
    hash: &[u8; 32],
) -> Result<Grant, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::read(&mut conn, hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(Kind::NotFound, "no artefact is stored under the hash"))?;
    if stored.state != ApprovalState::Approved {
        return Err(ApiError::new(
            Kind::Refused,
            "only an approved artefact is granted",
        ));
    }
    let approved_row = approval::approvals(&mut conn, Some(hash))
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::new(Kind::Refused, "only an approved artefact is granted"))?;
    let hashes = approved_row
        .templates
        .iter()
        .map(|bytes| <[u8; 32]>::try_from(bytes.as_slice()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ApiError::store(&error))?;
    let served = library::templates(&mut conn, &hashes)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| {
            ApiError::new(
                Kind::StoreUnavailable,
                "the store lacks an OPT the approval names",
            )
        })?;
    drop(conn);
    let classes: BTreeMap<String, String> = serde_json::from_str(&approved_row.action_classes)
        .map_err(|error| ApiError::store(&error))?;
    let decl = crate::approval::declared(stored.kind, &stored.canonical)
        .map_err(|error| ApiError::store(&error))?;
    let settings = api.settings()?;
    let approved = policy(
        &decl,
        &crate::approval::confirmation_of(&decl, &classes),
        &settings.groups().systems,
    )
    .map_err(|e| policy_refusal(&e))?;
    let table = &settings.groups().roles.authors;
    let subject = principal.person.subject();
    let actions: BTreeSet<A2bAction> = body.actions.iter().copied().collect();
    let request = GrantRequest {
        key: ProgramKey {
            artefact: ContentHash::of(&stored.canonical),
            templates: served
                .iter()
                .map(|(id, content)| (id.clone(), ContentHash::of(content)))
                .collect(),
        },
        actions: actions.clone(),
        approver: subject.to_owned(),
        clinical_approver: principal.person.holds(Role::ClinicalApprover),
        authors: stored
            .authors
            .iter()
            .map(|name| Author {
                name: name.clone(),
                identity: table.iter().find(|known| *known == name).cloned(),
            })
            .collect(),
        uploader: stored.uploader.clone(),
        reason: body.reason.clone(),
        risk_reference: body.risk_reference.clone(),
        basis: BasisRequest {
            art22: body.basis.art22.as_deref().map(Art22Ground::from_wire),
            art9: body.basis.art9.as_deref().map(Art9Ground::from_wire),
            measures_reference: body.basis.measures_reference.clone(),
            assessment_reference: body.basis.assessment_reference.clone(),
        },
    };
    let grant = Grant::enable(request, &approved).map_err(|refused| {
        let problems: Vec<String> = refused.problems.iter().map(ToString::to_string).collect();
        ApiError::with(
            Kind::Unprocessable,
            refused.to_string(),
            "refusals",
            problems,
        )
    })?;
    Ok(grant)
}

/// `enable_grant`: enables an A2b grant on the program the artefact's
/// approval names, with its signed journal entry.
///
/// # Errors
///
/// [`Kind::Forbidden`] for a caller who is no clinical approver,
/// [`Kind::NotFound`] for no such artefact, [`Kind::Refused`] for a draft or
/// retired artefact, [`Kind::Unprocessable`] with every problem of a grant
/// the policy refuses, and [`Kind::StoreUnavailable`].
pub async fn enable(
    api: Shared,
    principal: Principal,
    Json(body): Json<Enable>,
) -> Result<Response, ApiError> {
    holding(&principal.person, &[Role::ClinicalApprover])?;
    let hash = content_hash(&body.artefact)?;
    let grant = checked(&api, &principal, &body, &hash).await?;
    let names: Vec<String> = grant
        .actions()
        .iter()
        .map(|action| action_name(*action).to_owned())
        .collect();
    let basis = grant.basis();
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let enabled = approval::enable(
        &mut tx,
        api.lane.signer(),
        api.lane.view(),
        &Enabling {
            artefact: &hash,
            actions: &names,
            approver: grant.approver(),
            reason: &body.reason,
            risk_reference: &body.risk_reference,
            art22_ground: basis.art22.as_str(),
            art9_ground: basis.art9.as_str(),
            measures_reference: &basis.measures_reference,
            dpia_reference: &basis.assessment_reference,
        },
    )
    .await
    .map_err(refusal)?;
    let row = approval::grants(&mut tx, Some(&hash))
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .find(|row| row.id == enabled.grant_id)
        .ok_or_else(|| ApiError::new(Kind::StoreUnavailable, "the grant did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    Ok((StatusCode::CREATED, Json(Described::of(row)?)).into_response())
}

/// `withdraw_grant`: withdraws the grant in force with its signed journal
/// entry, then reverts every A2b priority an unattended act set under it.
///
/// # Errors
///
/// [`Kind::InvalidRequest`] for an id that is no number,
/// [`Kind::Forbidden`] for a caller who is neither a clinical approver nor
/// an administrator, [`Kind::NotFound`] when no grant in force has the id,
/// [`Kind::Unprocessable`] with no reason, and [`Kind::StoreUnavailable`].
pub async fn withdraw(
    api: Shared,
    principal: Principal,
    Path(grant_id): Path<String>,
    Json(body): Json<Withdraw>,
) -> Result<Response, ApiError> {
    holding(
        &principal.person,
        &[Role::ClinicalApprover, Role::Administrator],
    )?;
    let grant_id: i64 = grant_id.parse().map_err(|_not_a_number| {
        ApiError::new(Kind::InvalidRequest, "the grant id is no number")
    })?;
    if body.reason.trim().is_empty() {
        return Err(ApiError::new(
            Kind::Unprocessable,
            "a withdrawal records why it is taken",
        ));
    }
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    approval::withdraw(
        &mut tx,
        api.lane.signer(),
        api.lane.view(),
        &Withdrawal {
            grant_id,
            withdrawer: principal.person.subject(),
            reason: &body.reason,
        },
    )
    .await
    .map_err(refusal)?;
    let row = approval::grants(&mut tx, None)
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .find(|row| row.withdraws == Some(grant_id))
        .ok_or_else(|| ApiError::new(Kind::StoreUnavailable, "the withdrawal did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    api.after_change().await;
    Ok(Json(Described::of(row)?).into_response())
}

/// The grant rows, newest first.
#[derive(Debug, Serialize)]
struct Listed {
    grants: Vec<Described>,
}

/// `list_grants`: every grant and withdrawal row, newest first.
///
/// # Errors
///
/// [`Kind::StoreUnavailable`] when the rows cannot be read.
pub async fn list(api: Shared, _principal: Principal) -> Result<Response, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let grants = approval::grants(&mut conn, None)
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .map(Described::of)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(Listed { grants }).into_response())
}
