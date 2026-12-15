// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The A2b grants, rows of an artefact's approval records
//! (`docs/architecture.md` sections 10.2 and 11.1).
//!
//! A grant is the governance profile's `AUTOMATION_GRANT`: a `POST` of one
//! to `/definition/{id}/approval` enables it on the approved module for the
//! `score` outputs it names, or on the approved work plan definition for
//! the `priority` of the tasks it names ("Grants on plans"), the service
//! assigning its id, approver and time, and a `POST` of a
//! `GRANT_WITHDRAWAL` naming it under `If-Match`
//! withdraws it, keeping the grant and its withdrawal. Each is the row
//! `/definition/{id}/approval/grant-{n}`. A grant covers the program the module's
//! approval names and only actions the approved module can produce, and is
//! enabled by a clinical approver who is neither a named author nor the
//! uploader, with the controller's recorded basis (CDS 3.0.0 draft
//! master03, "What authorises an unattended act"); the engine's
//! [`Grant::enable`] holds those checks. A named author is matched to a
//! token subject through the `roles.authors` table. A withdrawal ends the
//! grant at once (section 10.1). No specification governs the binding: our
//! own design.

use std::collections::{BTreeMap, BTreeSet};

use axum::http::HeaderMap;
use axum::response::Response;
use ferrotask_engine::artefact::{ContentHash, ProgramKey};
use ferrotask_engine::automation::approval::{
    Author, BasisRequest, Grant, GrantRequest, approve as policy,
};
use ferrotask_engine::automation::class::A2bAction;
use ferrotask_engine::automation::load::{Handling, LoadReport};
use ferrotask_engine::governance::{Art9Ground, Art22Ground};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::approval::{self, Enabling, GrantRow, Withdrawal};
use ferrotask_store::artefact::ApprovalState;
use ferrotask_store::library::{self, StoredArtefact};
use ferrotask_store::page::Window;
use ferrotask_store::timing;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde::{Deserialize, Serialize};

use crate::api::approvals::{holding, policy_refusal, refusal};
use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared};
use crate::settings::rights::Role;

/// The controller's basis a grant records (section 10.2).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Basis {
    /// The GDPR Art 22(2) ground (profile, `ART22_GROUND`).
    pub art22: Option<Art22Ground>,
    /// The GDPR Art 9(2) ground (profile, `ART9_GROUND`).
    pub art9: Option<Art9Ground>,
    /// The reference to the suitable measures.
    pub measures_reference: Option<String>,
    /// The reference to the controller's Art 35 assessment.
    pub assessment_reference: Option<String>,
}

/// A grant the caller asks for: the profile's `AUTOMATION_GRANT` without
/// what the service assigns.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enable {
    /// On a module, the outputs granted, each of class `score`.
    #[serde(default)]
    pub outputs: Vec<String>,
    /// On a work plan definition, the plan items whose patient-derived
    /// priority is granted.
    #[serde(default)]
    pub tasks: Vec<String>,
    /// Why it is granted.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
    /// The controller's recorded basis.
    #[serde(default)]
    pub basis: Basis,
}

/// A withdrawal the caller asks for: the grant it ends and why.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Withdraw {
    /// The grant's row, `grant-{n}`.
    pub grant: String,
    /// Why it is withdrawn.
    pub reason: String,
}

/// The prefix of a grant row's uid among an artefact's approval rows.
pub(crate) const ROW: &str = "grant-";

/// The grant id the row uid `text` names, `None` for another row.
pub(crate) fn row_id(text: &str) -> Option<i64> {
    text.strip_prefix(ROW)?.parse().ok()
}

/// A grant row as the API describes it.
#[derive(Debug, Serialize)]
pub(crate) struct Described {
    #[serde(rename = "_type")]
    kind: &'static str,
    uid: String,
    #[serde(skip)]
    pub(crate) at_micros: i64,
    artefact: String,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    withdraws: Option<String>,
    outputs: Vec<String>,
    tasks: Vec<String>,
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
            kind: if row.withdraws.is_some() {
                "GRANT_WITHDRAWAL"
            } else {
                "AUTOMATION_GRANT"
            },
            uid: format!("{ROW}{}", row.id),
            at_micros: row.at_micros,
            artefact: hex::encode(row.artefact),
            state: row.state,
            withdraws: row.withdraws.map(|grant| format!("{ROW}{grant}")),
            outputs: row.outputs,
            tasks: row.tasks,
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
    let (actions, patient_priorities) = match stored.kind {
        ArtefactKind::Cds => (BTreeSet::from([A2bAction::Score]), BTreeSet::new()),
        ArtefactKind::Tp => (
            BTreeSet::from([A2bAction::Priority]),
            patient_priorities(&mut conn, &stored.canonical, &body.tasks).await?,
        ),
    };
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
    if stored.kind == ArtefactKind::Cds {
        score_outputs(&body.outputs, &approved.report)?;
    }
    let table = &settings.groups().roles.authors;
    let subject = principal.person.subject();
    let request = GrantRequest {
        key: ProgramKey {
            artefact: ContentHash::of(&stored.canonical),
            templates: served
                .iter()
                .map(|(id, content)| (id.clone(), ContentHash::of(content)))
                .collect(),
        },
        actions,
        tasks: body.tasks.iter().cloned().collect(),
        patient_priorities,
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
            art22: body.basis.art22,
            art9: body.basis.art9,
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

/// The tasks among `tasks` the work plan definition `canonical` gives a
/// patient-derived priority, its own or its task definition's.
async fn patient_priorities(
    conn: &mut sqlx::PgConnection,
    canonical: &[u8],
    tasks: &[String],
) -> Result<BTreeSet<String>, ApiError> {
    let ProcDefinition::WorkPlan(plan) =
        serde_json::from_slice(canonical).map_err(|error| ApiError::store(&error))?
    else {
        return Err(ApiError::new(
            proc::REQUEST,
            "an automation grant names the tasks of a work plan definition, not a task definition",
        ));
    };
    let definitions = timing::task_definitions(conn, &[&plan])
        .await
        .map_err(|error| ApiError::store(&error))?;
    let grantable = ferrotask_engine::priority::grantable(&plan, &definitions);
    Ok(tasks
        .iter()
        .filter(|task| grantable.contains(task.as_str()))
        .cloned()
        .collect())
}

/// Refuses `outputs` unless it names at least one output and each is a
/// `score` output of the approved program `report` describes (profile,
/// `Inv_outputs_class`).
fn score_outputs(outputs: &[String], report: &LoadReport) -> Result<(), ApiError> {
    let grantable = |output: &String| {
        report.outputs.iter().any(|reported| {
            &reported.id == output && reported.handling == Handling::Grantable(A2bAction::Score)
        })
    };
    if outputs.is_empty() || !outputs.iter().all(grantable) {
        return Err(ApiError::new(
            proc::POLICY,
            "a grant names one or more score outputs of the approved module",
        ));
    }
    Ok(())
}

/// The body of a created grant under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// The entity tag of the grant `row`.
fn grant_tag(row: &GrantRow) -> Tag {
    Tag::new(format!("{ROW}{}", row.id), &row.state)
}

/// The answer of the grant row `row` of the artefact `id`, `201` with its
/// `Location` among the approval rows.
fn created(id: &str, row: GrantRow, headers: &HeaderMap) -> Result<Response, ApiError> {
    let tag = grant_tag(&row);
    let described = Described::of(row)?;
    Ok(Created {
        location: format!("/definition/{id}/approval/{}", described.uid),
        tag: Some(tag),
        identifier: Identifier {
            uid: described.uid.clone(),
        },
        representation: described,
    }
    .answer(Prefer::of(headers)))
}

/// A `POST` of an `AUTOMATION_GRANT` to the approval rows of the artefact
/// `stored` under `id`: enables an A2b grant on the program its approval
/// names, for the outputs of a module or the task priorities of a work
/// plan definition the body names, with its signed journal entry.
///
/// # Errors
///
/// [`proc::FORBIDDEN`] for a caller who is no clinical approver,
/// [`proc::REQUEST`] for a task definition or a body that names outputs
/// of a work plan definition, [`proc::STATE`] for a draft or retired
/// artefact, [`proc::POLICY`] with every problem of a grant the policy
/// refuses, an output that is no `score` output of the module or a task
/// whose priority is not patient-derived, and [`proc::UNAVAILABLE`].
pub(crate) async fn enable(
    api: &Shared,
    principal: &Principal,
    (id, stored): (&str, &StoredArtefact),
    body: &Enable,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    holding(&principal.person, &[Role::ClinicalApprover])?;
    if stored.kind == ArtefactKind::Tp && !body.outputs.is_empty() {
        return Err(ApiError::new(
            proc::REQUEST,
            "an automation grant on a work plan definition names tasks, not outputs",
        ));
    }
    let hash = stored.content_hash;
    let grant = checked(api, principal, body, &hash).await?;
    let basis = grant.basis();
    let actions: Vec<String> = grant
        .actions()
        .iter()
        .map(|action| action.name().to_owned())
        .collect();
    let tasks: Vec<String> = grant.tasks().iter().cloned().collect();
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
            actions: &actions,
            tasks: &tasks,
            outputs: &body.outputs,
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
    let row = grant_row(&mut tx, &hash, enabled.grant_id).await?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    created(id, row, headers)
}

/// The grant or withdrawal row `grant_id` of the artefact `hash`.
async fn grant_row(
    conn: &mut sqlx::PgConnection,
    hash: &[u8; 32],
    grant_id: i64,
) -> Result<GrantRow, ApiError> {
    approval::grants(conn, Some(hash), Window::ALL)
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .find(|row| row.id == grant_id)
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no grant of the artefact has the id"))
}

/// A `POST` of a `GRANT_WITHDRAWAL` to the approval rows of the artefact
/// `stored` under `id`: withdraws the grant the body names, in force at
/// the tag `If-Match` names, with its signed journal entry. The grant and
/// its withdrawal stay.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that names no grant row or no reason,
/// [`proc::IF_MATCH`] and [`proc::STALE`], [`proc::FORBIDDEN`] for a caller
/// who is neither a clinical approver nor an administrator,
/// [`proc::NOT_FOUND`] when no grant in force has the id, and
/// [`proc::UNAVAILABLE`].
pub(crate) async fn withdraw(
    api: &Shared,
    principal: &Principal,
    (id, stored): (&str, &StoredArtefact),
    body: &Withdraw,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    holding(
        &principal.person,
        &[Role::ClinicalApprover, Role::Administrator],
    )?;
    let grant_id = row_id(&body.grant)
        .ok_or_else(|| ApiError::new(proc::REQUEST, "the withdrawal names no grant row"))?;
    if body.reason.trim().is_empty() {
        return Err(ApiError::new(
            proc::REQUEST,
            "a withdrawal records why it is taken",
        ));
    }
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let current = grant_row(&mut tx, &stored.content_hash, grant_id).await?;
    grant_tag(&current).check(headers)?;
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
    let withdrawn = approval::grants(&mut tx, Some(&stored.content_hash), Window::new(0, 1))
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the withdrawal did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    created(id, withdrawn, headers)
}

/// Every grant and withdrawal row of the artefact `hash`, newest first.
///
/// # Errors
///
/// [`proc::UNAVAILABLE`] when they cannot be read.
pub(crate) async fn rows(api: &Shared, hash: &[u8; 32]) -> Result<Vec<Described>, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    approval::grants(&mut conn, Some(hash), Window::ALL)
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .map(Described::of)
        .collect()
}

/// The grant or withdrawal row `grant_id` of the artefact `hash`, its id
/// and state in its tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such row and [`proc::UNAVAILABLE`].
pub(crate) async fn row(
    api: &Shared,
    hash: &[u8; 32],
    grant_id: i64,
) -> Result<Response, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let row = grant_row(&mut conn, hash, grant_id).await?;
    let tag = grant_tag(&row);
    Ok(binding::read(&Described::of(row)?, Some(&tag)))
}
