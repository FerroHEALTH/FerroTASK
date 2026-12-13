// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A condition evaluated over the context values an execution holds, and
//! its outcome classified (PROC 2.0.0 draft, "The expression profile").
//!
//! [`bind`] binds the stored values in a plan's context with the state of
//! each, and [`classification`] reads the result: `True` and `False` as
//! they are, and any other value absent-driven when a variable the
//! condition reads is `absent` and none is `unknown`, otherwise unknown. A
//! variable with no stored value is `absent`: its data is not recorded.
//! [`evaluate`] does both for one inline `BOOLEAN_CONTEXT_EXPRESSION`.

use std::collections::BTreeMap;

use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;

use crate::condition::compile::{Condition, ConditionError, EvaluationError};
use crate::condition::context::{ContextError, PlanContext, PlanContextError, VariableName};
use crate::condition::values::{ContextValues, ValueError};
use crate::group::Classification;

/// A stored value that cannot be bound.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BindError {
    /// A stored value names no variable.
    #[error("a stored value names no variable")]
    Name(#[source] ContextError),
    /// A stored value cannot be held as its variable's type.
    #[error("a stored value cannot be held as its variable's type")]
    Value(#[source] ValueError),
    /// A stored value whose state is outside the value states, or that is
    /// `present` with no value.
    #[error("the value of {variable} has no state the engine reads")]
    State {
        /// The variable.
        variable: String,
    },
}

/// A condition that cannot be evaluated.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OutcomeError {
    /// The condition names a library expression, which its decision module
    /// evaluates.
    #[error("the condition is a library expression, which its decision module evaluates")]
    Library,
    /// The condition has no inline expression.
    #[error("the condition has no expression")]
    NoExpression,
    /// The plan context cannot be built.
    #[error("the plan context cannot be built")]
    Context(#[source] PlanContextError),
    /// The condition does not compile.
    #[error("the condition does not compile")]
    Expression(#[source] ConditionError),
    /// A stored value cannot be bound.
    #[error(transparent)]
    Bind(#[from] BindError),
    /// The condition does not evaluate.
    #[error("the condition does not evaluate")]
    Evaluation(#[source] EvaluationError),
}

/// The variables' states as [`bind`] read them.
pub type States = BTreeMap<VariableName, ValueState>;

/// `values` bound in `context`, with the state of each.
///
/// # Errors
///
/// Returns a [`BindError`] for a value that names no variable, cannot be
/// held as its type, or has no state the engine reads.
pub fn bind<'c>(
    context: &'c PlanContext,
    values: &[&ContextValue],
) -> Result<(ContextValues<'c>, States), BindError> {
    let mut bound = ContextValues::new(context);
    let mut states = BTreeMap::new();
    for value in values {
        let name = VariableName::new(&value.variable).map_err(BindError::Name)?;
        let state = match (&value.state, value.value.as_deref()) {
            (ValueState::Present, Some(json)) => {
                bound
                    .set_json(&value.variable, json)
                    .map_err(BindError::Value)?;
                ValueState::Present
            }
            (ValueState::Absent, _) => ValueState::Absent,
            (ValueState::Unknown, _) => ValueState::Unknown,
            (ValueState::Present | ValueState::Other(_), _) => {
                return Err(BindError::State {
                    variable: value.variable.clone(),
                });
            }
        };
        states.insert(name, state);
    }
    Ok((bound, states))
}

/// The result `holds` gave for `condition`, classified.
#[must_use]
pub fn classification(
    holds: Option<bool>,
    condition: &Condition,
    context: &PlanContext,
    states: &States,
) -> Classification {
    match holds {
        Some(true) => return Classification::True,
        Some(false) => return Classification::False,
        None => {}
    }
    let mut absent = false;
    for name in context.names() {
        if !context.reads(condition, name) {
            continue;
        }
        match states.get(name).unwrap_or(&ValueState::Absent) {
            ValueState::Absent => absent = true,
            ValueState::Present => {}
            ValueState::Unknown | ValueState::Other(_) => return Classification::Unknown,
        }
    }
    if absent {
        Classification::AbsentDriven
    } else {
        Classification::Unknown
    }
}

/// The plan context of `plan` and `expression` compiled in it.
///
/// # Errors
///
/// Returns [`OutcomeError::Library`] for a library expression,
/// [`OutcomeError::NoExpression`] for none, and the refusal of a context or
/// an expression that does not compile.
pub fn compile(
    plan: &WorkPlan,
    expression: &ContextExpression,
) -> Result<(PlanContext, Condition), OutcomeError> {
    if expression.library_ref.is_some() {
        return Err(OutcomeError::Library);
    }
    let source = expression
        .expression
        .as_deref()
        .ok_or(OutcomeError::NoExpression)?;
    let context = PlanContext::of(plan).map_err(OutcomeError::Context)?;
    let condition =
        Condition::compile_boolean(source, &context).map_err(OutcomeError::Expression)?;
    Ok((context, condition))
}

/// Evaluates `expression` over the context of `plan` with `values` and
/// classifies its outcome.
///
/// # Errors
///
/// Returns an [`OutcomeError`] for a library expression, a context or an
/// expression that does not compile, a value that cannot be bound, and an
/// expression that does not evaluate.
pub fn evaluate(
    plan: &WorkPlan,
    expression: &ContextExpression,
    values: &[&ContextValue],
) -> Result<Classification, OutcomeError> {
    let (context, condition) = compile(plan, expression)?;
    let (bound, states) = bind(&context, values)?;
    let holds = condition.holds(&bound).map_err(OutcomeError::Evaluation)?;
    Ok(classification(holds, &condition, &context, &states))
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
    )]

    use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
    use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
    use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
    use serde_json::{Value, json};

    use super::{OutcomeError, evaluate};
    use crate::group::Classification;

    fn plan() -> WorkPlan {
        serde_json::from_value(json!({
            "_type": "WORK_PLAN",
            "definition_id": {
                "_type": "DEFINITION_ID",
                "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.offer.v1.0.0"
            },
            "name": {"_type": "DV_TEXT", "value": "offer"},
            "archetype_node_id": "id1",
            "original_language": {
                "_type": "Terminology_code",
                "terminology_id": "ISO_639-1",
                "code_string": "en"
            },
            "subject_kind": "individual",
            "context": [
                {"_type": "LOCAL_VARIABLE", "name": "lactate", "type": "Real",
                 "patient_derived": true}
            ],
            "plans": [{
                "_type": "TASK_PLAN",
                "id": "p1",
                "archetype_node_id": "id2",
                "name": {"_type": "DV_TEXT", "value": "plan"},
                "body": {
                    "_type": "TASK_GROUP",
                    "id": "body",
                    "archetype_node_id": "id3",
                    "name": {"_type": "DV_TEXT", "value": "body"},
                    "required": true,
                    "ordering": "parallel",
                    "join": "all",
                    "members": [{
                        "_type": "PERFORMABLE_TASK",
                        "id": "dose",
                        "archetype_node_id": "id9",
                        "name": {"_type": "DV_TEXT", "value": "dose"},
                        "required": true
                    }]
                }
            }]
        }))
        .unwrap()
    }

    fn inline(expression: &str) -> ContextExpression {
        serde_json::from_value(json!({
            "_type": "CONTEXT_EXPRESSION",
            "expression": expression,
            "type": "Boolean"
        }))
        .unwrap()
    }

    fn value(state: &str, value: Option<Value>) -> ContextValue {
        let mut json = json!({
            "_type": "CONTEXT_VALUE",
            "uid": {"_type": "HIER_OBJECT_ID",
                "value": "6f1c2d3e-0000-4000-8000-000000000001::v"},
            "work_plan_execution": {"_type": "HIER_OBJECT_ID",
                "value": "6f1c2d3e-0000-4000-8000-000000000001"},
            "variable": "lactate",
            "state": state,
            "as_of": {"_type": "Iso8601_date_time", "value": "2027-01-04T12:00:00Z"}
        });
        if let Some(value) = value {
            json["value"] = value;
        }
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn a_condition_is_classified_by_its_value_and_the_states_it_reads() {
        let high = value("present", Some(json!(4.5)));
        let absent = value("absent", None);
        let unknown = value("unknown", None);
        let condition = inline("$lactate > 2.0");
        assert_eq!(
            Classification::True,
            evaluate(&plan(), &condition, &[&high]).unwrap()
        );
        assert_eq!(
            Classification::False,
            evaluate(&plan(), &inline("$lactate < 2.0"), &[&high]).unwrap()
        );
        assert_eq!(
            Classification::AbsentDriven,
            evaluate(&plan(), &condition, &[&absent]).unwrap()
        );
        assert_eq!(
            Classification::AbsentDriven,
            evaluate(&plan(), &condition, &[]).unwrap(),
            "a variable with no stored value is absent"
        );
        assert_eq!(
            Classification::Unknown,
            evaluate(&plan(), &condition, &[&unknown]).unwrap()
        );
    }

    #[test]
    fn a_library_expression_and_none_are_refused() {
        let library: ContextExpression = serde_json::from_value(json!({
            "_type": "CONTEXT_EXPRESSION",
            "library_ref": {"_type": "MODULE_ID",
                "value": "org.example.hospital::openEHR-CDS-MODULE.sepsis.v1.0.0"},
            "expression_name": "high",
            "type": "Boolean"
        }))
        .unwrap();
        assert!(matches!(
            evaluate(&plan(), &library, &[]),
            Err(OutcomeError::Library)
        ));
        let none: ContextExpression = serde_json::from_value(json!({
            "_type": "CONTEXT_EXPRESSION",
            "type": "Boolean"
        }))
        .unwrap();
        assert!(matches!(
            evaluate(&plan(), &none, &[]),
            Err(OutcomeError::NoExpression)
        ));
    }
}
