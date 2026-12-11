// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS evaluation service of CDS 3.0.0 draft master10, "The evaluation
//! service", over the draft's example module: `evaluate` reads the EHR
//! through the caller's CDR port and keeps the result, every request
//! refusal of master13 creates no result and reads no data, and
//! `get_result` refuses an unknown `uid` and an unreadable one alike.

#![expect(
    clippy::disallowed_types,
    reason = "the tests build module variants and result rows on their JSON form"
)]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::{LoadedModule, ModuleSet};
use ferrotask_cds::suite::Fixtures;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{Column, EhrId, Query, Rows, VersionUid};
use ferrotask_server::evaluation::{Deployed, Refusal, Results, Service, StoreResults};
use ferrotask_store::history;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_testkit::cdr::{Call, FixtureCdr};
use ferrotask_tp::source::DefinitionSource;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_cds::draft::cds_3_0::result::named_value::NamedValue;
use openehr_cds::draft::cds_3_0::test::test_case::TestCase;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde_json::Value;
use serde_json::value::RawValue;
use uuid::Uuid;

/// The example module of master12.
const EXAMPLE: &str = include_str!("../../../../docs/drafts/cds/examples/cha2ds2_vasc.module.json");

/// The subject's EHR id, synthetic.
const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

/// No Task Planning definition: the example activates no plan.
struct NoPlans;

impl DefinitionSource for NoPlans {
    fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
        None
    }
}

/// The results kept in memory.
#[derive(Default)]
struct Memory(Mutex<BTreeMap<Uuid, (EvaluationResult, String)>>);

impl Memory {
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl Results for Memory {
    type Error = Infallible;

    fn put(
        &self,
        result: &EvaluationResult,
        data_category: &str,
    ) -> impl Future<Output = Result<(), Infallible>> + Send {
        let uid = Uuid::parse_str(result.uid.value()).unwrap();
        self.0
            .lock()
            .unwrap()
            .insert(uid, (result.clone(), data_category.to_owned()));
        ready(Ok(()))
    }

    fn get(
        &self,
        uid: Uuid,
    ) -> impl Future<Output = Result<Option<EvaluationResult>, Infallible>> + Send {
        ready(Ok(self.0.lock().unwrap().get(&uid).map(|(r, _)| r.clone())))
    }
}

fn example() -> Value {
    serde_json::from_str(EXAMPLE).unwrap()
}

/// Loads `module`.
fn load(module: &Value) -> Arc<LoadedModule> {
    let template = |name: &str| {
        std::fs::read(format!(
            "{}/../../crates/ferrotask-cds/tests/fixtures/templates/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    };
    let artefacts = Artefacts::new([
        template("problem_list.opt"),
        template("stroke_risk_score.opt"),
    ])
    .unwrap();
    let context = LoadContext {
        keyring: &Keyring::new(),
        artefacts: &artefacts,
        definitions: &NoPlans,
    };
    let mut set = ModuleSet::new();
    set.load(&serde_json::to_string(module).unwrap(), &context)
        .unwrap()
}

/// The first case of the module's first suite.
fn case(module: &LoadedModule) -> TestCase {
    module.module().test_suites.as_ref().unwrap()[0].cases[0].clone()
}

/// A request for the case's instant, zone and inputs.
fn request(module: &LoadedModule, case: &TestCase) -> EvaluationRequest {
    EvaluationRequest {
        module: module.module().id.clone(),
        subject: HierObjectId::new(EHR).unwrap(),
        instant: case.instant.clone(),
        time_zone: case.time_zone.clone(),
        inputs: case.inputs.clone(),
        parameters: None,
        clinical_use: false,
        requested_by: "clinician-1".to_owned(),
        requested_time: case.instant.clone(),
        request_id: Some("hook-instance-1".to_owned()),
    }
}

/// The CDR holding the case's compositions, every compiled query of the
/// module returning them all.
fn cdr(module: &LoadedModule, case: &TestCase) -> FixtureCdr {
    let ehr = EhrId::new(EHR);
    let mut cdr = FixtureCdr::default();
    let mut rows = Vec::new();
    for composition in case.compositions.iter().flatten() {
        let uid = composition.version_uid.value().to_owned();
        cdr = cdr.with_composition(
            ehr.clone(),
            VersionUid::new(uid.clone()),
            (*composition.content).clone(),
        );
        rows.push(vec![
            RawValue::from_string(serde_json::to_string(&uid).unwrap()).unwrap(),
        ]);
    }
    for requirement in module.requirements() {
        let query: Query = requirement.request(&module.content_hash(), &ehr).query;
        cdr = cdr.with_rows(
            &query,
            Some(&ehr),
            Rows {
                columns: vec![Column {
                    name: "uid".to_owned(),
                    path: Some("/uid/value".to_owned()),
                }],
                rows: rows.clone(),
            },
        );
    }
    cdr
}

fn service(module: &Arc<LoadedModule>) -> Service<Memory> {
    let mut service = Service::new(Memory::default(), "ferrotask test", "2026a");
    service.serve(
        Arc::clone(module),
        Deployed {
            parameters: BTreeMap::new(),
            data_category: "cardiology".to_owned(),
        },
    );
    service
}

#[tokio::test]
async fn evaluate_keeps_the_result_and_get_result_returns_it() {
    let module = load(&example());
    let case = case(&module);
    let cdr = cdr(&module, &case);
    let service = service(&module);
    let uid = service
        .evaluate(request(&module, &case), &cdr, &Fixtures::of(&case))
        .await
        .unwrap();
    let result = service.get_result(&uid, &cdr).await.unwrap();
    assert_eq!(uid, result.uid);
    assert_eq!(EvaluationStatus::Completed, result.status);
    assert_eq!(
        case.expected_status.as_ref(),
        Some(&result.status),
        "the case's own expectation holds through the CDR"
    );
    let output = |name: &str| {
        result
            .outputs
            .iter()
            .flatten()
            .find(|o| o.name == name)
            .and_then(|o| o.value.clone())
    };
    for expected in case.expected_outputs.iter().flatten() {
        assert_eq!(expected.value, output(&expected.name), "{}", expected.name);
    }
    assert!(
        !result.clinical_use,
        "the request's clinical use is recorded"
    );
    assert_eq!(Some("hook-instance-1"), result.request_id.as_deref());
    assert_eq!("clinician-1", result.requested_by);
    assert_eq!("ferrotask test", result.engine);
    assert_eq!("2026a", result.tzdb_version);
    assert_eq!(1, service.results().len());
    assert!(
        cdr.calls()
            .iter()
            .any(|call| matches!(call, Call::Composition(..))),
        "the compositions are read through the caller's port"
    );
}

/// Asserts that `request` is refused with `code`, keeps no result and
/// reads nothing from the CDR.
async fn assert_refused(module: &Arc<LoadedModule>, request: EvaluationRequest, code: &str) {
    let case = case(module);
    let cdr = cdr(module, &case);
    let service = service(module);
    let error = service
        .evaluate(request, &cdr, &Fixtures::of(&case))
        .await
        .unwrap_err();
    assert_eq!(Some(code), error.refusal().map(Refusal::code), "{error}");
    assert_eq!(0, service.results().len(), "{code} creates no result");
    assert!(cdr.calls().is_empty(), "{code} reads no data");
}

#[tokio::test]
async fn each_request_refusal_of_master13_creates_no_result() {
    let module = load(&example());
    let case = case(&module);

    let mut unknown = request(&module, &case);
    unknown.module.value = "org.example::cha2ds2_vasc.v1.0.0".to_owned();
    assert_refused(&module, unknown, "R-MODULE").await;

    let mut no_offset = request(&module, &case);
    no_offset.instant.value = "2026-03-31T10:00:00".to_owned();
    assert_refused(&module, no_offset, "R-INSTANT").await;

    let mut other_offset = request(&module, &case);
    other_offset.instant.value = "2026-03-31T10:00:00+01:00".to_owned();
    assert_refused(&module, other_offset, "R-INSTANT").await;

    let mut zone = request(&module, &case);
    zone.time_zone = "Europe/Atlantis".to_owned();
    assert_refused(&module, zone, "R-ZONE").await;

    let mut input = request(&module, &case);
    input.inputs = Some(vec![NamedValue {
        name: "weight".to_owned(),
        value: "80".to_owned(),
    }]);
    assert_refused(&module, input, "R-INPUT").await;

    let mut mistyped = request(&module, &case);
    mistyped.inputs = Some(vec![NamedValue {
        name: "birth_date".to_owned(),
        value: "80".to_owned(),
    }]);
    assert_refused(&module, mistyped, "R-INPUT").await;

    let mut parameter = request(&module, &case);
    parameter.parameters = Some(vec![NamedValue {
        name: "threshold".to_owned(),
        value: "2".to_owned(),
    }]);
    assert_refused(&module, parameter, "R-PARAMETER").await;

    let mut clinical = request(&module, &case);
    clinical.clinical_use = true;
    assert_refused(&module, clinical, "R-NOT-CLINICAL").await;

    let mut bounded = example();
    bounded["lifecycle"]["effective_period"] = serde_json::json!({
        "_type": "Proper_interval",
        "lower": { "_type": "Iso8601_date", "value": "2027-01-01" },
        "lower_included": true,
        "lower_unbounded": false,
        "upper_included": false,
        "upper_unbounded": true
    });
    let bounded = load(&bounded);
    let early = request(&bounded, &case);
    assert_refused(&bounded, early, "R-EFFECTIVE").await;
}

#[tokio::test]
async fn get_result_refuses_an_unknown_and_an_unreadable_uid_alike() {
    let module = load(&example());
    let case = case(&module);
    let cdr = cdr(&module, &case);
    let service = service(&module);
    let uid = service
        .evaluate(request(&module, &case), &cdr, &Fixtures::of(&case))
        .await
        .unwrap();
    let unknown = HierObjectId::new(Uuid::from_u128(7).to_string()).unwrap();
    let refused = service.get_result(&unknown, &cdr).await.unwrap_err();
    let hidden = cdr.hiding(EhrId::new(EHR));
    let unreadable = service.get_result(&uid, &hidden).await.unwrap_err();
    assert_eq!(
        Some("R-RESULT-UNKNOWN"),
        refused.refusal().map(Refusal::code)
    );
    assert_eq!(
        refused.refusal(),
        unreadable.refusal(),
        "the refusal reveals nothing"
    );
    assert_eq!(refused.to_string(), unreadable.to_string());
}

// NOTE: CDS 3.0.0 draft master10, Messages: a CDR that fails a compiled query gives
// status `failed` with `cdr_failure`.
#[tokio::test]
async fn a_failed_cdr_keeps_a_failed_result_with_cdr_failure() {
    let module = load(&example());
    let case = case(&module);
    let cdr = cdr(&module, &case).failing();
    let service = service(&module);
    let uid = service
        .evaluate(request(&module, &case), &cdr, &Fixtures::of(&case))
        .await
        .unwrap();
    let kept = service
        .results()
        .get(Uuid::parse_str(uid.value()).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(EvaluationStatus::Failed, kept.status);
    assert!(
        kept.messages
            .iter()
            .flatten()
            .any(|message| message.code == "cdr_failure")
    );
    assert!(kept.outputs.is_none(), "nothing is evaluated");
}

// NOTE: CDS 3.0.0 draft master10, The evaluation service: results are kept as long as
// decision records, here as the decision record of their uid, sealed.
#[tokio::test]
async fn the_store_keeps_each_result_as_a_sealed_decision_record() {
    if !crate::settings_e2e::admitted("the_store_keeps_each_result_as_a_sealed_decision_record") {
        return;
    }
    let stores = crate::settings_e2e::stores().await;
    let lookup = LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap();
    let kek = Kek::new("kek-1", &[0x4b; 32]).unwrap();
    let module = load(&example());
    let case = case(&module);
    let cdr = cdr(&module, &case);
    let mut service = Service::new(
        StoreResults::new(stores.application.pool().clone(), lookup, kek),
        "ferrotask test",
        "2026a",
    );
    service.serve(
        Arc::clone(&module),
        Deployed {
            parameters: BTreeMap::new(),
            data_category: "cardiology".to_owned(),
        },
    );
    let uid = service
        .evaluate(request(&module, &case), &cdr, &Fixtures::of(&case))
        .await
        .unwrap();
    let kept = service.get_result(&uid, &cdr).await.unwrap();
    assert_eq!(uid, kept.uid);
    assert_eq!(EvaluationStatus::Completed, kept.status);
    let rows = history::rows(
        stores.application.pool(),
        Uuid::parse_str(uid.value()).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(1, rows.len(), "one decision record");
    assert!(rows[0].key_id.is_some(), "sealed under the subject's key");
    assert!(
        !rows[0].body.windows(EHR.len()).any(|w| w == EHR.as_bytes()),
        "the EHR id is never stored in the clear"
    );
}
