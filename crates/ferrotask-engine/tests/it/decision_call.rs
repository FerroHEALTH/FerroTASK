// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Decision calls against a stubbed decision service (PROC 2.0.0 draft,
//! "Decision calls", "Evaluation"): one request per call, the status
//! mapped onto the decision task's move, the outputs onto the call's
//! variables, the result's `uid` kept, and the events recorded.

use std::sync::Mutex;

use ferrotask_engine::dispatch::decision::{
    Binding, Call, DecisionService, DecisionTask, Evaluated, clinical_use, decide, external_value,
    request,
};
use ferrotask_engine::history::{Attribution, Header, ItemExecution};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::result::evaluation_message::EvaluationMessage;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
use openehr_cds::draft::cds_3_0::result::named_value::NamedValue;
use openehr_cds::draft::cds_3_0::result::output_value::OutputValue;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::decision_call::DecisionCall;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::context_event_kind::ContextEventKind;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const TASK: &str = "6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10";
const RESULT: &str = "0c9d1e7f-5a2b-4d68-8f41-3b7e6a2c9d55";
const MODULE: &str = "org.example::sepsis_screen.v1.2.0";

/// The stubbed service: it keeps every request and answers as told.
struct Service {
    answer: Result<Evaluated, ()>,
    result: Option<EvaluationResult>,
    requests: Mutex<Vec<EvaluationRequest>>,
    reads: Mutex<usize>,
}

#[derive(Debug, thiserror::Error)]
#[error("the decision service is down")]
struct Down;

impl Service {
    fn answering(result: EvaluationResult) -> Self {
        Self {
            answer: Ok(Evaluated::Created(result.uid.clone())),
            result: Some(result),
            requests: Mutex::default(),
            reads: Mutex::default(),
        }
    }

    fn refusing(code: &str) -> Self {
        Self {
            answer: Ok(Evaluated::Refused(code.to_owned())),
            result: None,
            requests: Mutex::default(),
            reads: Mutex::default(),
        }
    }

    fn down() -> Self {
        Self {
            answer: Err(()),
            result: None,
            requests: Mutex::default(),
            reads: Mutex::default(),
        }
    }
}

impl DecisionService for Service {
    type Error = Down;

    fn evaluate(
        &self,
        request: &EvaluationRequest,
    ) -> impl Future<Output = Result<Evaluated, Down>> + Send {
        self.requests.lock().unwrap().push(request.clone());
        std::future::ready(self.answer.clone().map_err(|()| Down))
    }

    fn get_result(
        &self,
        _uid: &HierObjectId,
    ) -> impl Future<Output = Result<EvaluationResult, Down>> + Send {
        *self.reads.lock().unwrap() += 1;
        std::future::ready(self.result.clone().ok_or(Down))
    }
}

fn id(value: &str) -> HierObjectId {
    HierObjectId::new(value).unwrap()
}

fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2026-12-11T09:30:00+01:00".to_owned(),
    }
}

fn result(status: EvaluationStatus, outputs: Vec<OutputValue>) -> EvaluationResult {
    EvaluationResult {
        uid: id(RESULT),
        context: None,
        module: ModuleId {
            value: MODULE.to_owned(),
        },
        module_digest: ContentDigest {
            algorithm: "sha-256".to_owned(),
            value: "00".repeat(32),
        },
        request_id: Some(TASK.to_owned()),
        requested_by: "ferrotask".to_owned(),
        clinical_use: true,
        subject: id(EHR),
        instant: at(),
        time_zone: "Europe/Amsterdam".to_owned(),
        tzdb_version: "2026a".to_owned(),
        engine: "ferrotask".to_owned(),
        parameters: None,
        supplied_inputs: None,
        inputs: None,
        exclusions: None,
        requirement_states: None,
        unmet_requirements: None,
        applicability: None,
        rule_outcomes: None,
        table_outcomes: None,
        outputs: (!outputs.is_empty()).then_some(outputs),
        actions: None,
        cards: None,
        terminology: None,
        messages: None,
        status,
    }
}

fn output(name: &str, state: ValueState, value: Option<&str>) -> OutputValue {
    OutputValue {
        name: name.to_owned(),
        state,
        value: value.map(str::to_owned),
        reasons: None,
    }
}

/// The worked example's call: `sepsis_likely` into its variable and the
/// result's uid into `screen_result`.
fn call() -> DecisionCall {
    serde_json::from_str(
        r#"{"_type":"DECISION_CALL","service":{"_type":"DV_URI","value":"urn:example:decision-service"},"operation":"evaluate","module":{"_type":"MODULE_ID","value":"org.example::sepsis_screen.v1.2.0"},"input_map":[{"_type":"PARAMETER_MAPPING","parameter":"respiratory_rate","expression":{"_type":"CONTEXT_EXPRESSION","expression":"rr","type":"DV_QUANTITY"}}],"output_map":[{"_type":"PARAMETER_MAPPING","parameter":"sepsis_likely","variable":"sepsis_likely"}],"result_variable":"screen_result"}"#,
    )
    .unwrap()
}

fn made(call: &DecisionCall) -> Call<'_> {
    Call {
        definition: call,
        subject: id(EHR),
        instant: at(),
        time_zone: "Europe/Amsterdam".to_owned(),
        inputs: Vec::new(),
        clinical_use: true,
        requested_by: "ferrotask".to_owned(),
        request_id: TASK.to_owned(),
    }
}

fn execution() -> ItemExecution {
    ItemExecution {
        uid: id(TASK),
        item_id: "screen".to_owned(),
        execution_number: 1,
    }
}

fn header() -> Header {
    let now: jiff::ZonedDateTime = "2026-12-11T09:30:00+01:00[Europe/Amsterdam]"
        .parse()
        .unwrap();
    Header::new(&now, Attribution::system())
}

/// Decides the worked call for an underway decision task.
async fn decided(service: &Service) -> ferrotask_engine::dispatch::decision::Decided<Down> {
    let call = call();
    decide(
        service,
        &made(&call),
        Some(DecisionTask {
            execution: &execution(),
            state: &TaskState::Underway,
        }),
        &header(),
    )
    .await
    .unwrap()
}

/// The reason code of the task's transition event.
fn reason(events: &[ferrotask_engine::history::Pending]) -> Option<String> {
    events.iter().find_map(|pending| match pending.event() {
        ExecutionEvent::TaskTransitionEvent(event) => match event.as_ref() {
            TaskTransitionEvent::TaskTransitionEvent(data) => data
                .reason
                .as_ref()
                .map(|reason| reason.defining_code.code_string.clone()),
            TaskTransitionEvent::ItemExecutionCreatedEvent(_) => None,
        },
        _ => None,
    })
}

fn decision_event(
    events: &[ferrotask_engine::history::Pending],
) -> (Option<HierObjectId>, Option<Vec<String>>) {
    events
        .iter()
        .find_map(|pending| match pending.event() {
            ExecutionEvent::DecisionEvent(event) => {
                Some((event.result.clone(), event.bound_variables.clone()))
            }
            _ => None,
        })
        .expect("a DECISION_EVENT")
}

fn context_events(
    events: &[ferrotask_engine::history::Pending],
) -> Vec<(String, ContextEventKind)> {
    events
        .iter()
        .filter_map(|pending| match pending.event() {
            ExecutionEvent::ContextEvent(event) => {
                Some((event.variable.clone(), event.kind.clone()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_request_carries_what_the_draft_lists() {
    let call = call();
    let mut made = made(&call);
    made.inputs = vec![NamedValue {
        name: "respiratory_rate".to_owned(),
        value: r#"{"_type":"DV_QUANTITY","magnitude":24,"units":"/min"}"#.to_owned(),
    }];
    let sent = request(&made);
    assert_eq!(MODULE, sent.module.value);
    assert_eq!(EHR, sent.subject.value());
    assert_eq!(at(), sent.instant);
    assert_eq!(at(), sent.requested_time, "the time of the call");
    assert_eq!("Europe/Amsterdam", sent.time_zone);
    assert_eq!(Some(TASK), sent.request_id.as_deref());
    assert!(sent.clinical_use);
    assert_eq!(1, sent.inputs.as_ref().map_or(0, Vec::len));
    assert!(sent.parameters.is_none(), "a call sets no parameter");
}

#[test]
fn only_a_published_or_deprecated_plan_makes_a_clinical_call() {
    assert!(clinical_use("published"));
    assert!(clinical_use("deprecated"));
    assert!(!clinical_use("release_candidate"));
    assert!(!clinical_use("development"));
}

// NOTE: PROC 2.0.0 draft, Decision calls, Evaluation: `completed` finishes the task,
// sets each mapped output, and `result_variable` receives the uid.
#[tokio::test]
async fn a_completed_result_finishes_the_task_and_maps_its_outputs() {
    let service = Service::answering(result(
        EvaluationStatus::Completed,
        vec![output("sepsis_likely", ValueState::Present, Some("True"))],
    ));
    let decided = decided(&service).await;
    assert_eq!(
        1,
        service.requests.lock().unwrap().len(),
        "one request per call"
    );
    assert_eq!(
        1,
        *service.reads.lock().unwrap(),
        "read once with get_result"
    );
    assert_eq!(
        Some((TaskTransition::Finish, TaskState::Completed)),
        decided.moved
    );
    assert_eq!(
        vec![
            Binding {
                variable: "sepsis_likely".to_owned(),
                state: ValueState::Present,
                value: Some("True".to_owned()),
            },
            Binding {
                variable: "screen_result".to_owned(),
                state: ValueState::Present,
                value: Some(RESULT.to_owned()),
            },
        ],
        decided.bindings
    );
    let (kept, bound) = decision_event(&decided.events);
    assert_eq!(
        Some(id(RESULT)),
        kept,
        "the DECISION_EVENT names the result"
    );
    assert_eq!(
        Some(vec!["sepsis_likely".to_owned(), "screen_result".to_owned()]),
        bound
    );
    assert_eq!(
        vec![
            ("sepsis_likely".to_owned(), ContextEventKind::Set),
            ("screen_result".to_owned(), ContextEventKind::Set),
        ],
        context_events(&decided.events)
    );
    assert_eq!(None, reason(&decided.events));
}

// NOTE: CDS draft, Absent and unknown values, rule "No default": an unknown output
// sets its variable unknown, never a value.
#[tokio::test]
async fn an_unknown_output_sets_its_variable_unknown() {
    let service = Service::answering(result(
        EvaluationStatus::Completed,
        vec![output("sepsis_likely", ValueState::Unknown, None)],
    ));
    let decided = decided(&service).await;
    assert_eq!(ValueState::Unknown, decided.bindings[0].state);
    assert_eq!(None, decided.bindings[0].value);
    assert_eq!(
        ("sepsis_likely".to_owned(), ContextEventKind::BecameUnknown),
        context_events(&decided.events)[0]
    );
}

#[tokio::test]
async fn a_not_applicable_result_finishes_the_task_and_sets_the_variables_absent() {
    let service = Service::answering(result(EvaluationStatus::NotApplicable, Vec::new()));
    let decided = decided(&service).await;
    assert_eq!(
        Some((TaskTransition::Finish, TaskState::Completed)),
        decided.moved
    );
    assert_eq!(ValueState::Absent, decided.bindings[0].state);
    assert_eq!("screen_result", decided.bindings[1].variable);
}

// NOTE: PROC 2.0.0 draft, Decision calls, Evaluation: `data_required` fails the task
// with that coded reason and leaves the mapped variables unchanged.
#[tokio::test]
async fn data_required_fails_the_task_and_maps_nothing() {
    let service = Service::answering(result(EvaluationStatus::DataRequired, Vec::new()));
    let decided = decided(&service).await;
    assert_eq!(
        Some((TaskTransition::Fail, TaskState::Failed)),
        decided.moved
    );
    assert_eq!(Some("data_required".to_owned()), reason(&decided.events));
    assert_eq!(
        vec!["screen_result".to_owned()],
        decided
            .bindings
            .iter()
            .map(|b| b.variable.clone())
            .collect::<Vec<_>>(),
        "only result_variable is set: the service returned a result"
    );
}

#[tokio::test]
async fn a_failed_result_fails_the_task_with_the_reason_it_gives() {
    let mut failed = result(EvaluationStatus::Failed, Vec::new());
    failed.messages = Some(vec![EvaluationMessage {
        severity: MessageSeverity::Failure,
        code: "cdr_failure".to_owned(),
        subject: None,
        detail: None,
    }]);
    let decided = decided(&Service::answering(failed)).await;
    assert_eq!(
        Some((TaskTransition::Fail, TaskState::Failed)),
        decided.moved
    );
    assert_eq!(Some("cdr_failure".to_owned()), reason(&decided.events));
}

#[tokio::test]
async fn a_refused_request_fails_the_task_with_the_refusal_and_keeps_no_uid() {
    let service = Service::refusing("R-NOT-CLINICAL");
    let decided = decided(&service).await;
    assert_eq!(
        Some((TaskTransition::Fail, TaskState::Failed)),
        decided.moved
    );
    assert_eq!(Some("R-NOT-CLINICAL".to_owned()), reason(&decided.events));
    assert_eq!(Some("R-NOT-CLINICAL"), decided.refused.as_deref());
    assert!(decided.bindings.is_empty(), "no result, so no uid to keep");
    assert_eq!((None, None), decision_event(&decided.events));
    assert_eq!(0, *service.reads.lock().unwrap(), "no result to read");
}

#[tokio::test]
async fn a_service_that_gives_no_answer_fails_the_task_as_a_failed_call() {
    let decided = decided(&Service::down()).await;
    assert_eq!(
        Some((TaskTransition::Fail, TaskState::Failed)),
        decided.moved
    );
    assert!(decided.failure.is_some(), "the failure reaches the caller");
    assert_eq!(Vec::<Binding>::new(), decided.bindings);
}

#[tokio::test]
async fn a_decision_task_that_is_not_underway_is_refused() {
    let service = Service::answering(result(EvaluationStatus::Completed, Vec::new()));
    let call = call();
    let refused = decide(
        &service,
        &made(&call),
        Some(DecisionTask {
            execution: &execution(),
            state: &TaskState::Completed,
        }),
        &header(),
    )
    .await;
    assert!(refused.is_err(), "a completed task does not finish again");
}

#[tokio::test]
async fn a_call_without_a_task_moves_nothing() {
    let service = Service::answering(result(
        EvaluationStatus::Completed,
        vec![output("sepsis_likely", ValueState::Present, Some("False"))],
    ));
    let call = call();
    let decided = decide(&service, &made(&call), None, &header())
        .await
        .unwrap();
    assert_eq!(None, decided.moved);
    assert_eq!(None, reason(&decided.events));
}

#[test]
fn an_external_variable_takes_its_output_or_a_state() {
    let completed = result(
        EvaluationStatus::Completed,
        vec![output("qsofa_score", ValueState::Present, Some("2"))],
    );
    assert_eq!(
        (ValueState::Present, Some("2".to_owned())),
        external_value(&completed, "qsofa_score")
    );
    assert_eq!(
        (ValueState::Absent, None),
        external_value(
            &result(EvaluationStatus::NotApplicable, Vec::new()),
            "qsofa_score"
        )
    );
    assert_eq!(
        (ValueState::Unknown, None),
        external_value(
            &result(EvaluationStatus::DataRequired, Vec::new()),
            "qsofa_score"
        )
    );
}
