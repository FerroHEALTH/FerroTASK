// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision service routes of the CDS binding (CDS 3.0.0 draft
//! master14, rules C5 to C7 and C10; `docs/architecture.md` section 11.1).
//!
//! `POST /decision_trigger` evaluates, for the EHR `openehr-ehr-id` names
//! and under the caller's own
//! CDR access, every deployment whose `TRIGGER_BINDING` matches the
//! `DECISION_TRIGGER` and the caller's grant covers, in deployment order,
//! and answers a `DECISION_TRIGGER_RESULT`: one result per deployment
//! evaluated, one message with its `R-` code per deployment whose request
//! was refused. `GET /decision_service` lists one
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
use http::{HeaderMap, StatusCode};
use openehr_base::containers::NonEmptyVec;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::binding::card_feedback::CardFeedback;
use openehr_cds::draft::cds_3_0::binding::decision_service_descriptor::DecisionServiceDescriptor;
use openehr_cds::draft::cds_3_0::binding::decision_trigger::DecisionTrigger;
use openehr_cds::draft::cds_3_0::binding::decision_trigger_result::DecisionTriggerResult;
use openehr_cds::draft::cds_3_0::result::evaluation_message::EvaluationMessage;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT composition is replaced by its canonical form on the request's JSON"
)]
use serde_json::Value;

use crate::api::error::{ApiError, Code, Terminology, cds};
use crate::api::evaluations::{refused, service};
use crate::api::{Principal, Routes, Shared};
use crate::evaluation::{Unfit, fits, kind_data, matches, record_feedback, request};
use crate::hooks::catalog::describe;
use crate::hooks::terminology::Watched;

/// The time a request is made, with its offset.
fn now() -> Iso8601DateTime {
    Iso8601DateTime {
        value: jiff::Timestamp::now()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string(),
    }
}

/// Replaces each FLAT composition at `pointer` of `body`, one composition
/// or a list of them, by the composition it builds through the template
/// `openehr-template-id` names, fetched through the caller's CDR access; a
/// body without that header is canonical JSON and stays.
///
/// # Errors
///
/// `B-REQUEST` for a header that is no text or a template that builds no
/// Web Template, `R-DRAFT` for a document that builds no composition, and
/// `B-CDR` when the CDR does not serve the template.
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT composition is replaced by its canonical form on the request's JSON"
)]
pub(crate) async fn flat(
    principal: &Principal,
    headers: &HeaderMap,
    body: &mut Value,
    pointer: &str,
) -> Result<(), ApiError> {
    let Some(named) = headers.get("openehr-template-id") else {
        return Ok(());
    };
    let id = named
        .to_str()
        .map_err(|_not_text| ApiError::new(cds::REQUEST, "openehr-template-id is no text"))?;
    let Some(found) = body.pointer_mut(pointer) else {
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

/// `POST /decision_trigger`: evaluates for the EHR `openehr-ehr-id` names
/// every deployment whose binding matches the `DECISION_TRIGGER` body
/// (master14, rule C5).
///
/// # Errors
///
/// `B-REQUEST` for a body that does not read or breaks `Kind_data` and for
/// a missing `openehr-ehr-id`, `B-NOT-FOUND` for an EHR the caller does
/// not read,
/// `R-DRAFT` for a FLAT composition that builds none, `B-CDR` and
/// `B-UNAVAILABLE`.
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT composition is replaced by its canonical form on the request's JSON"
)]
pub async fn trigger(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let subject = crate::api::executions::named_ehr(&headers)
        .map_err(ApiError::in_cds)?
        .ok_or_else(|| ApiError::new(cds::REQUEST, "a trigger names its EHR in openehr-ehr-id"))?;
    let ehr_id = subject.value().to_owned();
    crate::api::evaluations::readable_ehr(&principal, &ehr_id).await?;
    let mut value: Value = crate::api::binding::json(&body).map_err(ApiError::in_cds)?;
    flat(&principal, &headers, &mut value, "/composition").await?;
    let trigger: DecisionTrigger = serde_json::from_value(value)
        .map_err(|_unread| ApiError::new(cds::REQUEST, "the body is no DECISION_TRIGGER"))?;
    if !kind_data(&trigger) {
        return Err(ApiError::new(
            cds::REQUEST,
            "the trigger lacks the data its kind needs",
        ));
    }
    let deployed = api
        .catalog
        .deployed()
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let service = service(&api, None).await?;
    let snapshot = api.settings().map_err(ApiError::in_cds)?;
    let terminology = api.terminologies.current(&snapshot);
    let watched = Watched::new(terminology.as_ref());
    let requested = now();
    let mut answered = DecisionTriggerResult {
        results: None,
        messages: None,
    };
    for deployment in deployed.iter().filter(|deployment| {
        deployment
            .settings
            .triggers
            .iter()
            .any(|binding| matches(binding, &trigger))
    }) {
        let module = &deployment.module.module().id;
        if principal.authorise(&module.value, Some(&ehr_id)).is_err() {
            continue;
        }
        let asked = request(
            &trigger,
            module,
            subject.clone(),
            principal.person.subject(),
            requested.clone(),
        );
        match service.evaluate(asked, &principal.cdr, &watched).await {
            Ok(uid) => {
                let kept = uuid::Uuid::parse_str(uid.value())
                    .map_err(|error| ApiError::store(&error).in_cds())?;
                let result = crate::api::evaluations::kept(&service, kept).await?;
                answered.results.get_or_insert_with(Vec::new).push(result);
            }
            Err(error) => match error.refusal() {
                Some(refusal) => {
                    answered
                        .messages
                        .get_or_insert_with(Vec::new)
                        .push(EvaluationMessage {
                            severity: MessageSeverity::Failure,
                            code: refusal.code().to_owned(),
                            subject: Some(module.value.clone()),
                            detail: None,
                        });
                }
                None => return Err(refused(&error)),
            },
        }
    }
    Ok(crate::api::binding::read(&answered, None))
}

/// The first language tag of `Accept-Language`, its subtags dropped.
fn accepted(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(http::header::ACCEPT_LANGUAGE)?.to_str().ok()?;
    let first = value.split(',').next()?.split(';').next()?.trim();
    let primary = first.split('-').next()?;
    (!primary.is_empty() && primary != "*").then(|| primary.to_ascii_lowercase())
}

/// `GET /decision_service`: one descriptor per deployment that binds a
/// trigger (master14, rules C6 and C10), to a caller whose grant covers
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
            let triggers = NonEmptyVec::try_from(deployment.settings.triggers.clone()).ok()?;
            let described = describe(
                &deployment.module,
                wanted
                    .iter()
                    .chain(&deployment.settings.language)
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
                data_requirements: (!requirements.is_empty()).then_some(requirements),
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
            &http::Method::POST,
            "/decision_trigger",
            "decision_trigger",
            trigger,
        )
        .route(
            &http::Method::GET,
            "/decision_service",
            "list_decision_services",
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
