// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One evaluation of a deployed decision module for one EHR through a CDR
//! port, now, in the deployment's time zone: the CDS Hooks service's under
//! the user's exchanged token (`docs/architecture.md` section 11.3) and the
//! re-evaluation's under the service identity (section 10.1). A CDR `404`
//! for the EHR's data is absence (section 9.1).

use std::collections::BTreeMap;

use ferrotask_cdr::error::CdrError;
use ferrotask_cds::evaluate::request::admit;
use ferrotask_cds::evaluate::retrieve::{Ehr, ReadError};
use ferrotask_cds::evaluate::{Engine, Evaluation, evaluate_rendering};
use ferrotask_cds::set::LoadedModule;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use uuid::Uuid;

use crate::hooks::answer::Failure;
use crate::hooks::terminology::{Terminologies, Watched};
use crate::settings::snapshot::Snapshot;

/// The EHR id an evaluation is made under when its patient has no EHR the
/// reader may see: every input is then absent, so the result names no
/// patient (section 9.1; FerroTASK's own design).
pub(crate) const NO_EHR: &str = "00000000-0000-0000-0000-000000000000";

/// What one evaluation asks.
pub(crate) struct Ask<'a> {
    /// The module.
    pub(crate) module: &'a LoadedModule,
    /// The deployment's parameter values.
    pub(crate) parameters: &'a BTreeMap<String, String>,
    /// The runtime settings the evaluation reads its zone and terminology
    /// server from.
    pub(crate) snapshot: &'a Snapshot,
    /// The EHR, `None` when the patient has none the reader may see.
    pub(crate) ehr: Option<&'a EhrId>,
    /// Who asks.
    pub(crate) requested_by: String,
    /// The caller's own identifier for the request.
    pub(crate) request_id: Option<String>,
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
    let module = ask.module;
    let zone_name = ask
        .snapshot
        .groups()
        .locale
        .time_zone
        .clone()
        .ok_or(Failure::Unconfigured("locale.time_zone"))?;
    let zone = jiff::tz::TimeZone::get(&zone_name)
        .map_err(|_unread| Failure::Unconfigured("locale.time_zone"))?;
    let now = jiff::Timestamp::now().to_zoned_datetime(zone);
    let instant = Iso8601DateTime {
        value: now.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
    };
    let subject = ask.ehr.map_or(NO_EHR, EhrId::as_str);
    let request = EvaluationRequest {
        module: module.module().id.clone(),
        subject: HierObjectId::new(subject)
            .map_err(|_unread| Failure::Engine("the EHR id is no object id".to_owned()))?,
        requested_time: instant.clone(),
        instant,
        time_zone: zone_name,
        inputs: None,
        parameters: None,
        clinical_use: true,
        requested_by: ask.requested_by,
        request_id: ask.request_id,
        context: None,
    };
    let admitted = admit(module, request, ask.parameters)
        .map_err(|refusal| Failure::Engine(refusal.code().to_owned()))?;
    let read = match ask.ehr {
        None => Ehr::default(),
        Some(ehr) => match Ehr::read(module, ehr, cdr).await {
            Ok(read) => read,
            Err(ReadError::Cdr { source, .. })
                if source.status() == Some(http::StatusCode::NOT_FOUND) =>
            {
                Ehr::default()
            }
            Err(ReadError::Cdr { source, .. }) => return Err(Failure::Cdr(Box::new(source))),
            Err(other) => return Err(Failure::Engine(other.to_string())),
        },
    };
    let terminology = ask.terminologies.current(ask.snapshot);
    let watched = Watched::new(terminology.as_ref());
    // NOTE: docs/architecture.md section 8.4: a decision record's uid is a UUIDv7, which a restore's lost window is read by.
    let engine = Engine {
        uid: Uuid::now_v7(),
        name: ask.engine.0.to_owned(),
        tzdb_version: ask.engine.1.to_owned(),
    };
    let evaluation = evaluate_rendering(module, &admitted, &read, &watched, &engine).await;
    if evaluation.result.status == EvaluationStatus::Failed {
        return Err(match watched.failed() {
            Some(outage) => Failure::Terminology { outage },
            None => Failure::Engine("the evaluation failed".to_owned()),
        });
    }
    Ok(evaluation)
}
