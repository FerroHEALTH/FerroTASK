// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The guards of a `CHOICE_GROUP` evaluated over the values an execution
//! holds (PROC 2.0.0 draft, `CHOICE_GROUP`, `CHOICE_BRANCH`, "Aggregate
//! state" and "The expression profile").
//!
//! [`evaluate`] reads what [`crate::group::choice::choose`] chooses by: for
//! `condition` each guarded branch's condition classified, for `value` the
//! selector's value and each guarded branch's `value_constraint` evaluated
//! with `selected` bound to it, and for `event` and `performer` the branch
//! the caller says occurred first or a performer chose. It also returns the
//! origin of what the guards read, which decides whether the choice is
//! proposed ([`crate::group::choice::effect`]).

use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
use openehr_proc::draft::proc_2_0::definition::choice_kind::ChoiceKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;

use crate::condition::armed::Basis;
use crate::condition::compile::{Condition, ConditionError, EvaluationError};
use crate::condition::context::{PlanContext, PlanContextError};
use crate::condition::outcome::{self, BindError, OutcomeError};
use crate::condition::values::ValueError;
use crate::group::Classification;
use crate::group::choice::{Guards, Selector};

/// The name a value choice binds the selector's value to
/// (`CHOICE_BRANCH.value_constraint`).
pub const SELECTED: &str = "selected";

/// Guards that cannot be evaluated.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GuardError {
    /// A guard or the selector cannot be evaluated.
    #[error("a guard of the choice cannot be evaluated")]
    Outcome(#[from] OutcomeError),
    /// The plan context with `selected` cannot be built.
    #[error("the context of the value constraints cannot be built")]
    Context(#[source] PlanContextError),
    /// The selector does not compile.
    #[error("the selector does not compile")]
    Selector(#[source] ConditionError),
    /// The selector does not evaluate.
    #[error("the selector does not evaluate")]
    Evaluation(#[source] EvaluationError),
    /// The selector's value cannot be bound as `selected`.
    #[error("the selector's value cannot be bound")]
    Selected(#[source] ValueError),
    /// The group has a `choice_kind` outside its set, or no selector for a
    /// value choice.
    #[error("the group's guards do not fit its choice_kind")]
    Kind,
}

/// The guards of a choice and the basis of the data they read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guarded {
    /// The outcomes the choice reads.
    pub guards: Guards,
    /// The patient-derived variables a guard or the selector reads, with
    /// the origin the confirmation rule reads.
    pub basis: Basis,
}

/// Evaluates the guards of `group` in `plan` over `values`.
///
/// `occurred` is the id of the branch whose event occurred first, for an
/// `event` choice, and `chosen` the branch a performer chose, for a
/// `performer` choice.
///
/// # Errors
///
/// Returns a [`GuardError`] for a guard, a selector or a constraint that
/// cannot be compiled or evaluated, and a group whose guards do not fit its
/// kind.
pub fn evaluate(
    plan: &WorkPlan,
    group: &ChoiceGroup,
    values: &[&ContextValue],
    occurred: Option<&str>,
    chosen: Option<&str>,
) -> Result<Guarded, GuardError> {
    match &group.choice_kind {
        ChoiceKind::Condition => {
            let mut outcomes = Vec::new();
            let mut basis = Basis::workflow();
            for branch in group
                .branches
                .iter()
                .filter(|branch| branch.is_default != Some(true))
            {
                let condition = branch.condition.as_deref().ok_or(GuardError::Kind)?;
                let (context, compiled) = outcome::compile(plan, condition)?;
                basis.join(Basis::read_by(&context, &compiled));
                let (bound, states) =
                    outcome::bind(&context, values).map_err(OutcomeError::from)?;
                let holds = compiled.holds(&bound).map_err(OutcomeError::Evaluation)?;
                outcomes.push(outcome::classification(holds, &compiled, &context, &states));
            }
            Ok(Guarded {
                guards: Guards::Condition(outcomes),
                basis,
            })
        }
        ChoiceKind::Value => value(plan, group, values),
        ChoiceKind::Event => Ok(Guarded {
            guards: Guards::Event(occurred.map(str::to_owned)),
            basis: Basis::workflow(),
        }),
        ChoiceKind::Performer => Ok(Guarded {
            guards: Guards::Performer(chosen.map(str::to_owned)),
            basis: Basis::workflow(),
        }),
        ChoiceKind::Other(_) => Err(GuardError::Kind),
    }
}

/// The guards of a `value` choice: the selector's value and, when it is
/// present, each guarded branch's `value_constraint` with `selected` bound
/// to it.
fn value(
    plan: &WorkPlan,
    group: &ChoiceGroup,
    values: &[&ContextValue],
) -> Result<Guarded, GuardError> {
    let selector = group.selector.as_deref().ok_or(GuardError::Kind)?;
    let (expression, library) = (
        selector.expression.as_deref(),
        selector.library_ref.is_some(),
    );
    if library {
        return Err(OutcomeError::Library.into());
    }
    let source = expression.ok_or(OutcomeError::NoExpression)?;
    let context = PlanContext::of(plan).map_err(GuardError::Context)?;
    let compiled = Condition::compile(source, &context).map_err(GuardError::Selector)?;
    let mut basis = Basis::read_by(&context, &compiled);
    let (bound, states) = outcome::bind(&context, values).map_err(OutcomeError::from)?;
    let Some(selected) = compiled
        .evaluate(&bound)
        .map_err(|error| GuardError::Evaluation(EvaluationError::Eval(error)))?
    else {
        let selector = match outcome::classification(None, &compiled, &context, &states) {
            Classification::AbsentDriven => Selector::AbsentDriven,
            _ => Selector::Unknown,
        };
        return Ok(Guarded {
            guards: Guards::Value(selector),
            basis,
        });
    };
    let with = PlanContext::with(plan, &[(SELECTED, compiled.ty().clone(), basis.origin)])
        .map_err(GuardError::Context)?;
    let mut outcomes = Vec::new();
    for branch in group
        .branches
        .iter()
        .filter(|branch| branch.is_default != Some(true))
    {
        let constraint = branch.value_constraint.as_deref().ok_or(GuardError::Kind)?;
        let source = constraint
            .expression
            .as_deref()
            .ok_or(OutcomeError::NoExpression)?;
        if constraint.library_ref.is_some() {
            return Err(OutcomeError::Library.into());
        }
        let condition =
            Condition::compile_boolean(source, &with).map_err(OutcomeError::Expression)?;
        // NOTE: no specification governs this: our own design; `selected` is the selector's value, whose variables the basis already names.
        let mut read = Basis::read_by(&with, &condition);
        read.variables.retain(|name| name != SELECTED);
        basis.join(read);
        let (mut bound, states) = outcome::bind(&with, values).map_err(OutcomeError::from)?;
        bound
            .set(SELECTED, selected.clone())
            .map_err(GuardError::Selected)?;
        let holds = condition.holds(&bound).map_err(OutcomeError::Evaluation)?;
        outcomes.push(outcome::classification(holds, &condition, &with, &states));
    }
    Ok(Guarded {
        guards: Guards::Value(Selector::Present(outcomes)),
        basis,
    })
}

/// Keeps a stored-value refusal typed when it reaches the guards.
impl From<BindError> for GuardError {
    fn from(error: BindError) -> Self {
        Self::Outcome(OutcomeError::Bind(error))
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
    )]

    use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
    use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
    use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
    use serde_json::{Value, json};

    use super::evaluate;
    use crate::condition::context::Origin;
    use crate::group::Classification;
    use crate::group::choice::{self, Choice, Guards, Selector};

    fn task(id: &str) -> Value {
        json!({
            "_type": "PERFORMABLE_TASK",
            "id": id,
            "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": id},
            "required": true
        })
    }

    fn plan() -> WorkPlan {
        serde_json::from_value(json!({
            "_type": "WORK_PLAN",
            "definition_id": {
                "_type": "DEFINITION_ID",
                "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.choice.v1.0.0"
            },
            "name": {"_type": "DV_TEXT", "value": "choice"},
            "archetype_node_id": "id1",
            "original_language": {
                "_type": "Terminology_code",
                "terminology_id": "ISO_639-1",
                "code_string": "en"
            },
            "subject_kind": "individual",
            "context": [
                {"_type": "LOCAL_VARIABLE", "name": "lactate", "type": "Real",
                 "patient_derived": true},
                {"_type": "LOCAL_VARIABLE", "name": "ward", "type": "Integer",
                 "patient_derived": false}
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
                    "ordering": "sequential",
                    "join": "all",
                    "members": [task("a")]
                }
            }]
        }))
        .unwrap()
    }

    fn inline(expression: &str) -> Value {
        json!({
            "_type": "CONTEXT_EXPRESSION",
            "expression": expression,
            "type": "Boolean"
        })
    }

    fn group(kind: &str, branches: &[Value], selector: Option<Value>) -> ChoiceGroup {
        let mut group = json!({
            "_type": "CHOICE_GROUP",
            "id": "pick",
            "archetype_node_id": "id4",
            "name": {"_type": "DV_TEXT", "value": "pick"},
            "required": true,
            "choice_kind": kind,
            "branches": branches,
            "override": "allowed",
            "confirmation": "required"
        });
        if let Some(selector) = selector {
            group["selector"] = selector;
        }
        serde_json::from_value(group).unwrap()
    }

    fn branch(id: &str, guard: Option<(&str, Value)>, default: bool) -> Value {
        let mut branch = json!({
            "_type": "CHOICE_BRANCH",
            "id": id,
            "is_default": default,
            "body": task(&format!("{id}_task"))
        });
        if let Some((name, guard)) = guard {
            branch[name] = guard;
        }
        branch
    }

    fn value(variable: &str, state: &str, value: Option<Value>) -> ContextValue {
        let mut json = json!({
            "_type": "CONTEXT_VALUE",
            "uid": {"_type": "HIER_OBJECT_ID",
                "value": "6f1c2d3e-0000-4000-8000-000000000001::v"},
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

    #[test]
    fn a_condition_choice_reads_each_guard_and_its_origin() {
        let group = group(
            "condition",
            &[
                branch("high", Some(("condition", inline("$lactate > 4.0"))), false),
                branch("ward_two", Some(("condition", inline("$ward = 2"))), false),
                branch("other", None, true),
            ],
            None,
        );
        let high = value("lactate", "present", Some(json!(2.0)));
        let ward = value("ward", "present", Some(json!(2)));
        let guarded = evaluate(&plan(), &group, &[&high, &ward], None, None).unwrap();
        assert_eq!(
            Guards::Condition(vec![Classification::False, Classification::True]),
            guarded.guards
        );
        assert_eq!(
            Origin::Patient,
            guarded.basis.origin,
            "lactate is patient-derived"
        );
        assert_eq!(
            Choice::Branch("ward_two".to_owned()),
            choice::choose(&group, &guarded.guards).unwrap()
        );
        let unknown = value("lactate", "unknown", None);
        let guarded = evaluate(&plan(), &group, &[&unknown, &ward], None, None).unwrap();
        assert_eq!(
            Choice::Wait,
            choice::choose(&group, &guarded.guards).unwrap(),
            "an unknown guard before a true one waits"
        );
    }

    #[test]
    fn a_value_choice_binds_the_selector_as_selected() {
        let selector = json!({
            "_type": "CONTEXT_EXPRESSION",
            "expression": "$ward",
            "type": "Integer"
        });
        let group = group(
            "value",
            &[
                branch(
                    "one",
                    Some(("value_constraint", inline("$selected = 1"))),
                    false,
                ),
                branch(
                    "two",
                    Some(("value_constraint", inline("$selected = 2"))),
                    false,
                ),
                branch("other", None, true),
            ],
            Some(selector),
        );
        let ward = value("ward", "present", Some(json!(2)));
        let guarded = evaluate(&plan(), &group, &[&ward], None, None).unwrap();
        assert_eq!(
            Guards::Value(Selector::Present(vec![
                Classification::False,
                Classification::True
            ])),
            guarded.guards
        );
        assert_eq!(Origin::Workflow, guarded.basis.origin);
        let guarded = evaluate(&plan(), &group, &[], None, None).unwrap();
        assert_eq!(Guards::Value(Selector::AbsentDriven), guarded.guards);
        assert_eq!(
            Choice::Branch("other".to_owned()),
            choice::choose(&group, &guarded.guards).unwrap(),
            "an absent selector takes the default"
        );
    }

    #[test]
    fn an_event_or_performer_choice_takes_what_the_caller_says() {
        let performer = group(
            "performer",
            &[branch("a", None, false), branch("b", None, false)],
            None,
        );
        let guarded = evaluate(&plan(), &performer, &[], None, None).unwrap();
        assert_eq!(Guards::Performer(None), guarded.guards);
        assert_eq!(
            Choice::Wait,
            choice::choose(&performer, &guarded.guards).unwrap()
        );
        let guarded = evaluate(&plan(), &performer, &[], None, Some("b")).unwrap();
        assert_eq!(
            Choice::Branch("b".to_owned()),
            choice::choose(&performer, &guarded.guards).unwrap()
        );
    }
}
