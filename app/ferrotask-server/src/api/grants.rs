// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The A2b grant routes on the ITS-REST binding (`docs/architecture.md`
//! sections 10.2 and 11.1).
//!
//! A grant is a record about a decision module, the draft's
//! `AUTOMATION_GRANT` (CDS master03): `POST
//! /definition/{id}/automation_grant` enables one on the approved
//! module, the service assigning its id, approver and time, `GET` lists or
//! reads them, and `DELETE .../automation_grant/{grant}` under `If-Match`
//! withdraws one with its reason in `openehr-audit-details`, keeping the
//! grant and its withdrawal. A grant covers the program the module's
//! approval names and only actions the approved module can produce, and is
//! enabled by a clinical approver who is neither a named author nor the
//! uploader, with the controller's recorded basis (CDS 3.0.0 draft
//! master03, "What authorises an unattended act"); the engine's
//! [`Grant::enable`] holds those checks. A named author is matched to a
//! token subject through the `roles.authors` table. A withdrawal ends the
//! grant at once: every A2b priority an unattended act set under it reverts
//! once it commits (section 10.1). No specification governs the binding:
//! our own design.

use std::collections::{BTreeMap, BTreeSet};

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ferrotask_engine::artefact::{ContentHash, ProgramKey};
use ferrotask_engine::automation::approval::{
    Author, BasisRequest, Grant, GrantRequest, approve as policy,
};
use ferrotask_engine::automation::class::A2bAction;
use ferrotask_store::approval::{self, Enabling, GrantRow, Withdrawal};
use ferrotask_store::artefact::ApprovalState;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::library::{self, StoredArtefact};
use ferrotask_store::page::Window;
use openehr_cds::draft::cds_3_0::module::art9_ground::Art9Ground;
use openehr_cds::draft::cds_3_0::module::art22_ground::Art22Ground;
use serde::{Deserialize, Serialize};

use crate::api::approvals::{holding, policy_refusal, refusal};
use crate::api::binding::{self, Created, Page, Prefer, Tag};
use crate::api::error::{ApiError, proc};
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

/// A grant the caller asks for: the draft's `AUTOMATION_GRANT` without
/// what the service assigns.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enable {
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
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "nothing is loaded under the identifier"))?;
    if stored.state != ApprovalState::Approved {
        return Err(ApiError::new(
            proc::STATE,
            "only an approved artefact is granted",
        ));
    }
    let approved_row = crate::api::approvals::newest(&mut conn, hash)
        .await?
        .ok_or_else(|| ApiError::new(proc::STATE, "only an approved artefact is granted"))?;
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
                proc::UNAVAILABLE,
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
        problems.into_iter().fold(
            ApiError::new(proc::POLICY, refused.to_string()),
            ApiError::detail,
        )
    })?;
    Ok(grant)
}

/// The body of a created grant under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: i64,
}

/// The entity tag of the grant `row`.
fn grant_tag(row: &GrantRow) -> Tag {
    Tag::new(row.id, &row.state)
}

/// `POST /definition/{id}/automation_grant`: enables an A2b grant on the
/// program the module's approval names, with its signed journal entry.
///
/// # Errors
///
/// [`proc::FORBIDDEN`] for a caller who is no clinical approver,
/// [`proc::NOT_FOUND`] for no such module, [`proc::STATE`] for a draft or
/// retired module, [`proc::POLICY`] with every problem of a grant the
/// policy refuses, and [`proc::UNAVAILABLE`].
pub async fn enable(
    api: Shared,
    principal: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    holding(&principal.person, &[Role::ClinicalApprover])?;
    let body: Enable = binding::json(&body)?;
    let hash = module(&api, &id).await?.content_hash;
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
    let row = approval::grants(&mut tx, Some(&hash), Window::ALL)
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .find(|row| row.id == enabled.grant_id)
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the grant did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    Ok(Created {
        location: format!("/definition/{id}/automation_grant/{}", row.id),
        tag: Some(grant_tag(&row)),
        identifier: Identifier { uid: row.id },
        representation: Described::of(row)?,
    }
    .answer(Prefer::of(&headers)))
}

/// The decision module loaded under its complete identifier `id`.
async fn module(api: &Shared, id: &str) -> Result<StoredArtefact, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    library::by_declared_id(&mut conn, Some(ArtefactKind::Cds), id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no module is loaded under the identifier"))
}

/// The grant rows of the module `id`, newest first.
async fn rows(api: &Shared, id: &str, window: Window) -> Result<Vec<GrantRow>, ApiError> {
    let hash = module(api, id).await?.content_hash;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    approval::grants(&mut conn, Some(&hash), window)
        .await
        .map_err(|error| ApiError::store(&error))
}

/// The grant or withdrawal row `grant_id` of the module `id`.
async fn grant(api: &Shared, id: &str, grant_id: i64) -> Result<GrantRow, ApiError> {
    rows(api, id, Window::ALL)
        .await?
        .into_iter()
        .find(|row| row.id == grant_id)
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no grant of the module has the id"))
}

/// The grant id a path names.
fn grant_id(text: &str) -> Result<i64, ApiError> {
    text.parse()
        .map_err(|_not_a_number| ApiError::new(proc::REQUEST, "the grant id is no integer"))
}

/// `DELETE /definition/{id}/automation_grant/{grant}`: withdraws a grant.
///
/// The grant in force is withdrawn under `If-Match` with its signed journal
/// entry, its reason the `openehr-audit-details` description, then every
/// A2b priority an unattended act set under it reverts. The grant and its
/// withdrawal stay.
///
/// # Errors
///
/// [`proc::REQUEST`] for an id that is no integer or no reason,
/// [`proc::IF_MATCH`] and [`proc::STALE`], [`proc::FORBIDDEN`] for a caller
/// who is neither a clinical approver nor an administrator,
/// [`proc::NOT_FOUND`] when no grant in force has the id, and
/// [`proc::UNAVAILABLE`].
pub async fn withdraw(
    api: Shared,
    principal: Principal,
    Path((id, text)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    holding(
        &principal.person,
        &[Role::ClinicalApprover, Role::Administrator],
    )?;
    let grant_id = grant_id(&text)?;
    let reason = binding::audit_description(&headers)?;
    let current = grant(&api, &id, grant_id).await?;
    grant_tag(&current).check(&headers)?;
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
            reason: &reason,
        },
    )
    .await
    .map_err(refusal)?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    api.after_change().await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /definition/{id}/automation_grant`: the module's grant and
/// withdrawal rows, newest first, paged by `offset` and `fetch`.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such module, [`proc::REQUEST`] for paging that
/// does not read, and [`proc::UNAVAILABLE`].
pub async fn list(
    api: Shared,
    _principal: Principal,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let grants = rows(&api, &id, Page::of(query.as_deref())?.window())
        .await?
        .into_iter()
        .map(Described::of)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(binding::read(&grants, None))
}

/// `GET /definition/{id}/automation_grant/{grant}`: one grant or
/// withdrawal row, its id and state in its tag.
///
/// # Errors
///
/// As [`list`], and [`proc::NOT_FOUND`] for no such row.
pub async fn get(
    api: Shared,
    _principal: Principal,
    Path((id, text)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let grant_id = grant_id(&text)?;
    let row = grant(&api, &id, grant_id).await?;
    let tag = grant_tag(&row);
    Ok(binding::read(&Described::of(row)?, Some(&tag)))
}
