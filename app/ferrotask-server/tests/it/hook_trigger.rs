// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A CDS Hooks call and the evaluation request with a `cds_hook` trigger it
//! maps onto give the same result for the same inputs (CDS 3.0.0 draft
//! master14, rule C8).

#![expect(
    clippy::disallowed_types,
    reason = "the two results are compared on their JSON form"
)]

use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cds::service::{Deployed, Results as _, Service};
use ferrotask_server::hooks::catalog::StoreCatalog;
use ferrotask_store::decision;
use ferrotask_store::seal::Kek;
use openehr_cds::draft::cds_3_0::result::evaluation_context::EvaluationContext;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::trigger_kind::TriggerKind;
use serde_json::Value;
use uuid::Uuid;

use crate::evaluation::Memory;
use crate::evaluation_e2e::NoTerminology;
use crate::hooks_e2e::Bed;

/// `result` as JSON, with what names its own evaluation, the `uid` and the
/// UUIDs of the items it emitted, taken out.
fn compared(result: &EvaluationResult) -> Value {
    let mut value = serde_json::to_value(result).unwrap();
    value.as_object_mut().unwrap().remove("uid");
    for list in ["cards", "actions"] {
        for item in value[list].as_array_mut().into_iter().flatten() {
            item.as_object_mut().unwrap().remove("uuid");
        }
    }
    value
}

/// Evaluates the `cds_hook` trigger of the hook call whose `card` the bed
/// kept, over the same EHR at the same instant, and asserts the result is
/// the kept one.
pub(crate) async fn assert_same_as_trigger(
    bed: &Bed,
    cdr: &ItsRestCdr,
    card: &Value,
    instance: &str,
) {
    let pool = bed.stores.application.pool();
    let uuid = Uuid::parse_str(card["uuid"].as_str().unwrap()).unwrap();
    let kept = ferrotask_store::hook::card(pool, uuid)
        .await
        .unwrap()
        .unwrap();
    let kek = Kek::new("kek-a", &[0x4b; 32]).unwrap();
    let body = decision::open(pool, kept.decision_uid, &kek)
        .await
        .unwrap()
        .unwrap();
    let hooked: EvaluationResult = serde_json::from_slice(&body).unwrap();
    let deployed = StoreCatalog::new(bed.stores.application.clone(), bed.keyring.clone())
        .deployed()
        .await
        .unwrap();
    let module = &deployed[0];
    let trigger = EvaluationRequest {
        module: None,
        subject: hooked.subject.clone(),
        instant: hooked.instant.clone(),
        time_zone: hooked.time_zone.clone(),
        inputs: None,
        parameters: None,
        clinical_use: true,
        requested_by: hooked.requested_by.clone(),
        requested_time: hooked.instant.clone(),
        request_id: Some(instance.to_owned()),
        record: None,
        context: Some(Box::new(EvaluationContext {
            trigger: Some(TriggerKind::CdsHook),
            template_id: None,
            draft_compositions: None,
            version_uid: None,
            hook: Some("patient-view".to_owned()),
        })),
    };
    let request = ferrotask_server::evaluation::for_module(&trigger, &module.module.module().id);
    let mut service = Service::new(
        Memory::default(),
        hooked.engine.clone(),
        hooked.tzdb_version.clone(),
    );
    service.serve(
        Arc::clone(&module.module),
        Deployed {
            parameters: module.parameters.clone(),
            data_category: module.deployment.data_category.code_string.clone(),
        },
    );
    let made = service
        .evaluate(request, cdr, &NoTerminology)
        .await
        .unwrap();
    let triggered = service
        .results()
        .get(Uuid::parse_str(made.value()).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(compared(&hooked), compared(&triggered));
}
