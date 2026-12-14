// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision service routes of the CDS binding (CDS 3.0.0 draft
//! master14, rules C5 to C7; `docs/architecture.md` section 11.1).
//!
//! `GET /deployment`, the decision service's discovery, lists one
//! `DECISION_SERVICE_DESCRIPTOR` per deployment that binds a trigger, to a
//! caller whose grant covers every module, in
//! the language `Accept-Language` names when the module carries it, then
//! the deployment's, then the module's original. `POST
//! /decision_record/{uid}/feedback` records a `CARD_FEEDBACK` in the
//! decision record of the result `uid`, the record the CDS Hooks adapter's feedback joins too. A
//! composition a request carries is in canonical JSON, or FLAT when
//! `openehr-template-id` names its template.

use axum::body::Bytes;
use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use ferrotask_cds::service::DraftTemplate;
use ferrotask_engine::cdr::{CdrPort, TemplateId};
use ferrotask_engine::governance::DecisionServiceDescriptor;
use http::{HeaderMap, StatusCode};
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::card_feedback::CardFeedback;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT composition is replaced by its canonical form on the request's JSON"
)]
use serde_json::Value;

use crate::api::error::{ApiError, Code, Terminology, cds};

use crate::api::{Principal, Routes, Shared};
use crate::evaluation::{Unfit, fits, record_feedback};
use crate::hooks::catalog::describe;

/// The time a request is made, with its offset.
fn now() -> Iso8601DateTime {
    Iso8601DateTime {
        value: jiff::Timestamp::now()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string(),
    }
}

/// The `EVALUATION_REQUEST` of `body`, read once straight to its typed
/// form when no `openehr-template-id` header names a template.
///
/// With the header, each FLAT composition of its
/// `context.draft_compositions`, one composition or a list of them, is
/// replaced by the composition it builds through that template, fetched
/// through the caller's CDR access, before the request is read.
///
/// # Errors
///
/// `B-REQUEST` for a body that is no `EVALUATION_REQUEST`, a header that is
/// no text or a template that builds no Web Template, `R-DRAFT` for a
/// document that builds no composition, and `B-CDR` when the CDR does not
/// serve the template.
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT composition is replaced by its canonical form on the request's JSON"
)]
pub(crate) async fn evaluation_request(
    principal: &Principal,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<EvaluationRequest, ApiError> {
    let Some(named) = headers.get("openehr-template-id") else {
        return crate::api::binding::json(body).map_err(ApiError::in_cds);
    };
    let mut value: Value = crate::api::binding::json(body).map_err(ApiError::in_cds)?;
    flat(principal, named, &mut value).await?;
    serde_json::from_value(value)
        .map_err(|_unread| ApiError::new(cds::REQUEST, "the body is no EVALUATION_REQUEST"))
}

/// Replaces each FLAT composition of `body`'s `context.draft_compositions`
/// by the composition it builds through the template `named`.
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT composition is replaced by its canonical form on the request's JSON"
)]
async fn flat(
    principal: &Principal,
    named: &http::HeaderValue,
    body: &mut Value,
) -> Result<(), ApiError> {
    let id = named
        .to_str()
        .map_err(|_not_text| ApiError::new(cds::REQUEST, "openehr-template-id is no text"))?;
    let Some(found) = body.pointer_mut("/context/draft_compositions") else {
        return Ok(());
    };
    let served = principal
        .cdr
        .template(&TemplateId::Adl14(id.to_owned()))
        .await
        .map_err(|error| ApiError::cdr(&error).in_cds())?;
    let template = DraftTemplate::of(&served).ok_or_else(|| {
        ApiError::new(
            cds::REQUEST,
            "the template openehr-template-id names builds no Web Template",
        )
    })?;
    let documents: Vec<&mut Value> = match found {
        Value::Array(items) => items.iter_mut().collect(),
        single => vec![single],
    };
    let at = now();
    for (position, document) in documents.into_iter().enumerate() {
        let refused = || {
            ApiError::new(
                Code::of(
                    Terminology::Cds,
                    "R-DRAFT",
                    StatusCode::UNPROCESSABLE_ENTITY,
                ),
                format!(
                    "the FLAT composition {} builds no composition of its template",
                    position.saturating_add(1)
                ),
            )
        };
        let Value::Object(fields) = document else {
            return Err(refused());
        };
        let composition = template
            .build(fields, &at.value)
            .map_err(|_unbuilt| refused())?;
        *document = serde_json::to_value(&composition).map_err(|error| ApiError::store(&error))?;
    }
    Ok(())
}

/// The first language tag of `Accept-Language`, its subtags dropped.
fn accepted(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(http::header::ACCEPT_LANGUAGE)?.to_str().ok()?;
    let first = value.split(',').next()?.split(';').next()?.trim();
    let primary = first.split('-').next()?;
    (!primary.is_empty() && primary != "*").then(|| primary.to_ascii_lowercase())
}

/// `GET /deployment`: one descriptor per deployment that binds a
/// trigger (master14, rule C6), to a caller whose grant covers
/// every module.
///
/// # Errors
///
/// `B-UNAVAILABLE` when the deployments cannot be read.
pub async fn decision_service(
    api: Shared,
    _principal: Principal,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let deployed = api
        .catalog
        .deployed()
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let snapshot = api.settings().map_err(ApiError::in_cds)?;
    let wanted = accepted(&headers);
    let descriptors: Vec<DecisionServiceDescriptor> = deployed
        .iter()
        .filter_map(|deployment| {
            if deployment.deployment.triggers.is_empty() {
                return None;
            }
            let triggers = deployment.deployment.triggers.clone();
            let described = describe(
                &deployment.module,
                wanted
                    .iter()
                    .chain(&deployment.deployment.language)
                    .chain(&snapshot.groups().locale.default_language)
                    .map(String::as_str),
            );
            let requirements: Vec<String> = deployment
                .module
                .requirements()
                .iter()
                .map(|requirement| requirement.name().to_owned())
                .collect();
            Some(DecisionServiceDescriptor {
                id: deployment.deployment_id.clone(),
                module: deployment.module.module().id.clone(),
                title: described.title,
                description: described.purpose,
                triggers,
                data_requirements: requirements,
            })
        })
        .collect();
    Ok(crate::api::binding::read(&descriptors, None))
}

/// `POST /decision_record/{uid}/feedback`: the `CARD_FEEDBACK` body
/// recorded in the decision record of the result `uid` (master14, rule
/// C7).
///
/// # Errors
///
/// `404` with `R-RESULT-UNKNOWN` for a result the caller may not read,
/// `B-REQUEST` for a body that does not read or breaks `Override_reason`,
/// `B-CARD` for a card the result did not emit or a suggestion it did not
/// carry, `B-NOT-FOUND` once no deployment serves the module, `B-CDR` and
/// `B-UNAVAILABLE`.
pub async fn feedback(
    api: Shared,
    principal: Principal,
    Path(uid): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let result = crate::api::evaluations::readable(&api, &principal, &uid).await?;
    let feedback: CardFeedback = crate::api::binding::json(&body).map_err(ApiError::in_cds)?;
    let deployed = api
        .catalog
        .deployed()
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let module = deployed
        .iter()
        .find(|deployment| deployment.module.module().id == result.module)
        .ok_or_else(|| ApiError::new(cds::NOT_FOUND, "no deployment serves the module"))?;
    fits(&feedback, &result, &module.module).map_err(|unfit| match unfit {
        Unfit::OverrideReason => ApiError::new(cds::REQUEST, unfit.to_string()),
        Unfit::Card | Unfit::Suggestion => ApiError::new(cds::CARD, unfit.to_string()),
    })?;
    let decision_uid =
        uuid::Uuid::parse_str(result.uid.value()).map_err(|error| ApiError::store(&error))?;
    let store = |error: &(dyn std::error::Error + 'static)| ApiError::store(error).in_cds();
    let mut tx = api.store.pool().begin().await.map_err(|e| store(&e))?;
    let recorded = record_feedback(&mut tx, decision_uid, &feedback, &api.kek)
        .await
        .map_err(|e| store(&e))?;
    if !recorded {
        return Err(ApiError::new(
            cds::NOT_FOUND,
            "the result's decision record is not kept",
        ));
    }
    tx.commit().await.map_err(|e| store(&e))?;
    Ok(StatusCode::CREATED.into_response())
}

impl Routes {
    /// The decision service routes (CDS 3.0.0 draft master14).
    pub(super) fn decisions(self) -> Self {
        self.route(
            &http::Method::GET,
            "/deployment",
            "list_deployments",
            decision_service,
        )
        .route(
            &http::Method::POST,
            "/decision_record/{uid}/feedback",
            "card_feedback",
            feedback,
        )
    }
}
