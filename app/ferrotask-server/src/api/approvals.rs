// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval routes on the ITS-REST binding (`docs/architecture.md`
//! sections 10.2, 10.3, 11.1 and 25.10).
//!
//! An approval is a record about a definition or module:
//! `POST /definition/{id}/approval` approves the draft artefact
//! with the action classes the approver confirms, `POST
//! .../retirement` retires the approved one, and both answer `201` with
//! the row's `Location` under `.../approval/{row}`; `GET .../approval` lists
//! the rows and `GET .../load_report` reads the automation policy's report.
//! The upload takes no class manifest: the approver confirms the class every
//! output of a decision module carries (CDS 3.0.0 draft master03, master09
//! `OUTPUT_DEFINITION.action_class`) and the declared class of every
//! operation a definition calls, and the approval records them. A
//! confirmation that differs from what the artefact carries is refused. The
//! approver holds the clinical approver role and neither uploaded nor
//! authored the artefact. A retirement stops every grant on the artefact.
//! No specification governs the binding: our own design.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::http::HeaderMap;
use axum::response::Response;
use ferrotask_engine::automation::approval::{ApprovalRefused, Confirmation, approve as policy};
use ferrotask_engine::automation::load::{Handling, LoadReport};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::approval::{self, Approval, ApprovalRow};
use ferrotask_store::artefact::{self, ArtefactError, Retirement};
use ferrotask_store::library::{self, StoredArtefact};
use ferrotask_store::page::Window;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use serde::{Deserialize, Serialize};

use crate::api::binding::{self, Created, Page, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared};
use crate::settings::rights::{Person, Role};
use crate::smart::table::Family;

/// The resource family of an artefact of `kind`: `plan-` for a work plan
/// definition, `module-` for a decision module.
pub(crate) const fn family(kind: ArtefactKind) -> Family {
    match kind {
        ArtefactKind::Tp => Family::Plan,
        ArtefactKind::Cds => Family::Module,
    }
}

/// The artefact loaded under its complete identifier `id`, a work plan
/// definition or a decision module, once `principal`'s grant covers the
/// route on it in its kind's family.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such artefact, the forbidden code of its
/// family when the grant does not cover it, and [`proc::UNAVAILABLE`].
pub(crate) async fn artefact(
    api: &Shared,
    principal: &Principal,
    id: &str,
) -> Result<StoredArtefact, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::by_declared_id(&mut conn, None, id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "nothing is loaded under the identifier"))?;
    principal.authorise_as(family(stored.kind), id)?;
    Ok(stored)
}

/// The refusal that answers a failed approval, grant, withdrawal,
/// retirement or lifecycle move.
pub(crate) fn refusal(error: ArtefactError) -> ApiError {
    match error {
        ArtefactError::Unknown => {
            ApiError::new(proc::NOT_FOUND, "nothing is loaded under the identifier")
        }
        ArtefactError::NoGrant => ApiError::new(proc::NOT_FOUND, "no grant in force has the id"),
        refused @ (ArtefactError::NotApproved
        | ArtefactError::Retired
        | ArtefactError::Approved
        | ArtefactError::SelfApproval
        | ArtefactError::LifecycleMoved) => ApiError::new(proc::STATE, refused.to_string()),
        ArtefactError::Journal(error) => ApiError::new(
            proc::UNAVAILABLE,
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
            proc::FORBIDDEN,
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

/// A row the caller posts to an artefact's approval records, by its
/// `_type`.
#[derive(Debug, Deserialize)]
#[serde(tag = "_type")]
enum Posted {
    /// An approval of the draft artefact.
    #[serde(rename = "APPROVAL")]
    Approval(Approve),
    /// An A2b grant on the approved module.
    #[serde(rename = "AUTOMATION_GRANT")]
    Grant(crate::api::grants::Enable),
    /// The withdrawal of a grant in force.
    #[serde(rename = "GRANT_WITHDRAWAL")]
    Withdrawal(crate::api::grants::Withdraw),
}

/// One of an artefact's approval records: an approval or retirement row,
/// or a grant or withdrawal row.
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Record {
    Approval(Described),
    Grant(crate::api::grants::Described),
}

impl Record {
    /// When the row was written, in microseconds since the Unix epoch.
    fn at(&self) -> i64 {
        match self {
            Self::Approval(described) => described.at_micros,
            Self::Grant(described) => described.at_micros,
        }
    }
}

/// An approval row as the API describes it.
#[derive(Debug, Serialize)]
pub(crate) struct Described {
    #[serde(rename = "_type")]
    kind: &'static str,
    uid: String,
    #[serde(skip)]
    at_micros: i64,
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
            kind: "APPROVAL",
            uid: row.id.to_string(),
            at_micros: row.at_micros,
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
                .map(|action| action.name().to_owned())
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
    findings.into_iter().fold(
        ApiError::new(proc::POLICY, refused.to_string()),
        ApiError::detail,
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

/// The body of a created row under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: i64,
}

/// The `201` answer of the approval row `row` of the artefact `id`.
fn created<R: Serialize>(
    id: &str,
    row: &ApprovalRow,
    representation: R,
    headers: &HeaderMap,
) -> Response {
    Created {
        location: format!("/definition/{id}/approval/{}", row.id),
        tag: Some(Tag::new(row.id, &row.state)),
        identifier: Identifier { uid: row.id },
        representation,
    }
    .answer(Prefer::of(headers))
}

/// The newest approval row of the artefact `hash`, read in `conn`, `None`
/// for an artefact with none.
pub(crate) async fn newest(
    conn: &mut sqlx::PgConnection,
    hash: &[u8; 32],
) -> Result<Option<ApprovalRow>, ApiError> {
    Ok(approval::approvals(conn, Some(hash), Window::new(0, 1))
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .next())
}

/// `POST /definition/{id}/approval`: a row of the artefact's approval
/// records, by its `_type`.
///
/// An `APPROVAL` confirms the classes of the draft artefact, an `AUTOMATION_GRANT` enables an A2b grant on the
/// approved module ([`crate::api::grants`]), and a `GRANT_WITHDRAWAL`
/// withdraws one; each is recorded with its signed journal entry.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that is none of the three,
/// [`proc::FORBIDDEN`] for a caller without the row's role,
/// [`proc::NOT_FOUND`] for no such artefact, [`proc::STATE`] for an author,
/// the uploader, or an artefact approved or retired already,
/// [`proc::POLICY`] for a confirmation or grant the policy refuses, the
/// errors of a withdrawal, and [`proc::UNAVAILABLE`].
pub async fn approve(
    api: Shared,
    principal: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let posted: Posted = binding::json(&body)?;
    let stored = artefact(&api, &principal, &id).await?;
    let body = match posted {
        Posted::Approval(body) => body,
        Posted::Grant(body) => {
            return crate::api::grants::enable(&api, &principal, (&id, &stored), &body, &headers)
                .await;
        }
        Posted::Withdrawal(body) => {
            return crate::api::grants::withdraw(&api, &principal, (&id, &stored), &body, &headers)
                .await;
        }
    };
    holding(&principal.person, &[Role::ClinicalApprover])?;
    let hash = stored.content_hash;
    let subject = principal.person.subject();
    if stored.authors.iter().any(|author| author == subject) {
        return Err(ApiError::new(
            proc::STATE,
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
    let signatures = crate::approval::stored_signatures(&confirmation, &settings.groups().systems);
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
            operation_signatures: &signatures,
        },
    )
    .await
    .map_err(refusal)?;
    let row = newest(&mut tx, &hash)
        .await?
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the approval did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    let answer = created(
        &id,
        &row,
        Approved {
            approval: Described::of(row.clone())?,
            report: Report::from(&approved.report),
        },
        &headers,
    );
    Ok(answer)
}

/// `POST /definition/{id}/retirement`: retires the approved
/// artefact with its signed journal entry; the artefact stays readable.
///
/// # Errors
///
/// [`proc::FORBIDDEN`] for a caller who is neither a clinical approver nor
/// an administrator, [`proc::NOT_FOUND`] for no such artefact,
/// [`proc::REQUEST`] with no reason, [`proc::STATE`] for a draft or a
/// retired artefact, and [`proc::UNAVAILABLE`].
pub async fn retire(
    api: Shared,
    principal: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    holding(
        &principal.person,
        &[Role::ClinicalApprover, Role::Administrator],
    )?;
    let body: Retire = binding::json(&body)?;
    if body.reason.trim().is_empty() {
        return Err(ApiError::new(
            proc::REQUEST,
            "a retirement records why it is taken",
        ));
    }
    let hash = artefact(&api, &principal, &id).await?.content_hash;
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
    let row = newest(&mut tx, &hash)
        .await?
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the retirement did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    let described = Described::of(row.clone())?;
    Ok(created(&id, &row, described, &headers))
}

/// `GET /definition/{id}/approval`: the artefact's approval and
/// retirement rows, newest first, paged by `offset` and `fetch`.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such artefact, [`proc::REQUEST`] for paging
/// that does not read, and [`proc::UNAVAILABLE`].
pub async fn list(
    api: Shared,
    principal: Principal,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let hash = artefact(&api, &principal, &id).await?.content_hash;
    let mut records = rows(&api, &hash)
        .await?
        .into_iter()
        .map(|row| Described::of(row).map(Record::Approval))
        .collect::<Result<Vec<_>, _>>()?;
    records.extend(
        crate::api::grants::rows(&api, &hash)
            .await?
            .into_iter()
            .map(Record::Grant),
    );
    records.sort_by_key(|record| std::cmp::Reverse(record.at()));
    Ok(binding::read(&page.apply(records), None))
}

/// The approval rows of the artefact `hash`, newest first.
async fn rows(api: &Shared, hash: &[u8; 32]) -> Result<Vec<ApprovalRow>, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    approval::approvals(&mut conn, Some(hash), Window::ALL)
        .await
        .map_err(|error| ApiError::store(&error))
}

/// `GET /definition/{id}/approval/{row}`: one approval or retirement row,
/// or a grant or withdrawal row `grant-{n}`, its id and state in its tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such artefact or row, [`proc::REQUEST`] for a
/// row id that is no integer and no grant row, and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path((id, row)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let hash = artefact(&api, &principal, &id).await?.content_hash;
    if let Some(grant_id) = crate::api::grants::row_id(&row) {
        return crate::api::grants::row(&api, &hash, grant_id).await;
    }
    let row: i64 = row
        .parse()
        .map_err(|_not_a_number| ApiError::new(proc::REQUEST, "the row id is no integer"))?;
    let found = rows(&api, &hash)
        .await?
        .into_iter()
        .find(|approval| approval.id == row)
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no such approval row"))?;
    let tag = Tag::new(found.id, &found.state);
    Ok(binding::read(&Described::of(found)?, Some(&tag)))
}
