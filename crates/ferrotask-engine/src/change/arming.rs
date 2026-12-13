// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The watches an item arms when it is reached (PROC 2.0.0 draft, "Data
//! requirements and change detection").
//!
//! The engine watches each requirement of an `on_change` variable that a
//! waiting condition of a reached item reads: a precondition or state
//! trigger of its `start`, the condition or a state trigger of its `exit`,
//! a guard of a `condition` or `value` choice, and its repeat's
//! `until_condition`. [`conditions`] names those conditions of an item and
//! [`arming`] the watch each requirement they read through a watched
//! variable needs, keyed by archetype id and, when given, template id. The
//! store arms them in the item's scope and disarms them when it is left.

use openehr_proc::draft::proc_2_0::definition::boolean_context_expression::BooleanContextExpression;
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::plan_event::PlanEvent;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

use crate::arm::Specs;
use crate::change::watch::{Refresh, WatchError};
use crate::condition::armed;
use crate::condition::outcome::OutcomeError;
use crate::phase::repeat_of;

/// One watch to arm: a requirement of a watched variable a waiting
/// condition reads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Arming {
    /// The variable read again on a matching change.
    pub variable: String,
    /// The requirement's archetype id.
    pub archetype_id: String,
    /// The requirement's template id, when it names one.
    pub template_id: Option<String>,
}

/// Why the watches of an item cannot be named.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ArmingError {
    /// A variable's refresh policy is refused.
    #[error(transparent)]
    Refresh(#[from] WatchError),
    /// A condition does not compile.
    #[error("a waiting condition does not compile")]
    Condition(#[source] OutcomeError),
}

fn triggers(events: Option<&Vec<PlanEvent>>) -> impl Iterator<Item = &BooleanContextExpression> {
    events
        .into_iter()
        .flatten()
        .filter_map(|event| match event {
            PlanEvent::StateTrigger(trigger) => Some(&trigger.condition),
            _ => None,
        })
}

fn of_start(start: Option<&StartSpec>) -> impl Iterator<Item = &BooleanContextExpression> {
    start.into_iter().flat_map(|start| {
        start
            .preconditions
            .iter()
            .flatten()
            .chain(triggers(start.events.as_ref()))
    })
}

fn of_exit(exit: Option<&ExitSpec>) -> impl Iterator<Item = &BooleanContextExpression> {
    exit.into_iter().flat_map(|exit| {
        exit.condition
            .as_deref()
            .into_iter()
            .chain(triggers(exit.events.as_ref()))
    })
}

/// The conditions of `item` that wait on data.
///
/// They are its start's preconditions and state triggers, its exit's
/// condition and state triggers, the guards of a choice group's branches,
/// and its repeat's `until_condition`.
#[must_use]
pub fn conditions(item: &PlanItem) -> Vec<&BooleanContextExpression> {
    let specs = Specs::of(item);
    let mut found: Vec<&BooleanContextExpression> =
        of_start(specs.start).chain(of_exit(specs.exit)).collect();
    if let PlanItem::ChoiceGroup(group) = item {
        for branch in &group.branches {
            found.extend(branch.condition.as_deref());
            found.extend(branch.value_constraint.as_deref());
        }
    }
    if let Some(until) = repeat_of(item).and_then(|repeat| repeat.until_condition.as_deref()) {
        found.push(until);
    }
    found
}

/// The watches `conditions` need in `plan`.
///
/// There is one per requirement of each external variable read by a query
/// or a non-decision system call, whose `refresh` is `on_change`, that a
/// condition reads, in variable and requirement order.
///
/// # Errors
///
/// Returns [`ArmingError::Refresh`] for a refresh policy outside its set
/// and [`ArmingError::Condition`] for a condition that does not compile.
pub fn arming(
    plan: &WorkPlan,
    conditions: &[&BooleanContextExpression],
) -> Result<Vec<Arming>, ArmingError> {
    let mut found = Vec::new();
    if conditions.is_empty() {
        return Ok(found);
    }
    for (index, variable) in plan.context.iter().flatten().enumerate() {
        let ContextVariable::ExternalVariable(variable) = variable else {
            continue;
        };
        if matches!(
            variable.populating_call,
            Call::SystemCall(SystemCall::DecisionCall(_))
        ) {
            continue;
        }
        let Some(requirements) = variable.data_requirements.as_deref() else {
            continue;
        };
        if Refresh::of(variable, &format!("/context/{index}"))? != Refresh::Change {
            continue;
        }
        let mut read = false;
        for condition in conditions {
            if armed::reads(plan, condition, &variable.name).map_err(ArmingError::Condition)? {
                read = true;
                break;
            }
        }
        if read {
            found.extend(requirements.iter().map(|requirement| Arming {
                variable: variable.name.clone(),
                archetype_id: requirement.archetype_id.clone(),
                template_id: requirement.template_id.clone(),
            }));
        }
    }
    Ok(found)
}
