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
use ferrotask_cds::service::{Deployed, Refusal, Results, Service};
use ferrotask_cds::set::{LoadedModule, ModuleSet};
use ferrotask_cds::suite::Fixtures;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{Column, EhrId, Query, Rows, VersionUid};
use ferrotask_server::evaluation::StoreResults;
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
pub(crate) struct Memory(Mutex<BTreeMap<Uuid, (EvaluationResult, String)>>);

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
        keyring: &Keyring::default(),
        artefacts: &artefacts,
        definitions: &NoPlans,
    };
    let mut set = ModuleSet::default();
    set.load(&serde_json::to_string(module).unwrap(), &context)
        .unwrap()
}

/// The module's first test case.
fn case(module: &LoadedModule) -> TestCase {
    module.module().test_cases.as_ref().unwrap()[0].clone()
}

/// The example's case that emits no card and no action.
fn quiet(module: &LoadedModule) -> TestCase {
    let case = module.module().test_cases.as_ref().unwrap()[1].clone();
    assert!(case.expected_cards.is_none() && case.expected_actions.is_none());
    case
}

/// A request for the case's instant, zone and inputs.
fn request(module: &LoadedModule, case: &TestCase) -> EvaluationRequest {
    EvaluationRequest {
        module: Some(module.module().id.clone()),
        subject: HierObjectId::new(EHR).unwrap(),
        instant: case.instant.clone(),
        time_zone: case.time_zone.clone(),
        inputs: case.inputs.clone(),
        parameters: None,
        clinical_use: false,
        requested_by: "clinician-1".to_owned(),
        requested_time: case.instant.clone(),
        request_id: Some("hook-instance-1".to_owned()),
        record: None,
        context: None,
    }
}

/// The CDR holding the case's compositions, every compiled query of the
/// module returning them all.
fn cdr(module: &LoadedModule, case: &TestCase) -> FixtureCdr {
    let ehr = EhrId::new(EHR);
    let mut cdr = FixtureCdr::default();
    let mut rows = Vec::new();
    for composition in case.compositions.iter().flatten() {
        let uid = composition.uid.as_ref().unwrap().value().to_owned();
        let mut content = composition.clone();
        content.uid = None;
        cdr = cdr.with_composition(ehr.clone(), VersionUid::new(uid.clone()), content);
        rows.push(vec![
            RawValue::from_string(serde_json::to_string(&uid).unwrap()).unwrap(),
        ]);
    }
    for requirement in module.requirements() {
        let query: Query = requirement
            .request(
                &module.content_hash(),
                &ehr,
                &"2026-03-31T10:00:00+00:00[UTC]"
                    .parse::<jiff::ZonedDateTime>()
                    .unwrap(),
            )
            .unwrap()
            .query;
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
    let answered = service
        .evaluate(request(&module, &case), &cdr, &Fixtures::of(&case))
        .await
        .unwrap();
    assert!(answered.kept, "the result emits a card");
    let uid = answered.result.uid.clone();
    let result = service.get_result(&uid, &cdr).await.unwrap();
    assert_eq!(answered.result, result);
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
    unknown.module.as_mut().unwrap().value = "org.example::cha2ds2_vasc.v1.0.0".to_owned();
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
        value: serde_json::json!(80),
    }]);
    assert_refused(&module, input, "R-INPUT").await;

    let mut mistyped = request(&module, &case);
    mistyped.inputs = Some(vec![NamedValue {
        name: "birth_date".to_owned(),
        value: serde_json::json!(80),
    }]);
    assert_refused(&module, mistyped, "R-INPUT").await;

    let mut parameter = request(&module, &case);
    parameter.parameters = Some(vec![NamedValue {
        name: "threshold".to_owned(),
        value: serde_json::json!(2),
    }]);
    assert_refused(&module, parameter, "R-PARAMETER").await;

    let mut clinical = request(&module, &case);
    clinical.clinical_use = true;
    assert_refused(&module, clinical, "R-NOT-CLINICAL").await;

    let mut bounded = example();
    bounded["lifecycle"]["effective_from"] =
        serde_json::json!({ "_type": "Iso8601_date", "value": "2027-01-01" });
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
        .unwrap()
        .result
        .uid;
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

// NOTE: CDS 3.0.0 draft master10, Kept results and decision records: a result that emits nothing and was not asked for is answered and not kept.
#[tokio::test]
async fn a_result_nobody_asked_to_keep_is_answered_and_not_kept() {
    let module = load(&example());
    let case = quiet(&module);
    let cdr = cdr(&module, &case);
    let service = service(&module);
    let answered = service
        .evaluate(request(&module, &case), &cdr, &Fixtures::of(&case))
        .await
        .unwrap();
    assert!(!answered.kept);
    assert_eq!(EvaluationStatus::Completed, answered.result.status);
    assert_eq!(0, service.results().len(), "nothing is kept");
    let refused = service
        .get_result(&answered.result.uid, &cdr)
        .await
        .unwrap_err();
    assert_eq!(Some(&Refusal::ResultUnknown), refused.refusal());
}

// NOTE: CDS 3.0.0 draft master10, Kept results and decision records: `record` keeps a result that emits nothing.
#[tokio::test]
async fn a_request_that_sets_record_keeps_its_result() {
    let module = load(&example());
    let case = quiet(&module);
    let cdr = cdr(&module, &case);
    let service = service(&module);
    let answered = service
        .evaluate(
            EvaluationRequest {
                record: Some(true),
                ..request(&module, &case)
            },
            &cdr,
            &Fixtures::of(&case),
        )
        .await
        .unwrap();
    assert!(answered.kept);
    assert_eq!(1, service.results().len());
    assert_eq!(
        answered.result,
        service
            .get_result(&answered.result.uid, &cdr)
            .await
            .unwrap()
    );
}

// NOTE: CDS 3.0.0 draft master10, Messages: a CDR that fails a compiled query gives
// status `failed` with `cdr_failure`.
#[tokio::test]
async fn a_failed_cdr_answers_a_failed_result_with_cdr_failure() {
    let module = load(&example());
    let case = case(&module);
    let cdr = cdr(&module, &case).failing();
    let service = service(&module);
    let answered = service
        .evaluate(request(&module, &case), &cdr, &Fixtures::of(&case))
        .await
        .unwrap();
    assert!(!answered.kept, "a failed result emits nothing");
    let kept = answered.result;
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
        .unwrap()
        .result
        .uid;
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
    let body = ferrotask_store::decision::open(
        stores.application.pool(),
        Uuid::parse_str(uid.value()).unwrap(),
        &Kek::new("kek-1", &[0x4b; 32]).unwrap(),
    )
    .await
    .unwrap()
    .expect("the record opens");
    let record: EvaluationResult = serde_json::from_slice(&body).unwrap();
    assert_eq!(kept, record, "the decision record is the EVALUATION_RESULT");
    let inputs = record.inputs.expect("the record names its inputs");
    assert_ne!(0, inputs.len(), "the record names an input");
    assert!(
        inputs
            .iter()
            .all(|input| input.digest.algorithm == "sha-256"),
        "each input carries the draft's content digest"
    );
}

/// A decision call of the example module: its score into `score` and the
/// result's uid into `result`, with the case's supplied inputs.
fn decision_call(
    module: &LoadedModule,
) -> openehr_proc::draft::proc_2_0::definition::decision_call::DecisionCall {
    serde_json::from_value(serde_json::json!({
        "_type": "DECISION_CALL",
        "module": {"_type": "MODULE_ID", "value": module.module().id.value},
        "output_map": [{"_type": "PARAMETER_MAPPING", "parameter": "cha2ds2_vasc", "variable": "score"}],
        "result_variable": "result"
    }))
    .unwrap()
}

/// Makes the decision call through the service as a plan's decision task
/// would, clinical or not.
async fn decide_through_service(
    clinical: bool,
) -> (
    ferrotask_engine::dispatch::decision::Decided<
        ferrotask_cds::service::ServiceError<ferrotask_testkit::cdr::FixtureError, Infallible>,
    >,
    Service<Memory>,
    FixtureCdr,
) {
    use ferrotask_cds::service::Decisions;
    use ferrotask_engine::dispatch::decision::{Call, DecisionTask, decide};
    use ferrotask_engine::history::{Attribution, Header};
    use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
    let module = load(&example());
    let case = case(&module);
    let cdr = cdr(&module, &case);
    let service = service(&module);
    let fixtures = Fixtures::of(&case);
    let call = decision_call(&module);
    let made = Call {
        definition: &call,
        subject: HierObjectId::new(EHR).unwrap(),
        instant: case.instant.clone(),
        time_zone: case.time_zone.clone(),
        inputs: case.inputs.clone().unwrap_or_default(),
        clinical_use: clinical,
        requested_by: "ferrotask".to_owned(),
        request_id: "6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10".to_owned(),
    };
    let execution: TaskExecution = serde_json::from_value(serde_json::json!({
        "_type": "TASK_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": "6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10"},
        "plan_execution": {"_type": "HIER_OBJECT_ID", "value": "6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10"},
        "item_id": "score",
        "execution_number": 1,
        "discretionary": false,
        "state": "underway"
    }))
    .unwrap();
    let now: jiff::ZonedDateTime = "2026-03-31T10:00:00+02:00[Europe/Amsterdam]"
        .parse()
        .unwrap();
    let decided = decide(
        &Decisions::new(&service, &cdr, &fixtures),
        &made,
        Some(DecisionTask {
            execution: &execution,
            state: &openehr_proc::draft::proc_2_0::execution::task_state::TaskState::Underway,
        }),
        &Header::new(&now, Attribution::system()),
    )
    .await
    .unwrap();
    (decided, service, cdr)
}

// NOTE: PROC 2.0.0 draft, Decision calls, Evaluation: the call becomes one request,
// its result is kept and read with get_result, and its uid kept in result_variable.
#[tokio::test]
async fn a_decision_call_evaluates_once_through_the_service_and_keeps_the_uid() {
    let (decided, service, cdr) = decide_through_service(false).await;
    assert_eq!(1, service.results().len(), "one evaluation per call");
    let uid = decided.result.clone().expect("a result");
    assert_eq!(
        Some(EvaluationStatus::Completed),
        decided.status,
        "the task finishes"
    );
    let score = decided
        .bindings
        .iter()
        .find(|binding| binding.variable == "score")
        .expect("the score is mapped");
    assert_eq!(Some(&serde_json::json!(4)), score.value.as_deref());
    let kept = decided
        .bindings
        .iter()
        .find(|binding| binding.variable == "result")
        .expect("the uid is kept");
    assert_eq!(
        Some(&serde_json::json!({"_type": "HIER_OBJECT_ID", "value": uid.value()})),
        kept.value.as_deref()
    );
    assert_eq!(uid, service.get_result(&uid, &cdr).await.unwrap().uid);
}

#[tokio::test]
async fn a_refused_decision_call_fails_its_task_and_keeps_no_result() {
    let (decided, service, _cdr) = decide_through_service(true).await;
    assert_eq!(Some("R-NOT-CLINICAL"), decided.refused.as_deref());
    assert_eq!(
        Some(openehr_proc::draft::proc_2_0::execution::task_state::TaskState::Failed),
        decided.moved.map(|(_, state)| state)
    );
    assert_eq!(0, service.results().len(), "a refusal creates no result");
}
