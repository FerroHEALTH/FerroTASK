// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `approvals` routes (`docs/architecture.md` sections 10.2, 10.3,
//! 11.1 and 25.10).
//!
//! They approve a draft artefact with the action classes the approver
//! confirms, retire an approved one, and list the approval rows.
//! The upload takes no class manifest: the approver confirms the class every
//! output of a decision module carries (CDS 3.0.0 draft master03, master09
//! `OUTPUT_DEFINITION.action_class`) and the declared class of every
//! operation a definition calls, and the approval records them. A
//! confirmation that differs from what the artefact carries is refused. The
//! approver holds the clinical approver role and neither uploaded nor
//! authored the artefact. A retirement stops every grant on the artefact,
//! so every A2b priority set under one reverts once it commits. No
//! specification governs the binding: our own design.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use ferrotask_engine::automation::approval::{ApprovalRefused, Confirmation, approve as policy};
use ferrotask_engine::automation::load::{Handling, LoadReport};
use ferrotask_store::approval::{self, Approval, ApprovalRow};
use ferrotask_store::artefact::{self, ArtefactError, Retirement};
use ferrotask_store::library;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use serde::{Deserialize, Serialize};

use crate::api::problem::{ApiError, Kind};
use crate::api::{Principal, Shared};
use crate::settings::rights::{Person, Role};

/// Reads a path's content hash, a SHA-256 in hexadecimal.
pub(crate) fn content_hash(text: &str) -> Result<[u8; 32], ApiError> {
    hex::decode(text)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| {
            ApiError::new(
                Kind::InvalidRequest,
                "the content hash is no SHA-256 in hexadecimal",
            )
        })
}

/// The refusal that answers a failed approval, grant, withdrawal,
/// retirement or lifecycle move.
pub(crate) fn refusal(error: ArtefactError) -> ApiError {
    match error {
        ArtefactError::Unknown => {
            ApiError::new(Kind::NotFound, "no artefact is stored under the hash")
        }
        ArtefactError::NoGrant => ApiError::new(Kind::NotFound, "no grant in force has the id"),
        refused @ (ArtefactError::NotApproved
        | ArtefactError::Retired
        | ArtefactError::Approved
        | ArtefactError::SelfApproval
        | ArtefactError::LifecycleMoved) => ApiError::new(Kind::Refused, refused.to_string()),
        ArtefactError::Journal(error) => ApiError::new(
            Kind::Refused,
            format!("the journal refuses the change: {error}"),
        ),
        error => ApiError::store(&error),
    }
}

/// Refuses `person` unless they hold one of `roles`.
pub(crate) fn holding(person: &Person, roles: &[Role]) -> Result<(), ApiError> {
    if roles.iter().any(|role| person.holds(*role)) {
        Ok(())
    } else {
        Err(ApiError::new(
            Kind::Forbidden,
            "the caller holds no role that takes this step",
        ))
    }
}

/// One operation whose declared class the approver confirms.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmedOperation {
    /// `SYSTEM_CALL.service`.
    pub service: String,
    /// `SYSTEM_CALL.operation`.
    pub operation: String,
    /// The class the approver confirms.
    pub class: String,
}

/// An approval the caller asks for.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    /// The class of every output, by output name, as confirmed.
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
    /// The class of every configured operation the artefact calls.
    #[serde(default)]
    pub operations: Vec<ConfirmedOperation>,
    /// Why it is approved.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
}

/// A retirement the caller asks for.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retire {
    /// Why it is retired.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
}

/// An approval row as the API describes it.
#[derive(Debug, Serialize)]
pub(crate) struct Described {
    artefact: String,
    state: String,
    approver: String,
    role: String,
    at: String,
    reason: String,
    risk_reference: String,
    action_classes: BTreeMap<String, String>,
    templates: Vec<String>,
}

impl Described {
    fn of(row: ApprovalRow) -> Result<Self, ApiError> {
        let at = jiff::Timestamp::from_microsecond(row.at_micros)
            .map_err(|error| ApiError::store(&error))?;
        let action_classes =
            serde_json::from_str(&row.action_classes).map_err(|error| ApiError::store(&error))?;
        Ok(Self {
            artefact: hex::encode(row.artefact),
            state: row.state,
            approver: row.approver,
            role: row.role,
            at: at.to_string(),
            reason: row.reason,
            risk_reference: row.risk_reference,
            action_classes,
            templates: row.templates.iter().map(hex::encode).collect(),
        })
    }
}

/// One element of a load report.
#[derive(Debug, Serialize)]
pub(crate) struct Reported {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation: Option<String>,
    handling: &'static str,
}

/// How a report names a handling.
const fn handling(handling: Handling) -> &'static str {
    match handling {
        Handling::Attended => "attended",
        Handling::Manual => "manual",
        Handling::Logistics => "logistics",
        Handling::Proposal => "proposal",
        Handling::Grantable(_) => "grantable",
    }
}

/// A load report as the API answers it: every output and dispatch with how
/// it is handled, and the A2b actions a grant may cover.
#[derive(Debug, Serialize)]
pub(crate) struct Report {
    outputs: Vec<Reported>,
    dispatches: Vec<Reported>,
    a2b: Vec<String>,
}

impl From<&LoadReport> for Report {
    fn from(report: &LoadReport) -> Self {
        Self {
            outputs: report
                .outputs
                .iter()
                .map(|output| Reported {
                    path: output.path.clone(),
                    output: Some(output.id.clone()),
                    class: Some(output.class.as_str().to_owned()),
                    operation: None,
                    handling: handling(output.handling),
                })
                .collect(),
            dispatches: report
                .dispatches
                .iter()
                .map(|dispatch| Reported {
                    path: dispatch.path.clone(),
                    output: None,
                    class: dispatch
                        .operation
                        .as_ref()
                        .map(|(_, _, declared)| declared.class.as_str().to_owned()),
                    operation: dispatch
                        .operation
                        .as_ref()
                        .map(|(service, operation, _)| format!("{service}/{operation}")),
                    handling: handling(dispatch.handling),
                })
                .collect(),
            a2b: report
                .a2b()
                .into_iter()
                .map(|action| action.class().as_str().to_owned())
                .collect(),
        }
    }
}

/// The refusal of a confirmation or a load check the policy makes.
pub(crate) fn policy_refusal(refused: &ApprovalRefused) -> ApiError {
    let findings: Vec<String> = match refused {
        ApprovalRefused::Classes(problems) => problems.iter().map(ToString::to_string).collect(),
        ApprovalRefused::Load(load) => load
            .refusals
            .iter()
            .map(|refusal| format!("{}: {}", refusal.path, refusal.refusal))
            .collect(),
        other => vec![other.to_string()],
    };
    ApiError::with(
        Kind::Unprocessable,
        refused.to_string(),
        "refusals",
        findings,
    )
}

/// The answer of an approval: the row written and the load report under
/// the confirmed classes.
#[derive(Debug, Serialize)]
struct Approved {
    #[serde(flatten)]
    approval: Described,
    report: Report,
}

/// `approve`: confirms the classes of the draft artefact and records them
/// with its signed journal entry.
///
/// # Errors
///
/// [`Kind::Forbidden`] for a caller who is no clinical approver,
/// [`Kind::NotFound`] for no such artefact, [`Kind::Refused`] for an author,
/// the uploader, or an artefact approved or retired already,
/// [`Kind::Unprocessable`] for a confirmation the policy refuses, and
/// [`Kind::StoreUnavailable`].
pub async fn approve(
    api: Shared,
    principal: Principal,
    Path(hash): Path<String>,
    Json(body): Json<Approve>,
) -> Result<Response, ApiError> {
    holding(&principal.person, &[Role::ClinicalApprover])?;
    let hash = content_hash(&hash)?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::read(&mut conn, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(Kind::NotFound, "no artefact is stored under the hash"))?;
    drop(conn);
    let subject = principal.person.subject();
    if stored.authors.iter().any(|author| author == subject) {
        return Err(ApiError::new(
            Kind::Refused,
            "the approver is an author of the artefact",
        ));
    }
    let decl = crate::approval::declared(stored.kind, &stored.canonical)
        .map_err(|error| ApiError::store(&error))?;
    let confirmation = Confirmation {
        outputs: body
            .outputs
            .iter()
            .map(|(name, class)| (name.clone(), ActionClass::from_wire(class)))
            .collect(),
        operations: body
            .operations
            .iter()
            .map(|confirmed| {
                (
                    (confirmed.service.clone(), confirmed.operation.clone()),
                    ActionClass::from_wire(&confirmed.class),
                )
            })
            .collect(),
    };
    let settings = api.settings()?;
    let approved =
        policy(&decl, &confirmation, &settings.groups().systems).map_err(|e| policy_refusal(&e))?;
    let classes = crate::approval::stored_classes(&confirmation);
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    approval::approve(
        &mut tx,
        api.lane.signer(),
        api.lane.view(),
        &Approval {
            artefact: &hash,
            approver: subject,
            role: Role::ClinicalApprover.as_str(),
            reason: &body.reason,
            risk_reference: &body.risk_reference,
            action_classes: &classes,
        },
    )
    .await
    .map_err(refusal)?;
    let row = approval::approvals(&mut tx, Some(&hash))
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::new(Kind::StoreUnavailable, "the approval did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    Ok(Json(Approved {
        approval: Described::of(row)?,
        report: Report::from(&approved.report),
    })
    .into_response())
}

/// `retire`: retires the approved artefact with its signed journal entry,
/// then reverts every A2b priority set under a grant on it.
///
/// # Errors
///
/// [`Kind::Forbidden`] for a caller who is neither a clinical approver nor
/// an administrator, [`Kind::NotFound`] for no such artefact,
/// [`Kind::Refused`] for a draft or a retired artefact, and
/// [`Kind::StoreUnavailable`].
pub async fn retire(
    api: Shared,
    principal: Principal,
    Path(hash): Path<String>,
    Json(body): Json<Retire>,
) -> Result<Response, ApiError> {
    holding(
        &principal.person,
        &[Role::ClinicalApprover, Role::Administrator],
    )?;
    let hash = content_hash(&hash)?;
    if body.reason.trim().is_empty() {
        return Err(ApiError::new(
            Kind::Unprocessable,
            "a retirement records why it is taken",
        ));
    }
    let role = if principal.person.holds(Role::ClinicalApprover) {
        Role::ClinicalApprover
    } else {
        Role::Administrator
    };
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    artefact::retire(
        &mut tx,
        api.lane.signer(),
        api.lane.view(),
        &Retirement {
            artefact: &hash,
            retirer: principal.person.subject(),
            role: role.as_str(),
            reason: &body.reason,
            risk_reference: &body.risk_reference,
        },
    )
    .await
    .map_err(refusal)?;
    let row = approval::approvals(&mut tx, Some(&hash))
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::new(Kind::StoreUnavailable, "the retirement did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    api.after_change().await;
    Ok(Json(Described::of(row)?).into_response())
}

/// The approval rows, newest first.
#[derive(Debug, Serialize)]
struct Listed {
    approvals: Vec<Described>,
}

/// `list_approvals`: every approval and retirement row, newest first.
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
    let rows = approval::approvals(&mut conn, None)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let approvals = rows
        .into_iter()
        .map(Described::of)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(Listed { approvals }).into_response())
}
