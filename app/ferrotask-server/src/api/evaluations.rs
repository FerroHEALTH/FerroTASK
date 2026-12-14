// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation service's routes on the CDS binding (CDS 3.0.0 draft
//! master10, "The evaluation service"; master14, rules C2 to C4;
//! `docs/architecture.md` section 11.1).
//!
//! `POST /evaluation` evaluates a deployed module for the EHR the request's
//! `subject` names under the caller's own CDR access and answers `201` with
//! the result's `Location` when it keeps the result, whatever its status,
//! and `200` with the result alone when it does not; a request the module
//! refuses answers `422` with its `R-` code and keeps nothing. A request
//! that names no module and carries a `context.trigger` evaluates every
//! deployment the trigger binds and answers `200` with one
//! `EVALUATION_ANSWER` per deployment. `GET
//! /evaluation/{uid}` answers the result to a caller who reads its EHR, or
//! its explanation view, and `404` with `R-RESULT-UNKNOWN` for an unknown
//! and an unreadable `uid` alike. `GET /definition/{module_id}/data_requirement`
//! answers each data requirement of a deployed module's import closure with
//! its compiled query and its window at `instant` in `time_zone`.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::response::Response;
use ferrotask_cds::set::LoadedModule;
use ferrotask_engine::cdr::CdrPort;
use http::{HeaderMap, Method, StatusCode};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::data_requirement_readout::DataRequirementReadout;
use openehr_cds::draft::cds_3_0::result::evaluation_answer::EvaluationAnswer;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use serde::Serialize;
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT draft is replaced by its canonical form on the request's JSON"
)]
use serde_json::Value;

use crate::api::binding::{self, Created, Prefer};
use crate::api::error::{ApiError, Code, Terminology, cds};
use crate::api::{Principal, Routes, Shared};
use crate::evaluation::{StoreResults, for_module, matches, trigger_data};
use crate::hooks::terminology::Watched;
use ferrotask_cds::service::{Deployed, Refusal, Service, ServiceError};

/// The identifier body of a created result.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// `POST /evaluation`: `evaluate` (master10) of the `EVALUATION_REQUEST`
/// body for the EHR its `subject` names, requested by the caller whatever
/// the body says (master14).
///
/// # Errors
///
/// `B-REQUEST` for a body that does not read, `B-NOT-FOUND` for an EHR the
/// caller does not read, `422` with the `R-` code of a refused request,
/// `B-FORBIDDEN` for a caller whose grant does not cover the module, and
/// `B-UNAVAILABLE` when the deployed modules or the store cannot be read.
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT composition is replaced by its canonical form on the request's JSON"
)]
pub async fn evaluate(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let mut value: Value = binding::json(&body).map_err(ApiError::in_cds)?;
    crate::api::decisions::flat(
        &principal,
        &headers,
        &mut value,
        "/context/draft_compositions",
    )
    .await?;
    let mut request: EvaluationRequest = serde_json::from_value(value)
        .map_err(|_unread| ApiError::new(cds::REQUEST, "the body is no EVALUATION_REQUEST"))?;
    principal
        .person
        .subject()
        .clone_into(&mut request.requested_by);
    let Some(module) = request.module.clone() else {
        return triggered(&api, &principal, request).await;
    };
    principal
        .authorise(&module.value, Some(request.subject.value()))
        .map_err(ApiError::in_cds)?;
    readable_ehr(&principal, request.subject.value()).await?;
    let service = service(&api, Some(&module.value)).await?;
    let snapshot = api.settings().map_err(ApiError::in_cds)?;
    let terminology = api.terminologies.current(&snapshot);
    let watched = Watched::new(terminology.as_ref());
    let answered = service
        .evaluate(request, &principal.cdr, &watched)
        .await
        .map_err(|error| refused(&error))?;
    if !answered.kept {
        return Ok(binding::read(&answered.result, None));
    }
    let uid = answered.result.uid.value().to_owned();
    Ok(Created {
        location: format!("/evaluation/{uid}"),
        tag: None,
        identifier: Identifier { uid },
        representation: answered.result,
    }
    .answer(Prefer::of(&headers)))
}

/// `evaluate` of a request that names no module (master10, "The
/// evaluation service"): each deployment whose `TRIGGER_BINDING` matches
/// `context.trigger` and the caller's grant covers is evaluated, in
/// deployment order, and the answer is `200` with one `EVALUATION_ANSWER`
/// per deployment, a refused request answered by its `R-` code.
///
/// # Errors
///
/// `B-REQUEST` for a request with no trigger or a context that lacks the
/// data its trigger needs (`Inv_module_or_trigger`, `Inv_trigger_data`),
/// `B-NOT-FOUND` for an EHR the caller does not read, `B-CDR` and
/// `B-UNAVAILABLE`.
async fn triggered(
    api: &Shared,
    principal: &Principal,
    request: EvaluationRequest,
) -> Result<Response, ApiError> {
    let context = request
        .context
        .as_deref()
        .filter(|context| context.trigger.is_some())
        .ok_or_else(|| ApiError::new(cds::REQUEST, "a request names a module or a trigger"))?;
    if !trigger_data(context) {
        return Err(ApiError::new(
            cds::REQUEST,
            "the context lacks the data its trigger needs",
        ));
    }
    let ehr_id = request.subject.value().to_owned();
    readable_ehr(principal, &ehr_id).await?;
    let deployed = api
        .catalog
        .deployed()
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let service = service(api, None).await?;
    let snapshot = api.settings().map_err(ApiError::in_cds)?;
    let terminology = api.terminologies.current(&snapshot);
    let watched = Watched::new(terminology.as_ref());
    let mut answers = Vec::new();
    for deployment in deployed.iter().filter(|deployment| {
        deployment
            .deployment
            .triggers
            .iter()
            .any(|binding| matches(binding, context))
    }) {
        let module = &deployment.module.module().id;
        if principal.authorise(&module.value, Some(&ehr_id)).is_err() {
            continue;
        }
        let asked = for_module(&request, module);
        let answer = match service.evaluate(asked, &principal.cdr, &watched).await {
            Ok(answered) => EvaluationAnswer {
                module: module.clone(),
                result: Some(Box::new(answered.result)),
                refusal: None,
            },
            Err(error) => match error.refusal() {
                Some(refusal) => EvaluationAnswer {
                    module: module.clone(),
                    result: None,
                    refusal: Some(refusal.code().to_owned()),
                },
                None => return Err(refused(&error)),
            },
        };
        answers.push(answer);
    }
    Ok(binding::read(&answers, None))
}

/// Whether `principal` reads the EHR `ehr_id`: `B-NOT-FOUND` otherwise,
/// as for an EHR that does not exist (master14, rule C4).
///
/// # Errors
///
/// `B-NOT-FOUND` for an EHR the caller does not read and `B-CDR` when the
/// CDR does not answer the access check.
pub(crate) async fn readable_ehr(principal: &Principal, ehr_id: &str) -> Result<(), ApiError> {
    if principal
        .cdr
        .reads_ehr(&ferrotask_engine::cdr::EhrId::new(ehr_id))
        .await
        .map_err(|error| ApiError::cdr(&error).in_cds())?
    {
        Ok(())
    } else {
        Err(ApiError::new(cds::NOT_FOUND, "no such EHR is readable"))
    }
}

/// The result `uid` whose EHR the caller reads and whose module the
/// caller's grant covers.
///
/// # Errors
///
/// `404` with `R-RESULT-UNKNOWN` for any other `uid`, `B-CDR` when the CDR
/// does not answer the access check, and `B-UNAVAILABLE`.
pub(crate) async fn readable(
    api: &Shared,
    principal: &Principal,
    uid: &str,
) -> Result<EvaluationResult, ApiError> {
    let service = service(api, None).await?;
    let unknown = || {
        refused::<ferrotask_cdr::error::CdrError, crate::evaluation::StoreError>(
            &ServiceError::Refused(Refusal::ResultUnknown),
        )
    };
    let uid = HierObjectId::new(uid).map_err(|_unread| unknown())?;
    let result = service
        .get_result(&uid, &principal.cdr)
        .await
        .map_err(|error| refused(&error))?;
    principal
        .authorise(&result.module.value, Some(result.subject.value()))
        .map_err(|_refused| unknown())?;
    Ok(result)
}

/// `GET /evaluation/{uid}`: `get_result` (master10), and with
/// `view=explanation` the result's explanation view (master14).
///
/// # Errors
///
/// `B-REQUEST` for another query, `404` with `R-RESULT-UNKNOWN` for a
/// `uid` no result readable by the caller is kept under, `B-CDR` when the
/// CDR does not answer the access check, and `B-UNAVAILABLE`.
pub async fn get_result(
    api: Shared,
    principal: Principal,
    Path(uid): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let explained = match query.as_deref() {
        None | Some("") => false,
        Some("view=explanation") => true,
        Some(_) => {
            return Err(ApiError::new(
                cds::REQUEST,
                "the read takes no query or view=explanation",
            ));
        }
    };
    let result = readable(&api, &principal, &uid).await?;
    if explained {
        return Ok(binding::read(
            &crate::api::records::explanation(result),
            None,
        ));
    }
    Ok(binding::read(&result, None))
}

/// `GET /definition/{module_id}?view=data_requirement&instant=…&time_zone=…`:
/// `data_requirements` (master10) of the deployed module `module_id`, the
/// rest of whose `query` names the instant and the time zone.
///
/// # Errors
///
/// `B-REQUEST` for an `instant` or `time_zone` that does not read,
/// `B-NOT-FOUND` for a module no deployment serves, and `B-UNAVAILABLE`.
pub(crate) async fn data_requirements(
    api: &Shared,
    module_id: &str,
    query: &str,
) -> Result<Response, ApiError> {
    let (instant, zone) = at(Some(query))?;
    let deployed = api
        .catalog
        .deployed()
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let module = deployed
        .iter()
        .find(|deployed| deployed.module.module().id.value == module_id)
        .map(|deployed| Arc::clone(&deployed.module))
        .ok_or_else(|| ApiError::new(cds::NOT_FOUND, "no deployment serves the module"))?;
    let now = instant.to_zoned_datetime(zone);
    let mut readouts = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![module];
    while let Some(module) = stack.pop() {
        if !seen.insert(module.module().id.value.clone()) {
            continue;
        }
        readouts.extend(readout(&module, &now)?);
        stack.extend(module.imports().values().cloned());
    }
    Ok(binding::read(&readouts, None))
}

/// Each data requirement `module` declares, read out at `now`.
fn readout(
    module: &LoadedModule,
    now: &jiff::ZonedDateTime,
) -> Result<Vec<DataRequirementReadout>, ApiError> {
    let written = |at: &jiff::ZonedDateTime| {
        Box::new(Iso8601DateTime {
            value: at.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
        })
    };
    module
        .requirements()
        .iter()
        .map(|requirement| {
            let (window_lower, window_upper) = match requirement.window() {
                Some(window) => {
                    let (lower, upper) = window.bounds(now).map_err(|_out_of_range| {
                        ApiError::new(cds::REQUEST, "a window bound leaves the date-time range")
                    })?;
                    (lower.as_ref().map(written), Some(written(&upper)))
                }
                None => (None, None),
            };
            Ok(DataRequirementReadout {
                module: module.module().id.clone(),
                requirement: requirement.name().to_owned(),
                query: requirement.aql().to_owned(),
                window_lower,
                window_upper,
            })
        })
        .collect()
}

/// The `instant` and `time_zone` of a `data_requirements` query.
fn at(query: Option<&str>) -> Result<(jiff::Timestamp, jiff::tz::TimeZone), ApiError> {
    let bad = |what: &str| ApiError::new(cds::REQUEST, format!("the {what} does not read"));
    let mut instant = None;
    let mut zone = None;
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "instant" => {
                instant = Some(
                    value
                        .parse::<jiff::Timestamp>()
                        .map_err(|_unread| bad("instant"))?,
                );
            }
            "time_zone" => {
                zone = Some(jiff::tz::TimeZone::get(&value).map_err(|_unread| bad("time_zone"))?);
            }
            _ => return Err(bad("query")),
        }
    }
    Ok((
        instant.ok_or_else(|| bad("instant"))?,
        zone.ok_or_else(|| bad("time_zone"))?,
    ))
}

/// The evaluation service over the deployed modules, `only` the one named
/// when given.
pub(crate) async fn service(
    api: &Shared,
    only: Option<&str>,
) -> Result<Service<StoreResults>, ApiError> {
    let deployed = api
        .catalog
        .deployed()
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let mut service = Service::new(
        StoreResults::shared(
            api.store.pool().clone(),
            Arc::clone(&api.lookup),
            Arc::clone(&api.kek),
        ),
        format!("ferrotask {}", env!("CARGO_PKG_VERSION")),
        jiff_tzdb::VERSION,
    );
    for module in deployed
        .iter()
        .filter(|module| only.is_none_or(|id| module.module.module().id.value == id))
    {
        service.serve(
            Arc::clone(&module.module),
            Deployed {
                parameters: module.parameters.clone(),
                data_category: module.deployment.data_category.code_string.clone(),
            },
        );
    }
    Ok(service)
}

/// The refusal that answers a service error: `422` with the request's `R-`
/// code, `404` for an unknown result.
pub(crate) fn refused<C, R>(error: &ServiceError<C, R>) -> ApiError
where
    C: std::error::Error + 'static,
    R: std::error::Error + 'static,
{
    match error {
        ServiceError::Refused(refusal) => {
            let status = match refusal {
                Refusal::ResultUnknown => StatusCode::NOT_FOUND,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            ApiError::new(
                Code::of(Terminology::Cds, refusal.code(), status),
                refusal.to_string(),
            )
        }
        ServiceError::Results(cause) => ApiError::store(cause).in_cds(),
        _ => ApiError::new(cds::CDR, "the CDR did not answer the service's check"),
    }
}

impl Routes {
    /// The evaluation service's routes and the unattended acts and their
    /// contests (CDS 3.0.0 draft master14).
    pub(super) fn evaluations(self) -> Self {
        self.route(&Method::POST, "/evaluation", "evaluate", evaluate)
            .route(&Method::GET, "/evaluation/{uid}", "get_result", get_result)
            .route(
                &Method::GET,
                "/unattended_act",
                "list_unattended_acts",
                crate::api::acts::list,
            )
            .route(
                &Method::GET,
                "/unattended_act/{uid}",
                "get_unattended_act",
                crate::api::acts::get,
            )
            .route(
                &Method::POST,
                "/unattended_act/{uid}/contest",
                "contest",
                crate::api::acts::contest,
            )
            .route(
                &Method::POST,
                "/unattended_act/{uid}/contest/{cid}/review",
                "review_contest",
                crate::api::acts::review,
            )
    }
}

#[cfg(test)]
mod tests {
    use super::at;

    #[test]
    fn the_instant_and_the_time_zone_are_both_read() {
        let (instant, zone) = at(Some(
            "instant=2026-12-11T10:00:00Z&time_zone=Europe/Amsterdam",
        ))
        .unwrap();
        assert_eq!("2026-12-11T10:00:00Z", instant.to_string());
        assert_eq!(Some("Europe/Amsterdam"), zone.iana_name());
        assert!(at(Some("instant=2026-12-11T10:00:00Z")).is_err(), "no zone");
        assert!(at(Some("instant=yesterday&time_zone=UTC")).is_err());
        assert!(at(Some("instant=2026-12-11T10:00:00Z&time_zone=UTC&x=1")).is_err());
    }
}
