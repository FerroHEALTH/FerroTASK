// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The deployment routes: an approved decision module or work plan bound
//! for use, as the governance profile's `DEPLOYMENT` (`docs/architecture.md`
//! sections 8.1, 11.1 and 25.10).
//!
//! A deployment is versioned as ITS-REST versions a `COMPOSITION`: its
//! first version by `POST /deployment`, a new version by `PUT
//! /deployment/{deployment_id}` under `If-Match` naming the latest
//! version, and the latest read by `GET`. Its entity tag names the
//! deployment and its version. The body is the `DEPLOYMENT` itself, and
//! [`Deployer::deploy_definition`] registers on the CDR, acting for the
//! caller, the stored query of every data requirement the definition runs,
//! then writes the version with its journal entry. `DELETE` of the latest
//! `version_uid` withdraws the deployment by a further version.

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::governance::Deployment;
use ferrotask_operator_api::artefact::NotStarted;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::deployment::{self, DeploymentError, DeploymentId};
use ferrotask_store::library;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use serde::Serialize;

use ferrotask_cdr::commit::compose::SYSTEM_ID;
use openehr_rm::v1_2::common::generic::revision_history::RevisionHistory;

use crate::api::approvals::{family, loaded};
use crate::api::binding::{self, Created, Prefer, Return, Tag};
use crate::api::definitions::not_started;
use crate::api::error::{ApiError, Terminology, cds, proc};
use crate::api::{Principal, Shared};
use crate::deploy::{Definition, DefinitionError, DeployError, Deployer};
use crate::smart::table::Family;

/// A deployment version, as a read and a representation answer it, with
/// the parts of its work plan the server does not start by itself.
#[derive(Debug, Serialize)]
struct Deployed {
    uid: String,
    version: i32,
    content_hash: String,
    deployment: Deployment,
    not_started: Vec<NotStarted>,
    #[serde(skip)]
    withdrawn: bool,
}

/// The body of a deployment under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// The deployment `id` at its latest version.
async fn latest(api: &Shared, id: &DeploymentId) -> Result<Deployed, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let current = deployment::current(&mut conn, id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no such deployment"))?;
    let mut deployment: Deployment =
        serde_json::from_str(&current.settings).map_err(|error| ApiError::store(&error))?;
    deployment.deployed_by = Some(current.set_by);
    deployment.deployed_time = Some(Iso8601DateTime {
        value: current.set_at,
    });
    let artefact = <[u8; 32]>::try_from(current.artefact_hash.as_slice())
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::read(&mut conn, &artefact)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the deployed definition is not stored"))?;
    Ok(Deployed {
        uid: id.as_str().to_owned(),
        version: current.version,
        content_hash: hex::encode(&current.artefact_hash),
        deployment,
        not_started: not_started(&stored)?,
        withdrawn: current.withdrawn,
    })
}

/// The text of the refusal of a change to a withdrawn deployment.
const WITHDRAWN: &str = "the deployment is withdrawn";

/// `refused` in the terminology of a deployment of an artefact of `kind`:
/// a module's deployment answers the CDS binding's codes (the FerroHEALTH
/// governance profile, "Routes and codes").
fn in_terminology(refused: ApiError, kind: Option<ArtefactKind>) -> ApiError {
    match kind {
        Some(ArtefactKind::Cds) => refused.in_cds(),
        Some(ArtefactKind::Tp) | None => refused,
    }
}

/// Reads the path's `version_uid`, `<deployment_id>::ferrotask::<version>`,
/// as the deployment and the version it names.
fn version_uid(text: &str) -> Result<(DeploymentId, i32), ApiError> {
    let unread = || {
        ApiError::new(
            proc::REQUEST,
            "the path names no version_uid of a deployment",
        )
    };
    let mut parts = text.split("::");
    let (Some(id), Some(system), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(unread());
    };
    if system != SYSTEM_ID {
        return Err(unread());
    }
    let version: i32 = version.parse().map_err(|_not_a_number| unread())?;
    Ok((deployment_id(id)?, version))
}

/// Reads the deployment path's id as the UUID a deployment is named by.
fn deployment_id(text: &str) -> Result<DeploymentId, ApiError> {
    uuid::Uuid::try_parse(text)
        .map(|id| DeploymentId::new(id.to_string()))
        .map_err(|_not_uuid| ApiError::new(proc::REQUEST, "the deployment id is no UUID"))
}

/// Refuses `principal` unless its grant covers the route on `definition`
/// in the family of its `kind`.
fn authorised(
    principal: &Principal,
    definition: &str,
    kind: Option<ArtefactKind>,
) -> Result<(), ApiError> {
    // NOTE: no specification governs this: our own design; a definition none is loaded under is checked as a work plan and then answers P-DEFINITION.
    principal.authorise_as(kind.map_or(Family::Plan, family), definition)
}

/// The deployment `id` at its latest version and the kind of the definition
/// it deploys, once `principal`'s grant covers the route on that definition
/// in its kind's family.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such deployment, the forbidden code of the
/// definition's family when the grant does not cover it, and
/// [`proc::UNAVAILABLE`].
async fn addressed(
    api: &Shared,
    principal: &Principal,
    id: &DeploymentId,
) -> Result<(Deployed, ArtefactKind), ApiError> {
    let current = latest(api, id).await?;
    let kind = loaded(api, &current.deployment.definition)
        .await?
        .map(|stored| stored.kind)
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no such deployment"))?;
    // NOTE: FerroHEALTH governance profile, "Routes and codes": a module's deployment is reached under its module- scope, a work plan's under plan-.
    principal.authorise_as(family(kind), &current.deployment.definition)?;
    Ok((current, kind))
}

/// Deploys the definition `body` names, of `kind`, as a new deployment, or
/// as the version after `preceding` of `existing`, and reads the version
/// written.
async fn run(
    api: &Shared,
    principal: &Principal,
    (body, kind): (&Deployment, Option<ArtefactKind>),
    existing: Option<(&DeploymentId, i32)>,
) -> Result<Deployed, ApiError> {
    let deployer = Deployer::new(api.store.clone(), std::sync::Arc::clone(&api.lane));
    let (written, _hash) = deployer
        .deploy_definition(
            &principal.cdr,
            &api.artefact_trust,
            &Definition {
                deployment: body,
                existing,
                set_by: principal.person.subject(),
            },
        )
        .await
        .map_err(|error| refusal(error, kind))?;
    latest(api, &written.deployment)
        .await
        .map_err(|error| in_terminology(error, kind))
}

/// The refusal that answers a failed deployment of an artefact of `kind`,
/// in the terminology of its kind.
fn refusal(error: DefinitionError<CdrError>, kind: Option<ArtefactKind>) -> ApiError {
    let module = kind == Some(ArtefactKind::Cds);
    // NOTE: no specification governs this: our own design; the CDS binding has no code for a definition that does not load, so a module's answers B-NOT-FOUND or B-STATE.
    let (unloaded, unreadable) = if module {
        (cds::NOT_FOUND, cds::STATE)
    } else {
        (proc::DEFINITION, proc::DEFINITION)
    };
    let refused = match error {
        DefinitionError::NotLoaded => {
            ApiError::new(unloaded, "no definition is loaded under the identifier")
        }
        // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-DEFINITION answers a definition not in a lifecycle state the operation admits.
        DefinitionError::Lifecycle => ApiError::new(
            proc::DEFINITION,
            "the work plan is neither published nor a release candidate",
        ),
        DefinitionError::NotApproved => {
            ApiError::new(proc::NOT_DEPLOYABLE, "the definition is not approved")
        }
        DefinitionError::Unstored => ApiError::new(
            proc::NOT_DEPLOYABLE,
            "an OPT the approval names is not stored",
        ),
        DefinitionError::Definition(why) => ApiError::new(unreadable, why),
        // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-PARAMETER answers a parameter that is missing, unknown or ill-typed, as a creation would meet it.
        DefinitionError::Parameter(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        DefinitionError::Refused(refusals) => ApiError::checks(
            Terminology::Cds,
            "the deployment fails one or more load checks",
            refusals,
        ),
        DefinitionError::Deploy(DeployError::Unready(unready)) => {
            ApiError::new(proc::NOT_DEPLOYABLE, unready.to_string())
        }
        DefinitionError::Deploy(DeployError::Unregistered(unregistered)) => {
            ApiError::new(unreadable, unregistered.to_string())
        }
        DefinitionError::Deploy(DeployError::Register { source, .. }) => ApiError::cdr(&source),
        DefinitionError::Deploy(DeployError::Store(DeploymentError::Stale { .. })) => {
            ApiError::new(proc::STALE, "the deployment changed since it was read")
        }
        DefinitionError::Deploy(DeployError::Store(DeploymentError::Withdrawn(_))) => {
            ApiError::new(proc::STATE, WITHDRAWN)
        }
        DefinitionError::Deploy(DeployError::Store(error)) => ApiError::store(&error),
        DefinitionError::Store(error) => ApiError::store(&*error),
    };
    // NOTE: FerroHEALTH governance profile, "Routes and codes": a module that may not be deployed answers B-NOT-DEPLOYABLE.
    in_terminology(refused, kind)
}

/// The answer for `deployed`, `201` for a new deployment and `200` or
/// `204` for a new version.
fn answer(deployed: Deployed, status: StatusCode, prefer: Prefer) -> Response {
    let created = Created {
        location: format!("/deployment/{}", deployed.uid),
        tag: Some(Tag::new(&deployed.uid, deployed.version)),
        identifier: Identifier {
            uid: deployed.uid.clone(),
        },
        representation: deployed,
    };
    if status != StatusCode::CREATED && prefer.answer == Return::Minimal {
        return created.answer_with(StatusCode::NO_CONTENT, prefer);
    }
    created.answer_with(status, prefer)
}

/// `POST /deployment`: deploys the approved decision module or work plan
/// the body names as a new deployment, under the `module-` scope for a
/// module and the `plan-` scope for a work plan.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that does not read, [`proc::DEFINITION`]
/// for no such definition, a work plan neither `published` nor
/// `release_candidate`, one that does not load or whose requirements do
/// not compile, the CDS load codes for a deployment failing a load check,
/// [`proc::NOT_DEPLOYABLE`] when a work plan may not be deployed,
/// [`proc::CDR`] when a registration fails, and [`proc::UNAVAILABLE`]. A
/// module's deployment answers each refusal after the body reads in the
/// CDS binding's codes, [`cds::NOT_DEPLOYABLE`] among them.
pub async fn deploy(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let body: Deployment = binding::json(&body)?;
    let kind = loaded(&api, &body.definition)
        .await?
        .map(|stored| stored.kind);
    authorised(&principal, &body.definition, kind)?;
    binding::no_committer(&headers).map_err(|error| in_terminology(error, kind))?;
    let deployed = run(&api, &principal, (&body, kind), None).await?;
    Ok(answer(deployed, StatusCode::CREATED, Prefer::of(&headers)))
}

/// `PUT /deployment/{deployment_id}`: a new version of the deployment, after
/// the latest one `If-Match` names.
///
/// # Errors
///
/// As [`deploy`], and [`proc::NOT_FOUND`] for no such deployment,
/// [`proc::IF_MATCH`] without `If-Match`, [`proc::STALE`] for a version
/// that is not the latest and [`proc::STATE`] for a withdrawn deployment,
/// each in the CDS binding's codes for a module's deployment.
pub async fn redeploy(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let id = deployment_id(&text)?;
    let (current, kind) = addressed(&api, &principal, &id).await?;
    let refused = |error: ApiError| in_terminology(error, Some(kind));
    binding::no_committer(&headers).map_err(refused)?;
    Tag::new(id.as_str(), current.version)
        .check(&headers)
        .map_err(refused)?;
    let body: Deployment = binding::json(&body).map_err(refused)?;
    let named = loaded(&api, &body.definition)
        .await
        .map_err(refused)?
        .map(|stored| stored.kind);
    authorised(&principal, &body.definition, named).map_err(refused)?;
    if current.withdrawn {
        return Err(refused(ApiError::new(proc::STATE, WITHDRAWN)));
    }
    let deployed = run(
        &api,
        &principal,
        (&body, Some(kind)),
        Some((&id, current.version)),
    )
    .await?;
    Ok(answer(deployed, StatusCode::OK, Prefer::of(&headers)))
}

/// `GET /deployment/{deployment_id}`: the deployment's latest version.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such deployment, the forbidden code of its
/// definition's family, and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let id = deployment_id(&text)?;
    let (current, _) = addressed(&api, &principal, &id).await?;
    if current.withdrawn {
        // NOTE: ITS-REST 1.1.0 EHR API, "204_deleted": a read of a deleted record answers 204.
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let tag = Tag::new(id.as_str(), current.version);
    Ok(binding::read(&current, Some(&tag)))
}

/// `DELETE /deployment/{version_uid}`: withdraws the deployment at its
/// latest version, which the path names, under `If-Match` with its tag.
///
/// The withdrawal is the deployment's next version, kept in its history;
/// the deployment then serves no evaluation or execution and takes no
/// further version (the FerroHEALTH governance profile, "Deployments").
/// A module's deployment answers the CDS binding's codes.
///
/// # Errors
///
/// [`proc::REQUEST`] for a path that names no `version_uid` or a
/// deployment withdrawn already, [`proc::NOT_FOUND`] for no such
/// deployment, the forbidden code when the grant lacks the `d` permission
/// on its definition, [`proc::IF_MATCH`] without `If-Match`,
/// [`proc::STALE`] for another tag, [`proc::STATE`] with the latest tag
/// as `ETag` when the path names a version that is not the latest, and
/// [`proc::UNAVAILABLE`].
pub async fn withdraw(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (id, named) = version_uid(&text)?;
    let (current, kind) = addressed(&api, &principal, &id).await?;
    let refused = |error: ApiError| in_terminology(error, Some(kind));
    binding::no_committer(&headers).map_err(refused)?;
    // NOTE: ITS-REST 1.1.0 EHR API, "Delete COMPOSITION": a resource deleted already answers 400.
    if current.withdrawn {
        return Err(refused(ApiError::new(proc::REQUEST, WITHDRAWN)));
    }
    let tag = Tag::new(id.as_str(), current.version);
    tag.check(&headers).map_err(refused)?;
    // NOTE: ITS-REST 1.1.0 EHR API, "Delete COMPOSITION": a version_uid that is not the latest answers 409 naming the latest.
    if named != current.version {
        return Err(refused(
            ApiError::new(proc::STATE, "the path names no latest version").tagged(tag.header()),
        ));
    }
    let deployer = Deployer::new(api.store.clone(), std::sync::Arc::clone(&api.lane));
    let written = deployer
        .withdraw(&id, current.version, principal.person.subject())
        .await
        .map_err(|error| match error {
            DeploymentError::Stale { .. } => refused(ApiError::new(
                proc::STALE,
                "the deployment changed since it was read",
            )),
            DeploymentError::Withdrawn(_) => refused(ApiError::new(proc::REQUEST, WITHDRAWN)),
            error => refused(ApiError::store(&error)),
        })?;
    let mut answer = StatusCode::NO_CONTENT.into_response();
    if let Some(value) = Tag::new(id.as_str(), written.version).header() {
        answer.headers_mut().insert(http::header::ETAG, value);
    }
    Ok(answer)
}

/// `GET /deployment/{deployment_id}/history`.
///
/// Every version of the deployment as an ITS-REST `REVISION_HISTORY`, each
/// named by its `version_uid` `<deployment_id>::ferrotask::<version>` (CDS
/// 3.0.0 draft master14; ITS-REST EHR API, "Get versioned composition
/// revision history").
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such deployment and [`proc::UNAVAILABLE`].
#[expect(
    clippy::disallowed_types,
    reason = "the revision history is written as its canonical JSON and read back onto the RM"
)]
pub async fn revision_history(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let id = deployment_id(&text)?;
    let (_, kind) = addressed(&api, &principal, &id).await?;
    let unavailable = |error: &(dyn std::error::Error + 'static)| {
        in_terminology(ApiError::store(error), Some(kind))
    };
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| unavailable(&error))?;
    let revisions = deployment::revisions(&mut conn, &id)
        .await
        .map_err(|error| unavailable(&error))?;
    let items: Vec<serde_json::Value> = revisions
        .iter()
        .map(|revision| {
            let (code, change) = if revision.withdrawn {
                ("523", "deleted")
            } else if revision.version == 1 {
                ("249", "creation")
            } else {
                ("251", "modification")
            };
            serde_json::json!({
                "_type": "REVISION_HISTORY_ITEM",
                "version_id": {"_type": "OBJECT_VERSION_ID", "value": format!("{}::{SYSTEM_ID}::{}", id.as_str(), revision.version)},
                "audits": [{
                    "_type": "AUDIT_DETAILS",
                    "system_id": SYSTEM_ID,
                    "time_committed": {"_type": "DV_DATE_TIME", "value": revision.set_at},
                    "change_type": {"_type": "DV_CODED_TEXT", "value": change, "defining_code": {
                        "_type": "CODE_PHRASE",
                        "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
                        "code_string": code
                    }},
                    "committer": {"_type": "PARTY_IDENTIFIED", "name": revision.set_by}
                }]
            })
        })
        .collect();
    let history: RevisionHistory =
        serde_json::from_value(serde_json::json!({"_type": "REVISION_HISTORY", "items": items}))
            .map_err(|error| unavailable(&error))?;
    Ok(binding::read(&history, None))
}

impl crate::api::Routes {
    /// The deployment routes: deploy, read, redeploy, withdraw and the
    /// revision history.
    pub(super) fn deployments(self) -> Self {
        self.route(&http::Method::POST, "/deployment", "deploy", deploy)
            .route(
                &http::Method::GET,
                "/deployment/{deployment_id}",
                "get_deployment",
                get,
            )
            .route(
                &http::Method::PUT,
                "/deployment/{deployment_id}",
                "redeploy",
                redeploy,
            )
            .route(
                &http::Method::DELETE,
                "/deployment/{deployment_id}",
                "withdraw_deployment",
                withdraw,
            )
            .route(
                &http::Method::GET,
                "/deployment/{deployment_id}/history",
                "get_deployment_history",
                revision_history,
            )
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_cdr::error::CdrError;
    use ferrotask_operator_api::settings::schema::ArtefactKind;
    use ferrotask_store::deployment::Unready;
    use http::StatusCode;

    use ferrotask_store::deployment::{DeploymentError, DeploymentId};

    use super::{refusal, version_uid};
    use crate::deploy::{DefinitionError, DeployError};

    const ID: &str = "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9fe801";

    /// A failed deployment, made fresh for each kind a case checks.
    type Failure = fn() -> DefinitionError<CdrError>;

    #[test]
    fn a_version_uid_names_its_deployment_and_version() {
        let (id, version) = version_uid(&format!("{ID}::ferrotask::3")).unwrap();
        assert_eq!((DeploymentId::new(ID), 3), (id, version));
    }

    #[test]
    fn a_path_that_is_no_version_uid_is_refused() {
        for text in [
            ID.to_owned(),
            format!("{ID}::other::3"),
            format!("{ID}::ferrotask::three"),
            format!("{ID}::ferrotask::3::4"),
            "not-a-uuid::ferrotask::3".to_owned(),
        ] {
            let refused = version_uid(&text).unwrap_err();
            assert_eq!(StatusCode::BAD_REQUEST, refused.status(), "{text}");
            assert_eq!("P-REQUEST", refused.codes()[0].code(), "{text}");
        }
    }

    #[test]
    fn a_redeploy_of_a_withdrawn_module_answers_b_state() {
        assert_eq!(
            ("B-STATE".to_owned(), StatusCode::CONFLICT),
            refused(
                DefinitionError::Deploy(DeployError::Store(DeploymentError::Withdrawn(
                    DeploymentId::new(ID)
                ))),
                ArtefactKind::Cds
            )
        );
    }

    /// The code and status of the refusal of `error` for an artefact of
    /// `kind`.
    fn refused(error: DefinitionError<CdrError>, kind: ArtefactKind) -> (String, StatusCode) {
        let refused = refusal(error, Some(kind));
        (refused.codes()[0].code().to_owned(), refused.status())
    }

    // NOTE: FerroHEALTH governance profile, "Routes and codes": a module's deployment answers the CDS binding's codes.
    #[test]
    fn a_module_deployment_answers_the_b_form_of_each_refusal() {
        let cases: [(Failure, &str, &str); 3] = [
            (
                || {
                    DefinitionError::Deploy(DeployError::Store(DeploymentError::Stale {
                        preceding: 1,
                        latest: 2,
                    }))
                },
                "B-STALE",
                "P-STALE",
            ),
            (|| DefinitionError::NotLoaded, "B-NOT-FOUND", "P-DEFINITION"),
            (
                || DefinitionError::Definition(String::from("unread")),
                "B-STATE",
                "P-DEFINITION",
            ),
        ];
        for (error, module, plan) in cases {
            let text = error().to_string();
            assert_eq!(module, refused(error(), ArtefactKind::Cds).0, "{text}");
            assert_eq!(plan, refused(error(), ArtefactKind::Tp).0, "{text}");
        }
    }

    // NOTE: FerroHEALTH governance profile, "Routes and codes": a module with no approval in force may not be deployed.
    #[test]
    fn a_module_with_no_approval_answers_b_not_deployable() {
        assert_eq!(
            ("B-NOT-DEPLOYABLE".to_owned(), StatusCode::CONFLICT),
            refused(DefinitionError::NotApproved, ArtefactKind::Cds)
        );
    }

    #[test]
    fn a_halted_module_answers_b_not_deployable() {
        for unready in [Unready::Halted, Unready::HaltedGlobally] {
            assert_eq!(
                ("B-NOT-DEPLOYABLE".to_owned(), StatusCode::CONFLICT),
                refused(
                    DefinitionError::Deploy(DeployError::Unready(unready)),
                    ArtefactKind::Cds
                ),
                "{unready}"
            );
        }
    }

    // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-DEFINITION answers a definition not in a lifecycle state the operation admits.
    #[test]
    fn a_work_plan_in_a_state_no_execution_runs_in_answers_p_definition() {
        assert_eq!(
            ("P-DEFINITION".to_owned(), StatusCode::CONFLICT),
            refused(DefinitionError::Lifecycle, ArtefactKind::Tp)
        );
    }

    #[test]
    fn a_work_plan_that_may_not_be_deployed_keeps_p_not_deployable() {
        assert_eq!(
            ("P-NOT-DEPLOYABLE".to_owned(), StatusCode::CONFLICT),
            refused(DefinitionError::NotApproved, ArtefactKind::Tp)
        );
        assert_eq!(
            ("P-NOT-DEPLOYABLE".to_owned(), StatusCode::CONFLICT),
            refused(
                DefinitionError::Deploy(DeployError::Unready(Unready::Halted)),
                ArtefactKind::Tp
            )
        );
    }
}
