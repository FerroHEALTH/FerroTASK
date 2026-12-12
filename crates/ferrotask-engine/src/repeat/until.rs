// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A sequential repeat's `until_condition`, tested before each further
//! iteration (PROC 2.0.0 draft, `REPEAT_SPEC`, and "The expression
//! profile").
//!
//! [`evaluate`] evaluates the condition over the context values the caller
//! holds and classifies the outcome: `True` ends the repeat, `False` and an
//! absent-driven result let the next iteration start, and any other result
//! is unknown and defers the iteration. A variable with no stored value is
//! `absent`: its data is not recorded.

use std::collections::BTreeMap;

use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;

use crate::change::reread::{self, Armed};
use crate::condition::compile::{Condition, ConditionError, EvaluationError};
use crate::condition::context::{ContextError, PlanContext, PlanContextError, VariableName};
use crate::condition::values::{ContextValues, ValueError};
use crate::repeat::sequential::UntilCondition;

/// An `until_condition` that cannot be evaluated.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UntilError {
    /// The condition names a library expression, which its decision module
    /// evaluates.
    #[error("the until_condition is a library expression, which its decision module evaluates")]
    Library,
    /// The condition has no inline expression.
    #[error("the until_condition has no expression")]
    NoExpression,
    /// The plan context cannot be built.
    #[error("the plan context cannot be built")]
    Context(#[source] PlanContextError),
    /// A stored value names no variable.
    #[error("a stored value names no variable")]
    Name(#[source] ContextError),
    /// The condition does not compile.
    #[error("the until_condition does not compile")]
    Expression(#[source] ConditionError),
    /// A stored value cannot be held as its variable's type.
    #[error("a value the until_condition reads cannot be held")]
    Value(#[source] ValueError),
    /// A stored value whose state is outside the value states, or that is
    /// `present` with no value.
    #[error("the value of {variable} has no state the engine reads")]
    State {
        /// The variable.
        variable: String,
    },
    /// The condition does not evaluate.
    #[error("the until_condition does not evaluate")]
    Evaluation(#[source] EvaluationError),
}

/// Evaluates `repeat`'s `until_condition` over the context of `plan` with
/// `values`, the value of each variable the caller holds.
///
/// [`UntilCondition::NotSet`] when the repeat has none.
///
/// # Errors
///
/// Returns an [`UntilError`] for a library expression, a context or an
/// expression that does not compile, a value that cannot be held, and an
/// expression that does not evaluate.
pub fn evaluate(
    plan: &WorkPlan,
    repeat: &RepeatSpec,
    values: &[&ContextValue],
) -> Result<UntilCondition, UntilError> {
    let Some((context, condition)) = compile(plan, repeat)? else {
        return Ok(UntilCondition::NotSet);
    };
    let (bound, states) = bind(&context, values)?;
    let holds = condition.holds(&bound).map_err(UntilError::Evaluation)?;
    Ok(verdict(holds, &condition, &context, &states))
}

/// Evaluates `repeat`'s `until_condition` again once `variable` changed.
///
/// It is evaluated as [`evaluate`] does when the condition reads the
/// variable, and is `None` when it does not or the repeat has none (PROC
/// 2.0.0 draft, "Data requirements and change detection": a change
/// re-evaluates only the conditions that read it).
///
/// # Errors
///
/// As [`evaluate`], and [`UntilError::Name`] for a `variable` that is no
/// variable name.
pub fn reevaluate(
    plan: &WorkPlan,
    repeat: &RepeatSpec,
    variable: &str,
    values: &[&ContextValue],
) -> Result<Option<UntilCondition>, UntilError> {
    let Some((context, condition)) = compile(plan, repeat)? else {
        return Ok(None);
    };
    let (bound, states) = bind(&context, values)?;
    let armed = [Armed {
        key: (),
        condition: &condition,
    }];
    let verdicts =
        reread::reevaluate(&armed, variable, &context, &bound).map_err(UntilError::Name)?;
    let Some(read) = verdicts.into_iter().next() else {
        return Ok(None);
    };
    let holds = read.holds.map_err(UntilError::Evaluation)?;
    Ok(Some(verdict(holds, &condition, &context, &states)))
}

/// The plan context and the compiled `until_condition` of `repeat`, or
/// `None` when it has none.
fn compile(
    plan: &WorkPlan,
    repeat: &RepeatSpec,
) -> Result<Option<(PlanContext, Condition)>, UntilError> {
    let Some(until) = repeat.until_condition.as_deref() else {
        return Ok(None);
    };
    if until.library_ref.is_some() {
        return Err(UntilError::Library);
    }
    let source = until
        .expression
        .as_deref()
        .ok_or(UntilError::NoExpression)?;
    let context = PlanContext::of(plan).map_err(UntilError::Context)?;
    let condition = Condition::compile_boolean(source, &context).map_err(UntilError::Expression)?;
    Ok(Some((context, condition)))
}

/// `values` bound in `context`, with the state of each.
fn bind<'c>(
    context: &'c PlanContext,
    values: &[&ContextValue],
) -> Result<(ContextValues<'c>, BTreeMap<VariableName, ValueState>), UntilError> {
    let mut bound = ContextValues::new(context);
    let mut states = BTreeMap::new();
    for value in values {
        let name = VariableName::new(&value.variable).map_err(UntilError::Name)?;
        let state = match (&value.state, value.value.as_deref()) {
            (ValueState::Present, Some(json)) => {
                bound
                    .set_json(&value.variable, json)
                    .map_err(UntilError::Value)?;
                ValueState::Present
            }
            (ValueState::Absent, _) => ValueState::Absent,
            (ValueState::Unknown, _) => ValueState::Unknown,
            (ValueState::Present | ValueState::Other(_), _) => {
                return Err(UntilError::State {
                    variable: value.variable.clone(),
                });
            }
        };
        states.insert(name, state);
    }
    Ok((bound, states))
}

/// The result `holds` gave, classified.
fn verdict(
    holds: Option<bool>,
    condition: &Condition,
    context: &PlanContext,
    states: &BTreeMap<VariableName, ValueState>,
) -> UntilCondition {
    match holds {
        Some(true) => UntilCondition::True,
        Some(false) => UntilCondition::NotTrue,
        None => classify(condition, context, states),
    }
}

/// The classification of a condition whose value is neither `True` nor
/// `False`: absent-driven when a variable it reads is `absent` and none is
/// `unknown`, otherwise unknown.
fn classify(
    condition: &Condition,
    context: &PlanContext,
    states: &BTreeMap<VariableName, ValueState>,
) -> UntilCondition {
    let mut absent = false;
    for name in context.names() {
        if !context.reads(condition, name) {
            continue;
        }
        match states.get(name).unwrap_or(&ValueState::Absent) {
            ValueState::Absent => absent = true,
            ValueState::Present => {}
            ValueState::Unknown | ValueState::Other(_) => return UntilCondition::Unknown,
        }
    }
    // NOTE: PROC 2.0.0 draft, "The expression profile": an absent-driven result counts as not
    // true, and REPEAT_SPEC lets the next iteration start on it.
    if absent {
        UntilCondition::NotTrue
    } else {
        UntilCondition::Unknown
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
    )]

    use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
    use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
    use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
    use serde_json::{Value, json};

    use super::{UntilError, evaluate, reevaluate};
    use crate::repeat::sequential::UntilCondition;

    fn plan() -> WorkPlan {
        serde_json::from_value(json!({
            "_type": "WORK_PLAN",
            "definition_id": {
                "_type": "DEFINITION_ID",
                "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.until.v1.0.0"
            },
            "name": {"_type": "DV_TEXT", "value": "until"},
            "archetype_node_id": "id1",
            "original_language": {
                "_type": "Terminology_code",
                "terminology_id": "ISO_639-1",
                "code_string": "en"
            },
            "subject_kind": "individual",
            "context": [
                {"_type": "LOCAL_VARIABLE", "name": "lactate", "type": "Double",
                 "patient_derived": true},
                {"_type": "LOCAL_VARIABLE", "name": "pain", "type": "Integer",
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

    fn repeat(until: Option<Value>) -> RepeatSpec {
        let mut repeat = json!({
            "_type": "REPEAT_SPEC",
            "max_count": 10,
            "parallel": false,
            "instance_is_focus": false
        });
        if let Some(until) = until {
            repeat["until_condition"] = until;
        }
        serde_json::from_value(repeat).unwrap()
    }

    fn inline(expression: &str) -> Value {
        json!({
            "_type": "BOOLEAN_CONTEXT_EXPRESSION",
            "expression": expression,
            "type": "Boolean"
        })
    }

    fn value(variable: &str, state: &str, value: Option<Value>) -> ContextValue {
        let mut json = json!({
            "_type": "CONTEXT_VALUE",
            "work_plan_execution": {"_type": "HIER_OBJECT_ID",
                "value": "6f1c2d3e-0000-4000-8000-000000000001"},
            "variable": variable,
            "state": state,
            "as_of": {"_type": "Iso8601_date_time", "value": "2027-01-04T12:00:00Z"}
        });
        if let Some(value) = value {
            json["value"] = value;
        }
        serde_json::from_value(json).unwrap()
    }

    fn until(expression: &str, values: &[ContextValue]) -> UntilCondition {
        let values: Vec<&ContextValue> = values.iter().collect();
        evaluate(&plan(), &repeat(Some(inline(expression))), &values).unwrap()
    }

    #[test]
    fn a_repeat_with_no_until_condition_has_none_to_evaluate() {
        assert_eq!(
            UntilCondition::NotSet,
            evaluate(&plan(), &repeat(None), &[]).unwrap()
        );
    }

    #[test]
    fn a_true_condition_ends_the_repeat() {
        let lactate = value("lactate", "present", Some(json!(1.5)));
        assert_eq!(UntilCondition::True, until("$lactate < 2.0", &[lactate]));
    }

    #[test]
    fn a_false_condition_lets_the_next_iteration_start() {
        let lactate = value("lactate", "present", Some(json!(3.5)));
        assert_eq!(UntilCondition::NotTrue, until("$lactate < 2.0", &[lactate]));
    }

    #[test]
    fn a_condition_over_data_not_recorded_is_absent_driven_and_counts_as_not_true() {
        assert_eq!(
            UntilCondition::NotTrue,
            until("$lactate < 2.0", &[]),
            "a variable with no stored value is absent"
        );
        let absent = value("lactate", "absent", None);
        assert_eq!(UntilCondition::NotTrue, until("$lactate < 2.0", &[absent]));
    }

    #[test]
    fn a_condition_over_a_value_that_could_not_be_determined_is_unknown() {
        let unknown = value("lactate", "unknown", None);
        assert_eq!(
            UntilCondition::Unknown,
            until("$lactate < 2.0", std::slice::from_ref(&unknown))
        );
        assert_eq!(
            UntilCondition::Unknown,
            until("$lactate < 2.0 or $pain > 3", &[unknown]),
            "an unknown variable makes the result unknown even beside an absent one"
        );
    }

    #[test]
    fn a_variable_the_condition_does_not_read_does_not_classify_it() {
        let unknown = value("pain", "unknown", None);
        assert_eq!(UntilCondition::NotTrue, until("$lactate < 2.0", &[unknown]));
    }

    #[test]
    fn a_library_until_condition_is_refused() {
        let library = Some(json!({
            "_type": "BOOLEAN_CONTEXT_EXPRESSION",
            "library_ref": {"_type": "MODULE_ID", "value": "org.example::sepsis.v1.0.0"},
            "expression_name": "resolved",
            "type": "Boolean"
        }));
        assert!(matches!(
            evaluate(&plan(), &repeat(library), &[]),
            Err(UntilError::Library)
        ));
    }

    #[test]
    fn a_present_value_with_no_value_is_refused() {
        let broken = value("lactate", "present", None);
        assert!(matches!(
            evaluate(&plan(), &repeat(Some(inline("$lactate < 2.0"))), &[&broken]),
            Err(UntilError::State { .. })
        ));
    }

    #[test]
    fn a_change_re_evaluates_only_a_condition_that_reads_it() {
        let repeat = repeat(Some(inline("$lactate < 2.0")));
        let lactate = value("lactate", "present", Some(json!(1.5)));
        assert_eq!(
            Some(UntilCondition::True),
            reevaluate(&plan(), &repeat, "lactate", &[&lactate]).unwrap()
        );
        assert_eq!(
            None,
            reevaluate(&plan(), &repeat, "pain", &[&lactate]).unwrap(),
            "a variable the condition does not read re-evaluates nothing"
        );
    }

    #[test]
    fn a_re_evaluation_classifies_as_the_first_evaluation_does() {
        let repeat = repeat(Some(inline("$lactate < 2.0")));
        let unknown = value("lactate", "unknown", None);
        assert_eq!(
            Some(UntilCondition::Unknown),
            reevaluate(&plan(), &repeat, "lactate", &[&unknown]).unwrap()
        );
        let absent = value("lactate", "absent", None);
        assert_eq!(
            Some(UntilCondition::NotTrue),
            reevaluate(&plan(), &repeat, "lactate", &[&absent]).unwrap()
        );
    }
}
