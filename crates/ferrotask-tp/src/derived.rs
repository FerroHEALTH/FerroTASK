// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The plan items of a work plan and the variables a loader derives as
//! patient-derived (PROC 2.0.0 draft, "Plan data context", "Patient-derived
//! variables").
//!
//! [`each_item`] visits every plan item of a work plan, a discretionary
//! item and a choice branch's body included. [`patient_derived`] gives the
//! names of the patient-derived variables: an external variable read
//! through data requirements or a decision call, a variable a decision
//! call's `output_map` writes, a repeat's `instance_variable` bound to a
//! patient focus, a variable whose `initial` or `default` reads one of
//! them, and a variable declared `patient_derived = True`. A declared False
//! never makes a variable less patient-derived than the derivation gives.
//! [`dependencies`] gives the definitions a definition references.

use std::collections::BTreeSet;

use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

/// The `id`, `repeat` and `start` of a plan item.
#[must_use]
pub fn head(item: &PlanItem) -> (&str, Option<&RepeatSpec>, Option<&StartSpec>) {
    match item {
        PlanItem::ChoiceGroup(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
        PlanItem::DecisionTask(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
        PlanItem::ExternalRequestTask(item) => {
            (&item.id, item.repeat.as_deref(), item.start.as_deref())
        }
        PlanItem::HandOffTask(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
        PlanItem::PerformableTask(item) => {
            (&item.id, item.repeat.as_deref(), item.start.as_deref())
        }
        PlanItem::SubPlanTask(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
        PlanItem::SystemRequestTask(item) => {
            (&item.id, item.repeat.as_deref(), item.start.as_deref())
        }
        PlanItem::TaskGroup(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
    }
}

/// Visits every plan item of `plan`, depth first: each task plan's body
/// and its members, a discretionary item and each choice branch's body.
pub fn each_item<'a>(plan: &'a WorkPlan, visit: &mut dyn FnMut(&'a PlanItem)) {
    fn group<'a>(group: &'a TaskGroup, visit: &mut dyn FnMut(&'a PlanItem)) {
        let discretionary = group
            .discretionary_items
            .iter()
            .flatten()
            .map(|discretionary| &*discretionary.item);
        for member in group.members.iter().chain(discretionary) {
            within(member, visit);
        }
    }
    fn within<'a>(item: &'a PlanItem, visit: &mut dyn FnMut(&'a PlanItem)) {
        visit(item);
        match item {
            PlanItem::TaskGroup(inner) => group(inner, visit),
            PlanItem::ChoiceGroup(choice) => {
                for branch in &choice.branches {
                    within(&branch.body, visit);
                }
            }
            _ => {}
        }
    }
    for task_plan in &plan.plans {
        group(&task_plan.body, visit);
    }
}

/// Returns `dependencies ()` of `definition`: every definition it references
/// through `TASK.definition_ref` and `HAND_OFF_TASK.target_definition`,
/// without repeats (PROC 2.0.0 draft, "`PROC_DEFINITION` class").
///
/// A `TASK_DEFINITION` holds no task, so it has none.
#[must_use]
pub fn dependencies(definition: &ProcDefinition) -> BTreeSet<&str> {
    let mut named = BTreeSet::new();
    if let ProcDefinition::WorkPlan(plan) = definition {
        each_item(plan, &mut |item| {
            let (reference, target) = match item {
                PlanItem::PerformableTask(task) => (task.definition_ref.as_ref(), None),
                PlanItem::SubPlanTask(task) => (task.definition_ref.as_ref(), None),
                PlanItem::DecisionTask(task) => (task.definition_ref.as_ref(), None),
                PlanItem::HandOffTask(task) => (
                    task.definition_ref.as_ref(),
                    task.target_definition.as_ref(),
                ),
                PlanItem::ExternalRequestTask(task) => (task.definition_ref.as_ref(), None),
                PlanItem::SystemRequestTask(task) => (task.definition_ref.as_ref(), None),
                PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => (None, None),
            };
            named.extend(
                reference
                    .into_iter()
                    .chain(target)
                    .map(|id| id.value.as_str()),
            );
        });
    }
    named
}

/// The names of the variables of `plan` that are patient-derived, where
/// `reads` gives the variable names an inline expression reads.
#[must_use]
pub fn patient_derived(
    plan: &WorkPlan,
    reads: &dyn Fn(&str) -> BTreeSet<String>,
) -> BTreeSet<String> {
    let context = plan.context.as_deref().unwrap_or_default();
    let mut derived: BTreeSet<String> = context
        .iter()
        .filter(|variable| declared(variable))
        .map(|variable| name(variable).to_owned())
        .collect();
    each_item(plan, &mut |item| {
        if let PlanItem::DecisionTask(task) = item
            && let Some(call) = &task.call
        {
            let written = call.output_map.iter().flatten();
            derived.extend(written.filter_map(|mapping| mapping.variable.clone()));
        }
        if let Some(repeat) = head(item).1
            && repeat.instance_is_focus == Some(true)
        {
            derived.extend(repeat.instance_variable.clone());
        }
    });
    let initial: Vec<(&str, BTreeSet<String>)> = context
        .iter()
        .filter_map(|variable| {
            let expression: &ContextExpression = match variable {
                ContextVariable::LocalVariable(v) => v.initial.as_deref()?,
                ContextVariable::ParameterVariable(v) => v.default.as_deref()?,
                ContextVariable::ExternalVariable(_) => return None,
            };
            Some((name(variable), reads(expression.expression.as_deref()?)))
        })
        .collect();
    // NOTE: PROC 2.0.0 draft, "Patient-derived variables": a value read from a patient-derived variable is patient-derived, to a fixed point.
    loop {
        let before = derived.len();
        for (variable, read) in &initial {
            if read.iter().any(|name| derived.contains(name)) {
                derived.insert((*variable).to_owned());
            }
        }
        if derived.len() == before {
            return derived;
        }
    }
}

/// Whether `variable` is patient-derived by its own declaration: `True`
/// written, or an external variable read through data requirements or a
/// decision call.
#[must_use]
pub fn declared(variable: &ContextVariable) -> bool {
    match variable {
        ContextVariable::ParameterVariable(v) => v.patient_derived == Some(true),
        ContextVariable::LocalVariable(v) => v.patient_derived == Some(true),
        ContextVariable::ExternalVariable(v) => {
            v.patient_derived == Some(true)
                || v.data_requirements.is_some()
                || matches!(v.populating_call, Call::DecisionCall(_))
        }
    }
}

/// The name of `variable`.
fn name(variable: &ContextVariable) -> &str {
    match variable {
        ContextVariable::ParameterVariable(v) => &v.name,
        ContextVariable::LocalVariable(v) => &v.name,
        ContextVariable::ExternalVariable(v) => &v.name,
    }
}
