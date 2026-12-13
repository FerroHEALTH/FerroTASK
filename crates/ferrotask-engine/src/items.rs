// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every plan item of a work plan, in the order a lookup by id searches
//! them (PROC 2.0.0 draft, "Plan items"). No specification governs the
//! order: our own design.

use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

/// Every plan item of `plan`, in the order [`crate::phase::plan_item`]
/// searches them.
///
/// That is each task plan's body members in order, an item before the items
/// it holds, and a group's members before its discretionary items.
#[must_use]
pub fn of(plan: &WorkPlan) -> Vec<&PlanItem> {
    let mut items = Vec::new();
    for task_plan in &plan.plans {
        for member in &task_plan.body.members {
            walk(member, &mut items);
        }
    }
    items
}

fn walk<'a>(item: &'a PlanItem, items: &mut Vec<&'a PlanItem>) {
    items.push(item);
    match item {
        PlanItem::TaskGroup(group) => {
            for member in &group.members {
                walk(member, items);
            }
            for discretionary in group.discretionary_items.iter().flatten() {
                walk(&discretionary.item, items);
            }
        }
        PlanItem::ChoiceGroup(group) => {
            for branch in &group.branches {
                walk(&branch.body, items);
            }
        }
        _ => {}
    }
}
