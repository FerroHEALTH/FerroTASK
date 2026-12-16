// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timing specs of a plan item, found by its id through the groups that
//! hold it.

use super::Specs;
use openehr_proc::draft::proc_2_0::definition::choice_kind::ChoiceKind;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::task_plan::TaskPlan;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

impl<'a> Specs<'a> {
    /// The timing members of `item`.
    #[must_use]
    pub fn of(item: &'a PlanItem) -> Self {
        macro_rules! specs {
            ($item:expr) => {
                Self {
                    start: $item.start.as_deref(),
                    exit: $item.exit.as_deref(),
                    timeout: $item.timeout.as_deref(),
                    branches: None,
                }
            };
        }
        match item {
            PlanItem::ChoiceGroup(item) => Self {
                branches: (item.choice_kind == ChoiceKind::Event).then_some(&*item.branches),
                ..specs!(item)
            },
            PlanItem::DecisionTask(item) => specs!(item),
            PlanItem::ExternalRequestTask(item) => specs!(item),
            PlanItem::HandOffTask(item) => specs!(item),
            PlanItem::PerformableTask(item) => specs!(item),
            PlanItem::SubPlanTask(item) => specs!(item),
            PlanItem::SystemRequestTask(item) => specs!(item),
            PlanItem::TaskGroup(item) => Self::of_group(item),
        }
    }

    /// The timing members of the task group `group`.
    #[must_use]
    pub fn of_group(group: &'a TaskGroup) -> Self {
        Self {
            start: group.start.as_deref(),
            exit: group.exit.as_deref(),
            timeout: group.timeout.as_deref(),
            branches: None,
        }
    }

    /// The timing members of the task plan `plan`.
    #[must_use]
    pub fn of_plan(plan: &'a TaskPlan) -> Self {
        Self {
            start: plan.start.as_deref(),
            exit: plan.exit.as_deref(),
            timeout: plan.timeout.as_deref(),
            branches: None,
        }
    }

    /// The timing members of the item `item_id` of the task plan `plan_id`
    /// of `definition`.
    #[must_use]
    pub fn find(definition: &'a WorkPlan, plan_id: &str, item_id: &str) -> Option<Self> {
        let plan = definition.plans.iter().find(|plan| plan.id == plan_id)?;
        in_group(&plan.body, item_id)
    }
}

/// The timing members of `item_id` within `group`, the group included.
pub(super) fn in_group<'a>(group: &'a TaskGroup, item_id: &str) -> Option<Specs<'a>> {
    if group.id == item_id {
        return Some(Specs::of_group(group));
    }
    let discretionary = group
        .discretionary_items
        .iter()
        .flatten()
        .map(|discretionary| &*discretionary.item);
    group
        .members
        .iter()
        .chain(discretionary)
        .find_map(|member| in_item(member, item_id))
}

pub(super) fn in_item<'a>(item: &'a PlanItem, item_id: &str) -> Option<Specs<'a>> {
    match item {
        PlanItem::TaskGroup(group) => in_group(group, item_id),
        PlanItem::ChoiceGroup(choice) if choice.id != item_id => choice
            .branches
            .iter()
            .find_map(|branch| in_item(&branch.body, item_id)),
        _ => (crate::group::discretionary::item_id(item) == item_id).then(|| Specs::of(item)),
    }
}
