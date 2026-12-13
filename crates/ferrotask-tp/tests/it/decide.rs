// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `decide` step of a TP case: the decision call at a definition's
//! pointer evaluated once against a stubbed decision service that answers
//! with the case's result, its decision task underway (PROC 2.0.0 draft,
//! "Decision calls", "Evaluation", rule E22).
//!
//! The step's outcome is the task's state and coded reason, each variable
//! the call set with its value state, and the events in order, each as its
//! class and, for a context event, its variable and kind.

#![expect(
    clippy::disallowed_types,
    reason = "a case is canonical JSON that the runner reads member by member"
)]

use std::future::{Future, ready};

use ferrotask_engine::dispatch::decision::{
    Call, DecisionService, DecisionTask, Evaluated, clinical_use, decide,
};
use ferrotask_engine::history::{Attribution, Header, ItemExecution};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::result::evaluation_message::EvaluationMessage;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
use openehr_cds::draft::cds_3_0::result::output_value::OutputValue;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::decision_call::DecisionCall;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use serde_json::{Value, json};

/// The synthetic EHR, task execution and result ids every step uses.
const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const TASK: &str = "6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10";
const RESULT: &str = "0c9d1e7f-5a2b-4d68-8f41-3b7e6a2c9d55";

/// The stubbed service: it creates the case's result, or refuses with the
/// case's code.
struct Stub {
    refusal: Option<String>,
    result: EvaluationResult,
}

#[derive(Debug, thiserror::Error)]
#[error("the stub answers every call")]
struct Never;

impl DecisionService for Stub {
    type Error = Never;

    fn evaluate(
        &self,
        _request: &EvaluationRequest,
    ) -> impl Future<Output = Result<Evaluated, Never>> + Send {
        ready(Ok(match &self.refusal {
            Some(code) => Evaluated::Refused(code.clone()),
            None => Evaluated::Created(self.result.uid.clone()),
        }))
    }

    fn get_result(
        &self,
        _uid: &HierObjectId,
    ) -> impl Future<Output = Result<EvaluationResult, Never>> + Send {
        ready(Ok(self.result.clone()))
    }
}

fn id(value: &str) -> Result<HierObjectId, String> {
    HierObjectId::new(value).map_err(|e| e.to_string())
}

fn state(name: &str) -> Result<ValueState, String> {
    serde_json::from_value(Value::from(name)).map_err(|e| format!("{name}: {e}"))
}

/// The result the case states: its status, outputs and failure code.
fn stated(call: &DecisionCall, spec: &Value) -> Result<EvaluationResult, String> {
    let status: EvaluationStatus =
        serde_json::from_value(spec["status"].clone()).map_err(|e| format!("status: {e}"))?;
    let outputs = spec["outputs"]
        .as_array()
        .map(|outputs| {
            outputs
                .iter()
                .map(|output| {
                    Ok(OutputValue {
                        name: output["name"]
                            .as_str()
                            .ok_or("an output has no name")?
                            .to_owned(),
                        state: state(output["state"].as_str().unwrap_or("present"))?,
                        value: output["value"].as_str().map(str::to_owned),
                        reasons: None,
                    })
                })
                .collect::<Result<Vec<_>, String>>()
        })
        .transpose()?;
    let messages = spec["failure"].as_str().map(|code| {
        vec![EvaluationMessage {
            severity: MessageSeverity::Failure,
            code: code.to_owned(),
            subject: None,
            detail: None,
        }]
    });
    Ok(EvaluationResult {
        uid: id(RESULT)?,
        module: call.module.clone(),
        module_digest: ContentDigest {
            algorithm: "sha-256".to_owned(),
            value: "00".repeat(32),
        },
        request_id: Some(TASK.to_owned()),
        requested_by: "ferrotask".to_owned(),
        clinical_use: true,
        subject: id(EHR)?,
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
        outputs,
        actions: None,
        cards: None,
        terminology: None,
        messages,
        status,
        context: None,
    })
}

fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2026-12-11T09:30:00+01:00".to_owned(),
    }
}

/// Runs the `decide` step over `document`, the definition as JSON.
pub(crate) fn step(document: &Value, step: &Value) -> Result<Value, String> {
    let pointer = step["call"]
        .as_str()
        .ok_or("a decide step names its call")?;
    let call: DecisionCall = serde_json::from_value(
        document
            .pointer(pointer)
            .ok_or_else(|| format!("no call at {pointer}"))?
            .clone(),
    )
    .map_err(|e| format!("the call does not read: {e}"))?;
    let stub = Stub {
        refusal: step["result"]["refused"].as_str().map(str::to_owned),
        result: stated(&call, &step["result"])?,
    };
    let lifecycle = document
        .pointer("/description/lifecycle_state")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let made = Call {
        definition: &call,
        subject: id(EHR)?,
        instant: at(),
        time_zone: "Europe/Amsterdam".to_owned(),
        inputs: Vec::new(),
        clinical_use: clinical_use(lifecycle),
        requested_by: "ferrotask".to_owned(),
        request_id: TASK.to_owned(),
    };
    let execution = ItemExecution {
        uid: id(TASK)?,
        item_id: "decision".to_owned(),
        execution_number: 1,
    };
    let now: jiff::ZonedDateTime = "2026-12-11T09:30:00+01:00[Europe/Amsterdam]"
        .parse()
        .map_err(|e: jiff::Error| e.to_string())?;
    let header = Header::new(&now, Attribution::system());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .map_err(|e| e.to_string())?;
    let decided = runtime
        .block_on(decide(
            &stub,
            &made,
            Some(DecisionTask {
                execution: &execution,
                state: &TaskState::Underway,
            }),
            &header,
        ))
        .map_err(|e| e.to_string())?;
    let mut reason = Value::Null;
    let events: Vec<Value> = decided
        .events
        .iter()
        .map(|pending| match pending.event() {
            ExecutionEvent::TaskTransitionEvent(event) => {
                if let TaskTransitionEvent::TaskTransitionEvent(data) = event.as_ref()
                    && let Some(coded) = &data.reason
                {
                    reason = Value::from(coded.defining_code.code_string.as_str());
                }
                Value::from("task_transition")
            }
            ExecutionEvent::DecisionEvent(event) => json!({
                "decision": event.result.as_ref().map(HierObjectId::value)
            }),
            ExecutionEvent::ContextEvent(event) => Value::from(format!(
                "context {} {}",
                event.variable,
                event.kind.as_str()
            )),
            _ => Value::from("other"),
        })
        .collect();
    let variables: serde_json::Map<String, Value> = decided
        .bindings
        .iter()
        .map(|binding| {
            (
                binding.variable.clone(),
                Value::from(binding.state.as_str()),
            )
        })
        .collect();
    Ok(json!({
        "task": decided.moved.as_ref().map(|(_, state)| state.as_str()),
        "reason": reason,
        "variables": variables,
        "events": events,
    }))
}
