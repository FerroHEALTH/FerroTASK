// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `deployments` route: an approved Task Planning definition bound to
//! what it serves (`docs/architecture.md` sections 8.1, 11.1 and 25.10).
//!
//! The deployment registers on the CDR, acting for the caller, the stored
//! query of every data requirement the definition's context reads through
//! a call, each compiled against the OPTs its approval names, and writes the
//! deployment version with its journal entry through
//! [`crate::deploy::Deployer`]. No specification governs deployment: our own
//! design.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ferrotask_engine::change::watch::{WatchSpec, specs};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_store::deployment::DeploymentId;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::library;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::api::problem::{ApiError, Kind};
use crate::api::{Principal, Shared};
use crate::deploy::{DeployError, Deployer, Request};

/// A deployment the caller asks for.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deploy {
    /// The artefact's content hash, in hexadecimal.
    pub artefact: String,
    /// The deployment it versions; absent makes a new one.
    pub deployment: Option<String>,
    /// What it serves, as a JSON object.
    pub settings: Box<RawValue>,
}

/// The deployment version written.
#[derive(Debug, Serialize)]
struct Deployed {
    deployment: String,
    version: i32,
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
                Kind::NotDeployable,
                "an OPT the approval names is not stored",
            )
        })?;
    let mut parsed = Vec::with_capacity(served.len());
    for (_, content) in &served {
        let text = std::str::from_utf8(content).map_err(|error| ApiError::store(&error))?;
        parsed.push(openehr_its::opt14::from_xml(text).map_err(|error| ApiError::store(&error))?);
    }
    let templates = Templates::new(parsed)
        .map_err(|error| ApiError::new(Kind::NotDeployable, error.to_string()))?;
    specs(
        plan.context.as_deref().unwrap_or_default(),
        openehr_rm::Generation::V1_2,
        &templates,
        "/context",
    )
    .map_err(|error| ApiError::new(Kind::Unprocessable, error.to_string()))
}

/// Deploys the approved Task Planning definition the body names.
///
/// # Errors
///
/// [`Kind::InvalidRequest`] for a hash that is no SHA-256 or settings that
/// are no JSON object, [`Kind::NotFound`] for no such artefact,
/// [`Kind::Unprocessable`] for an artefact that is no work plan or whose
/// requirements do not compile, [`Kind::NotDeployable`] when it may not be
/// deployed, [`Kind::CdrFailed`] when a registration fails, and
/// [`Kind::StoreUnavailable`].
pub async fn deploy(
    api: Shared,
    principal: Principal,
    Json(body): Json<Deploy>,
) -> Result<Response, ApiError> {
    let hash = hex::decode(&body.artefact)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| {
            ApiError::new(
                Kind::InvalidRequest,
                "the artefact is no SHA-256 in hexadecimal",
            )
        })?;
    if serde_json::from_str::<std::collections::BTreeMap<String, &RawValue>>(body.settings.get())
        .is_err()
    {
        return Err(ApiError::new(
            Kind::InvalidRequest,
            "the settings are no JSON object",
        ));
    }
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
    if stored.kind != ArtefactKind::Tp {
        return Err(ApiError::new(
            Kind::Unprocessable,
            "this route deploys a Task Planning work plan",
        ));
    }
    let plan: WorkPlan = serde_json::from_slice(&stored.canonical).map_err(|_not_a_plan| {
        ApiError::new(
            Kind::Unprocessable,
            "the artefact is no WORK_PLAN; a TASK_DEFINITION is deployed with its plan",
        )
    })?;
    let template_hashes = library::approved_templates(&mut conn, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(Kind::NotDeployable, "the artefact is not approved"))?;
    let watches = watches(&mut conn, &plan, &template_hashes).await?;
    drop(conn);
    let stored_queries: Vec<_> = watches
        .iter()
        .flat_map(WatchSpec::requirements)
        .map(|requirement| requirement.stored_query(&hash))
        .collect();
    let deployment = body.deployment.map(DeploymentId::new);
    let deployer = Deployer::new(api.store.clone(), api.lane.clone(), Vec::new());
    let written = deployer
        .deploy(
            &principal.cdr,
            &Request {
                deployment: deployment.as_ref(),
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
                ApiError::new(Kind::NotDeployable, unready.to_string())
            }
            DeployError::Unregistered(unregistered) => {
                ApiError::new(Kind::Unprocessable, unregistered.to_string())
            }
            DeployError::Register { source, .. } | DeployError::Step { source, .. } => {
                ApiError::cdr(&source)
            }
            DeployError::Store(error) => ApiError::store(&error),
        })?;
    Ok((
        StatusCode::CREATED,
        Json(Deployed {
            deployment: written.deployment.as_str().to_owned(),
            version: written.version,
        }),
    )
        .into_response())
}
