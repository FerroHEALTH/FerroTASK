// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One evaluation of a deployed decision module for one EHR through the
//! evaluation service (`ferrotask_cds::service`), now, in the deployment's
//! time zone: the CDS Hooks adapter's under the user's exchanged token, as
//! the trigger request of kind `cds_hook` a hook call makes (CDS 3.0.0
//! draft master14, rule C8; `docs/architecture.md` section 11.3), and the
//! re-evaluation's under the service identity (section 10.1). A CDR `404`
//! for the EHR's data is absence (section 9.1).

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;

use ferrotask_cdr::error::CdrError;
use ferrotask_cds::evaluate::Evaluation;
use ferrotask_cds::evaluate::retrieve::{Ehr, ReadError};
use ferrotask_cds::service::{Deployed, NO_EHR, Service, ServiceError};
use ferrotask_cds::set::LoadedModule;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::evaluation_context::EvaluationContext;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_cds::draft::cds_3_0::result::trigger_kind::TriggerKind;

use crate::hooks::answer::Failure;
use crate::hooks::terminology::{Terminologies, Watched};
use crate::settings::snapshot::Snapshot;

/// What one evaluation asks.
pub(crate) struct Ask<'a> {
    /// The module.
    pub(crate) module: &'a Arc<LoadedModule>,
    /// The deployment's parameter values.
    pub(crate) parameters: &'a BTreeMap<String, String>,
    /// The runtime settings the evaluation reads its zone and terminology
    /// server from.
    pub(crate) snapshot: &'a Snapshot,
    /// The EHR, `None` when the patient has none the reader may see.
    pub(crate) ehr: Option<&'a EhrId>,
    /// Who asks.
    pub(crate) requested_by: String,
    /// The CDS Hooks hook and its `hookInstance`, when a hook call asks.
    pub(crate) hook: Option<(&'a str, &'a str)>,
    /// The terminology clients.
    pub(crate) terminologies: &'a Terminologies,
    /// The engine's name and its tz database version.
    pub(crate) engine: (&'a str, &'a str),
}

/// Evaluates `ask` through `cdr`.
///
/// # Errors
///
/// [`Failure::Unconfigured`] without a time zone, [`Failure::Cdr`] for a
/// CDR failure other than the EHR's absence, [`Failure::Terminology`] for
/// a terminology failure, and [`Failure::Engine`] for a refused request or
/// any other failed evaluation.
pub(crate) async fn evaluate<C>(ask: Ask<'_>, cdr: &C) -> Result<Evaluation, Failure>
where
    C: CdrPort<Error = CdrError> + Sync,
{
    let zone_name = ask
        .snapshot
        .groups()
        .locale
        .time_zone
        .clone()
        .ok_or(Failure::Unconfigured("locale.time_zone"))?;
    let zone = jiff::tz::TimeZone::get(&zone_name)
        .map_err(|_unread| Failure::Unconfigured("locale.time_zone"))?;
    let now = Iso8601DateTime {
        value: jiff::Timestamp::now()
            .to_zoned_datetime(zone)
            .strftime("%Y-%m-%dT%H:%M:%S%:z")
            .to_string(),
    };
    let subject = HierObjectId::new(ask.ehr.map_or(NO_EHR, EhrId::as_str))
        .map_err(|_unread| Failure::Engine("the EHR id is no object id".to_owned()))?;
    // NOTE: CDS 3.0.0 draft master14, "The CDS Hooks adapter": a hook call is the request of a `cds_hook` trigger, its hookInstance the request id.
    let request = EvaluationRequest {
        module: Some(ask.module.module().id.clone()),
        subject,
        instant: now.clone(),
        time_zone: zone_name,
        inputs: None,
        parameters: None,
        clinical_use: true,
        requested_by: ask.requested_by.clone(),
        requested_time: now,
        request_id: ask.hook.map(|(_, instance)| instance.to_owned()),
        record: None,
        context: ask.hook.map(|(hook, _)| {
            Box::new(EvaluationContext {
                trigger: Some(TriggerKind::CdsHook),
                template_id: None,
                draft_compositions: None,
                version_uid: None,
                hook: Some(hook.to_owned()),
            })
        }),
    };
    let mut service = Service::new((), ask.engine.0, ask.engine.1);
    service.serve(
        Arc::clone(ask.module),
        Deployed {
            parameters: ask.parameters.clone(),
            data_category: String::new(),
        },
    );
    let prepared = service
        .prepare::<C, Infallible>(request, cdr)
        .await
        .map_err(|error| match error {
            ServiceError::Cdr(source) => Failure::Cdr(Box::new(source)),
            other => Failure::Engine(
                other
                    .refusal()
                    .map_or_else(|| other.to_string(), |refusal| refusal.code().to_owned()),
            ),
        })?;
    let read = match prepared.read(cdr).await {
        Ok(read) => read,
        Err(error) => {
            let Some(status) = error.cdr().map(CdrError::status) else {
                return Err(Failure::Engine(error.to_string()));
            };
            // NOTE: ITS-REST 1.1.0 query_execute_stored: an unknown EHR and an unknown stored query answer the same 404, and only the first is absent inputs.
            let absent = status == Some(http::StatusCode::NOT_FOUND)
                && match ask.ehr {
                    Some(ehr) => !cdr
                        .reads_ehr(ehr)
                        .await
                        .map_err(|error| Failure::Cdr(Box::new(error)))?,
                    None => true,
                };
            match error.into_cdr() {
                _ if absent => Ehr::default(),
                Some(source) => return Err(Failure::Cdr(Box::new(source))),
                None => return Err(Failure::Engine("the EHR was not read".to_owned())),
            }
        }
    };
    let terminology = ask.terminologies.current(ask.snapshot);
    let watched = Watched::new(terminology.as_ref());
    let evaluation = prepared.evaluate(&read, &watched).await;
    if evaluation.result.status == EvaluationStatus::Failed {
        return Err(match watched.failed() {
            Some(outage) => Failure::Terminology { outage },
            None => Failure::Engine("the evaluation failed".to_owned()),
        });
    }
    Ok(evaluation)
}
