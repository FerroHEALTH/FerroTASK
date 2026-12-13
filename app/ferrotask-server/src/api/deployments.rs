// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The deployment routes: an approved Task Planning definition bound to
//! what it serves (`docs/architecture.md` sections 8.1, 11.1 and 25.10).
//!
//! A deployment is versioned as ITS-REST versions a `COMPOSITION`: its
//! first version by `POST /deployment`, a new version by `PUT
//! /deployment/{deployment_id}` under `If-Match` naming the latest
//! version, and the latest read by `GET`. Its entity tag names the
//! deployment and its version. The deployment registers on the CDR, acting
//! for the caller, the stored query of every data requirement the
//! definition's context reads through a call, each compiled against the
//! OPTs its approval names, and writes the deployment version with its
//! journal entry through [`crate::deploy::Deployer`]. No specification
//! governs what a deployment of a work plan holds: our own design.

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use ferrotask_engine::change::watch::{WatchSpec, specs};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_store::deployment::{self, DeploymentError, DeploymentId};
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::library;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use ferrotask_cdr::commit::compose::SYSTEM_ID;
use openehr_rm::v1_2::common::generic::revision_history::RevisionHistory;

use crate::api::binding::{self, Created, Prefer, Return, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared};
use crate::deploy::{DeployError, Deployer, Request};

/// A deployment the caller asks for.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deploy {
    /// The loaded work plan definition it binds.
    pub definition: DefinitionId,
    /// What it serves, as a JSON object.
    pub settings: Box<RawValue>,
}

/// A deployment version, as a read and a representation answer it.
#[derive(Debug, Serialize)]
struct Deployed {
    deployment: String,
    version: i32,
    definition: String,
    content_hash: String,
    settings: Box<RawValue>,
}

/// The body of a deployment under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// The watched variables of `plan`'s context, each requirement compiled
/// against the OPTs `template_hashes` names.
async fn watches(
    conn: &mut sqlx::PgConnection,
    plan: &WorkPlan,
    template_hashes: &[[u8; 32]],
) -> Result<Vec<WatchSpec>, ApiError> {
    let served = library::templates(conn, template_hashes)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| {
            ApiError::new(
                proc::NOT_DEPLOYABLE,
                "an OPT the approval names is not stored",
            )
        })?;
    let mut parsed = Vec::with_capacity(served.len());
    for (_, content) in &served {
        let text = std::str::from_utf8(content).map_err(|error| ApiError::store(&error))?;
        parsed.push(openehr_its::opt14::from_xml(text).map_err(|error| ApiError::store(&error))?);
    }
    let templates = Templates::new(parsed)
        .map_err(|error| ApiError::new(proc::NOT_DEPLOYABLE, error.to_string()))?;
    specs(
        plan.context.as_deref().unwrap_or_default(),
        openehr_rm::Generation::V1_2,
        &templates,
        "/context",
    )
    .map_err(|error| ApiError::new(proc::DEFINITION, error.to_string()))
}

/// The deployment `id` at its latest version, with the definition it binds.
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
    let hash = <[u8; 32]>::try_from(current.artefact_hash.as_slice()).map_err(|_not_a_hash| {
        ApiError::new(proc::UNAVAILABLE, "a deployment names no artefact hash")
    })?;
    let stored = library::read(&mut conn, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "a deployment's artefact is not stored"))?;
    let settings =
        RawValue::from_string(current.settings).map_err(|error| ApiError::store(&error))?;
    Ok(Deployed {
        deployment: id.as_str().to_owned(),
        version: current.version,
        definition: stored.declared_id,
        content_hash: hex::encode(hash),
        settings,
    })
}

/// Reads the deployment path's id as the UUID a deployment is named by.
fn deployment_id(text: &str) -> Result<DeploymentId, ApiError> {
    uuid::Uuid::try_parse(text)
        .map(|id| DeploymentId::new(id.to_string()))
        .map_err(|_not_uuid| ApiError::new(proc::REQUEST, "the deployment id is no UUID"))
}

/// Deploys the definition `body` names as a new deployment, or as the
/// version after `preceding` of `existing`.
async fn run(
    api: &Shared,
    principal: &Principal,
    body: Deploy,
    existing: Option<(&DeploymentId, i32)>,
) -> Result<Deployed, ApiError> {
    if serde_json::from_str::<std::collections::BTreeMap<String, &RawValue>>(body.settings.get())
        .is_err()
    {
        return Err(ApiError::new(
            proc::REQUEST,
            "the settings are no JSON object",
        ));
    }
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::by_declared_id(&mut conn, ArtefactKind::Tp, &body.definition.value)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| {
            ApiError::new(
                proc::DEFINITION,
                "no definition is loaded under the identifier",
            )
        })?;
    let hash = stored.content_hash;
    let plan: WorkPlan = serde_json::from_slice(&stored.canonical).map_err(|_not_a_plan| {
        ApiError::new(
            proc::DEFINITION,
            "the definition is no WORK_PLAN; a TASK_DEFINITION is deployed with its plan",
        )
    })?;
    let template_hashes = library::approved_templates(&mut conn, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(proc::NOT_DEPLOYABLE, "the definition is not approved"))?;
    let watches = watches(&mut conn, &plan, &template_hashes).await?;
    drop(conn);
    let stored_queries: Vec<_> = watches
        .iter()
        .flat_map(WatchSpec::requirements)
        .map(|requirement| requirement.stored_query(&hash))
        .collect();
    let deployer = Deployer::new(api.store.clone(), api.lane.clone());
    let written = deployer
        .deploy(
            &principal.cdr,
            &Request {
                deployment: existing,
                artefact_hash: hash,
                template_hashes,
                stored_queries: &stored_queries,
                watches: &watches,
                settings: &body.settings,
                set_by: principal.person.subject(),
            },
        )
        .await
        .map_err(|error| match error {
            DeployError::Unready(unready) => {
                ApiError::new(proc::NOT_DEPLOYABLE, unready.to_string())
            }
            DeployError::Unregistered(unregistered) => {
                ApiError::new(proc::DEFINITION, unregistered.to_string())
            }
            DeployError::Register { source, .. } => ApiError::cdr(&source),
            DeployError::Store(DeploymentError::Stale { .. }) => {
                ApiError::new(proc::STALE, "the deployment changed since it was read")
            }
            DeployError::Store(error) => ApiError::store(&error),
        })?;
    Ok(Deployed {
        deployment: written.deployment.as_str().to_owned(),
        version: written.version,
        definition: body.definition.value,
        content_hash: hex::encode(hash),
        settings: body.settings,
    })
}

/// The answer for `deployed`, `201` for a new deployment and `200` or
/// `204` for a new version.
fn answer(deployed: Deployed, status: StatusCode, prefer: Prefer) -> Response {
    let created = Created {
        location: format!("/deployment/{}", deployed.deployment),
        tag: Some(Tag::new(&deployed.deployment, deployed.version)),
        identifier: Identifier {
            uid: deployed.deployment.clone(),
        },
        representation: deployed,
    };
    if status != StatusCode::CREATED && prefer.answer == Return::Minimal {
        return created.answer_with(StatusCode::NO_CONTENT, prefer);
    }
    created.answer_with(status, prefer)
}

/// `POST /deployment`: deploys the approved work plan the body names as a
/// new deployment.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that does not read or settings that are no
/// JSON object, [`proc::DEFINITION`] for no such definition, one that is no
/// work plan or whose requirements do not compile,
/// [`proc::NOT_DEPLOYABLE`] when it may not be deployed, [`proc::CDR`]
/// when a registration fails, and [`proc::UNAVAILABLE`].
pub async fn deploy(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let body: Deploy = binding::json(&body)?;
    principal.authorise(&body.definition.value, None)?;
    let deployed = run(&api, &principal, body, None).await?;
    Ok(answer(deployed, StatusCode::CREATED, Prefer::of(&headers)))
}

/// `PUT /deployment/{deployment_id}`: a new version of the deployment, after
/// the latest one `If-Match` names.
///
/// # Errors
///
/// As [`deploy`], and [`proc::NOT_FOUND`] for no such deployment,
/// [`proc::IF_MATCH`] without `If-Match` and [`proc::STALE`] for a version
/// that is not the latest.
pub async fn redeploy(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let id = deployment_id(&text)?;
    binding::no_committer(&headers)?;
    let current = latest(&api, &id).await?;
    Tag::new(id.as_str(), current.version).check(&headers)?;
    let body: Deploy = binding::json(&body)?;
    principal.authorise(&current.definition, None)?;
    principal.authorise(&body.definition.value, None)?;
    let deployed = run(&api, &principal, body, Some((&id, current.version))).await?;
    Ok(answer(deployed, StatusCode::OK, Prefer::of(&headers)))
}

/// `GET /deployment/{deployment_id}`: the deployment's latest version.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such deployment and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let id = deployment_id(&text)?;
    let current = latest(&api, &id).await?;
    principal.authorise(&current.definition, None)?;
    let tag = Tag::new(id.as_str(), current.version);
    Ok(binding::read(&current, Some(&tag)))
}

/// `GET /versioned_deployment/{deployment_id}/revision_history`.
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
    let current = latest(&api, &id).await?;
    principal.authorise(&current.definition, None)?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let revisions = deployment::revisions(&mut conn, &id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let items: Vec<serde_json::Value> = revisions
        .iter()
        .map(|revision| {
            let (code, change) = if revision.version == 1 {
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
            .map_err(|error| ApiError::store(&error))?;
    Ok(binding::read(&history, None))
}

impl crate::api::Routes {
    /// The deployment routes: deploy, read, redeploy and the revision
    /// history.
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
                &http::Method::GET,
                "/versioned_deployment/{deployment_id}/revision_history",
                "get_deployment_revision_history",
                revision_history,
            )
    }
}
