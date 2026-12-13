// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A `DECISION_CALL`: the PROC 2.0.0 draft's "Decision calls",
//! "Evaluation", over the CDS draft's `DECISION_SERVICE`.
//!
//! [`request`] makes the call's one `EVALUATION_REQUEST`. [`decide`] sends
//! it once through the [`DecisionService`] port, reads the result with
//! `get_result`, maps its status onto the decision task's move and its
//! outputs onto the call's `output_map` variables, keeps the result's `uid`
//! for `result_variable`, and returns the `DECISION_EVENT`, the
//! `CONTEXT_EVENT`s and the `TASK_TRANSITION_EVENT` to record. A call never
//! commits to an EHR and never moves a task but its own decision task.

use std::future::Future;

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
use openehr_cds::draft::cds_3_0::result::named_value::NamedValue;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::decision_call::DecisionCall;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::context_event_kind::ContextEventKind;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::history::{self, EventRefusal, Header, ItemExecution, Move, Pending};
use crate::lifecycle::{Cause, Commits, EngineMove, Item, Task, WorkedBy};

/// What `evaluate` answered (CDS draft master10, "The evaluation service").
#[derive(Debug, Clone, PartialEq)]
pub enum Evaluated {
    /// The service created the result with this `uid`.
    Created(HierObjectId),
    /// The service refused the request with this code of master13 and
    /// created no result.
    Refused(String),
}

/// The CDS `DECISION_SERVICE` a decision call is made through.
///
/// An implementation never answers a request it could not evaluate with a
/// result or a refusal: every failure to reach the service is
/// [`DecisionService::Error`].
pub trait DecisionService {
    /// A call that did not reach an answer the operation states.
    type Error: std::error::Error + Send + Sync + 'static;

    /// `evaluate(request)`.
    fn evaluate(
        &self,
        request: &EvaluationRequest,
    ) -> impl Future<Output = Result<Evaluated, Self::Error>> + Send;

    /// `get_result(uid)`.
    fn get_result(
        &self,
        uid: &HierObjectId,
    ) -> impl Future<Output = Result<EvaluationResult, Self::Error>> + Send;
}

/// One decision call as it is made.
#[derive(Debug, Clone)]
pub struct Call<'a> {
    /// The call as the definition states it.
    pub definition: &'a DecisionCall,
    /// The EHR the call reads: the execution's `ehr_id`, or in a
    /// group-subject execution the served item execution's.
    pub subject: HierObjectId,
    /// The time of the call.
    pub instant: Iso8601DateTime,
    /// `WORK_PLAN_EXECUTION._time_zone_`.
    pub time_zone: String,
    /// One value per `input_map` member whose expression is present, the
    /// caller having left out each absent or unknown one.
    pub inputs: Vec<NamedValue>,
    /// Whether the work plan definition is `published` or `deprecated`
    /// ([`clinical_use`]).
    pub clinical_use: bool,
    /// The engine's identity.
    pub requested_by: String,
    /// The uid of the item execution that makes the call, or the work plan
    /// execution's uid, `/` and the variable or expression name.
    pub request_id: String,
}

/// Returns whether a call from a definition in `lifecycle_state` is for
/// clinical use.
///
/// It is True for `published` and `deprecated`, so a `release_candidate`
/// plan never makes one and a running execution keeps making them after
/// its definition is deprecated.
#[must_use]
pub fn clinical_use(lifecycle_state: &str) -> bool {
    matches!(lifecycle_state, "published" | "deprecated")
}

/// Returns the call's one `EVALUATION_REQUEST`.
#[must_use]
pub fn request(call: &Call<'_>) -> EvaluationRequest {
    EvaluationRequest {
        module: Some(call.definition.module.clone()),
        subject: call.subject.clone(),
        instant: call.instant.clone(),
        time_zone: call.time_zone.clone(),
        inputs: (!call.inputs.is_empty()).then(|| call.inputs.clone()),
        parameters: None,
        clinical_use: call.clinical_use,
        requested_by: call.requested_by.clone(),
        requested_time: call.instant.clone(),
        request_id: Some(call.request_id.clone()),
        context: None,
        // NOTE: CDS 3.0.0 draft master10, "Kept results and decision records": a call that keeps the result's uid sets `record`.
        record: call.definition.result_variable.is_some().then_some(true),
    }
}

/// The decision task a call belongs to, in the state its evaluation finds
/// it.
#[derive(Debug, Clone, Copy)]
pub struct DecisionTask<'a> {
    /// The task execution.
    pub execution: &'a ItemExecution,
    /// Its state: `underway`, since the engine commences a decision task
    /// at once when it is reached.
    pub state: &'a TaskState,
}

/// One context variable a call sets.
#[expect(
    clippy::disallowed_types,
    reason = "an OUTPUT_VALUE holds its value as canonical JSON, the wire seam of the generated model"
)]
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// The variable's name.
    pub variable: String,
    /// The value's state.
    pub state: ValueState,
    /// The output's value in canonical JSON, when `state` is `present`.
    pub value: Option<Box<serde_json::Value>>,
}

/// What a decision call did.
#[derive(Debug)]
pub struct Decided<E> {
    /// The `uid` of the result, when the service returned one; the value
    /// `result_variable` receives.
    pub result: Option<HierObjectId>,
    /// The result's status, when the service returned one.
    pub status: Option<EvaluationStatus>,
    /// The refusal code of master13, when the service refused the request.
    pub refused: Option<String>,
    /// The service's failure, when it gave no answer.
    pub failure: Option<E>,
    /// The variables the call sets, the output map's and then
    /// `result_variable`.
    pub bindings: Vec<Binding>,
    /// For a decision task, the verb and the state it entered.
    pub moved: Option<(TaskTransition, TaskState)>,
    /// The events to record: the `TASK_TRANSITION_EVENT` of a decision
    /// task, the `DECISION_EVENT` and one `CONTEXT_EVENT` per variable set.
    pub events: Vec<Pending>,
}

/// The coded reason of a failed decision task: a code of the CDS draft
/// (an `EVALUATION_STATUS`, a result message or a request refusal).
fn reason(code: &str) -> DvCodedText {
    // NOTE: PROC 2.0.0 draft, Decision calls, Evaluation: the codes are the CDS draft's, which names no terminology id for them (FerroTASK's own).
    DvCodedText {
        value: code.to_owned(),
        hyperlink: None,
        formatting: None,
        mappings: None,
        language: None,
        encoding: None,
        defining_code: CodePhrase {
            terminology_id: TerminologyId::new("openehr_cds", ""),
            code_string: code.to_owned(),
            preferred_term: None,
        },
    }
}

/// The code a `failed` result gives: its first failure message's.
fn failure_code(result: &EvaluationResult) -> String {
    result
        .messages
        .iter()
        .flatten()
        .find(|message| message.severity == MessageSeverity::Failure)
        .map_or_else(|| "failed".to_owned(), |message| message.code.clone())
}

/// The variables a result sets through the call's `output_map`.
fn mapped(call: &DecisionCall, result: &EvaluationResult) -> Vec<Binding> {
    let mut bindings = Vec::new();
    for mapping in call.output_map.iter().flatten() {
        let Some(variable) = &mapping.variable else {
            continue;
        };
        let binding = match result.status {
            EvaluationStatus::Completed => {
                let output = result
                    .outputs
                    .iter()
                    .flatten()
                    .find(|output| output.name == mapping.parameter);
                match output {
                    // NOTE: CDS draft, "Absent and unknown values", rule "No default": an absent or unknown output sets its state, never a value.
                    Some(output) if output.state == ValueState::Present => Binding {
                        variable: variable.clone(),
                        state: ValueState::Present,
                        value: output.value.clone(),
                    },
                    Some(output) => Binding {
                        variable: variable.clone(),
                        state: output.state.clone(),
                        value: None,
                    },
                    None => Binding {
                        variable: variable.clone(),
                        state: ValueState::Unknown,
                        value: None,
                    },
                }
            }
            EvaluationStatus::NotApplicable => Binding {
                variable: variable.clone(),
                state: ValueState::Absent,
                value: None,
            },
            _ => continue,
        };
        bindings.push(binding);
    }
    bindings
}

/// Returns the value an `EXTERNAL_VARIABLE` populated by a decision call
/// takes from `result`: the output named `output` of a `completed` result,
/// `absent` for `not_applicable` and `unknown` otherwise.
#[expect(
    clippy::disallowed_types,
    reason = "an OUTPUT_VALUE holds its value as canonical JSON, the wire seam of the generated model"
)]
#[must_use]
pub fn external_value(
    result: &EvaluationResult,
    output: &str,
) -> (ValueState, Option<Box<serde_json::Value>>) {
    match result.status {
        EvaluationStatus::Completed => result
            .outputs
            .iter()
            .flatten()
            .find(|found| found.name == output)
            .map_or((ValueState::Unknown, None), |found| {
                let value = (found.state == ValueState::Present)
                    .then(|| found.value.clone())
                    .flatten();
                (found.state.clone(), value)
            }),
        EvaluationStatus::NotApplicable => (ValueState::Absent, None),
        _ => (ValueState::Unknown, None),
    }
}

/// The decision task's verb, cause and coded reason for `result`'s status
/// (PROC 2.0.0 draft, "Decision calls", "Evaluation").
fn ended(result: &EvaluationResult) -> (TaskTransition, Cause, Option<String>) {
    let cause = Cause::Engine(EngineMove::DecisionEnded(result.status.clone()));
    match result.status {
        EvaluationStatus::Completed | EvaluationStatus::NotApplicable => {
            (TaskTransition::Finish, cause, None)
        }
        EvaluationStatus::DataRequired => (
            TaskTransition::Fail,
            cause,
            Some("data_required".to_owned()),
        ),
        _ => (TaskTransition::Fail, cause, Some(failure_code(result))),
    }
}

/// Makes `call` once through `service` and maps what it answers, for the
/// decision task `task` when the call belongs to one.
///
/// A `completed` or `not_applicable` result finishes the task and sets the
/// mapped variables; `data_required` and `failed` fail it with the coded
/// reason and change no mapped variable. A refused request, or a service
/// that gives no answer, fails the task as a call that failed, with the
/// refusal code when there is one. `result_variable` receives the `uid`
/// whenever the service returned a result.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of a move the transition table refuses
/// from the task's state, such as a decision task that is not underway.
pub async fn decide<S: DecisionService>(
    service: &S,
    call: &Call<'_>,
    task: Option<DecisionTask<'_>>,
    header: &Header,
) -> Result<Decided<S::Error>, EventRefusal> {
    let mut decided = Decided {
        result: None,
        status: None,
        refused: None,
        failure: None,
        bindings: Vec::new(),
        moved: None,
        events: Vec::new(),
    };
    let answer = match service.evaluate(&request(call)).await {
        Ok(Evaluated::Created(uid)) => match service.get_result(&uid).await {
            Ok(result) => Some(result),
            Err(failure) => {
                decided.result = Some(uid);
                decided.failure = Some(failure);
                None
            }
        },
        Ok(Evaluated::Refused(code)) => {
            decided.refused = Some(code);
            None
        }
        Err(failure) => {
            decided.failure = Some(failure);
            None
        }
    };
    let (verb, cause, code) = match &answer {
        Some(result) => {
            decided.result = Some(result.uid.clone());
            decided.status = Some(result.status.clone());
            decided.bindings = mapped(call.definition, result);
            ended(result)
        }
        None => (
            TaskTransition::Fail,
            Cause::Engine(EngineMove::CallFailed),
            decided.refused.clone(),
        ),
    };
    if let (Some(name), Some(uid)) = (&call.definition.result_variable, &decided.result) {
        decided.bindings.push(Binding {
            variable: name.clone(),
            state: ValueState::Present,
            value: Some(Box::new(serde_json::json!({
                "_type": "HIER_OBJECT_ID",
                "value": uid.value(),
            }))),
        });
    }
    if let Some(task) = task {
        let mut moved_header = header.clone();
        if let Some(code) = &code {
            moved_header = moved_header.with_reason(reason(code));
        }
        let (state, event) = history::transition(
            task.execution,
            &Move {
                item: Item::Task(Task {
                    worked_by: WorkedBy::System,
                    commits: Commits::NotToEhr,
                }),
                from: task.state,
                verb: &verb,
                cause: &cause,
            },
            moved_header,
            Vec::new(),
            None,
        )?;
        decided.moved = Some((verb, state));
        decided.events.push(event);
    }
    decided.events.push(history::decision(
        header.clone(),
        task.map(|task| task.execution.uid.clone()),
        call.definition.module.clone(),
        decided.result.clone(),
        decided
            .bindings
            .iter()
            .map(|b| b.variable.clone())
            .collect(),
    ));
    for binding in &decided.bindings {
        let kind = if binding.state == ValueState::Unknown {
            ContextEventKind::BecameUnknown
        } else {
            ContextEventKind::Set
        };
        decided
            .events
            .push(history::context(header.clone(), &binding.variable, kind));
    }
    Ok(decided)
}
