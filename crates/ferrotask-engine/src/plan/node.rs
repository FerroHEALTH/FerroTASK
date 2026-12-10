// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One view over every kind of plan item in a task plan's definition: its
//! `repeat_spec`, its `wait_spec` and its members, in definition order.
//!
//! The definition model has nine group classes, the four branch classes
//! among them, and two task classes, each carrying the `PLAN_ITEM`
//! attributes of TP §6.2.2 itself; [`Node`] reads them through one shape.

use openehr_proc::v1_7::task_planning::definition::adhoc_branch::AdhocBranch;
use openehr_proc::v1_7::task_planning::definition::condition_branch::ConditionBranch;
use openehr_proc::v1_7::task_planning::definition::decision_branch::DecisionBranch;
use openehr_proc::v1_7::task_planning::definition::event_branch::EventBranch;
use openehr_proc::v1_7::task_planning::definition::execution_type::ExecutionType;
use openehr_proc::v1_7::task_planning::definition::plan_item::PlanItem;
use openehr_proc::v1_7::task_planning::definition::task_group::TaskGroup;
use openehr_proc::v1_7::task_planning::definition::task_repeat::TaskRepeat;
use openehr_proc::v1_7::task_planning::definition::task_wait::TaskWait;

/// A plan item of any class.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Node<'a> {
    /// A `PLAN_ITEM` member of a group or branch.
    Item(&'a PlanItem),
    /// A task plan's top-level group, or a group nested as a member.
    Group(&'a TaskGroup),
    /// An `ADHOC_BRANCH` of an `ADHOC_GROUP`.
    Adhoc(&'a AdhocBranch),
    /// A `CONDITION_BRANCH` of a `CONDITION_GROUP`.
    Condition(&'a ConditionBranch),
    /// A `DECISION_BRANCH` of a `DECISION_GROUP`.
    Decision(&'a DecisionBranch),
    /// An `EVENT_BRANCH` of an `EVENT_GROUP`.
    Event(&'a EventBranch),
}

impl<'a> Node<'a> {
    /// Returns the item's `repeat_spec` and `wait_spec`.
    pub(crate) fn timing(self) -> (Option<&'a TaskRepeat>, Option<&'a TaskWait>) {
        let of = |repeat: &'a Option<TaskRepeat>, wait: &'a Option<TaskWait>| {
            (repeat.as_ref(), wait.as_ref())
        };
        match self {
            Self::Item(PlanItem::DispatchableTask(t)) => of(&t.repeat_spec, &t.wait_spec),
            Self::Item(PlanItem::PerformableTask(t)) => of(&t.repeat_spec, &t.wait_spec),
            Self::Item(PlanItem::TaskGroup(group)) | Self::Group(group) => match group {
                TaskGroup::AdhocBranch(g) => of(&g.repeat_spec, &g.wait_spec),
                TaskGroup::AdhocGroup(g) => of(&g.repeat_spec, &g.wait_spec),
                TaskGroup::ConditionBranch(g) => of(&g.repeat_spec, &g.wait_spec),
                TaskGroup::ConditionGroup(g) => of(&g.repeat_spec, &g.wait_spec),
                TaskGroup::DecisionBranch(g) => of(&g.repeat_spec, &g.wait_spec),
                TaskGroup::DecisionGroup(g) => of(&g.repeat_spec, &g.wait_spec),
                TaskGroup::EventBranch(g) => of(&g.repeat_spec, &g.wait_spec),
                TaskGroup::EventGroup(g) => of(&g.repeat_spec, &g.wait_spec),
                TaskGroup::TaskGroup(g) => of(&g.repeat_spec, &g.wait_spec),
            },
            Self::Adhoc(b) => of(&b.repeat_spec, &b.wait_spec),
            Self::Condition(b) => of(&b.repeat_spec, &b.wait_spec),
            Self::Decision(b) => of(&b.repeat_spec, &b.wait_spec),
            Self::Event(b) => of(&b.repeat_spec, &b.wait_spec),
        }
    }

    /// Reports whether every member starts when the item is reached: the
    /// members of a parallel group, and the branches of a choice group, which
    /// are all on offer when the group is reached (TP §6.3.2, §6.7).
    pub(crate) fn starts_members_together(self) -> bool {
        let parallel = |kind: &Option<ExecutionType>| matches!(kind, Some(ExecutionType::Parallel));
        match self {
            Self::Item(PlanItem::DispatchableTask(_) | PlanItem::PerformableTask(_)) => false,
            Self::Item(PlanItem::TaskGroup(group)) | Self::Group(group) => match group {
                TaskGroup::AdhocGroup(_)
                | TaskGroup::ConditionGroup(_)
                | TaskGroup::DecisionGroup(_)
                | TaskGroup::EventGroup(_) => true,
                TaskGroup::AdhocBranch(g) => parallel(&g.execution_type),
                TaskGroup::ConditionBranch(g) => parallel(&g.execution_type),
                TaskGroup::DecisionBranch(g) => parallel(&g.execution_type),
                TaskGroup::EventBranch(g) => parallel(&g.execution_type),
                TaskGroup::TaskGroup(g) => parallel(&g.execution_type),
            },
            Self::Adhoc(b) => parallel(&b.execution_type),
            Self::Condition(b) => parallel(&b.execution_type),
            Self::Decision(b) => parallel(&b.execution_type),
            Self::Event(b) => parallel(&b.execution_type),
        }
    }

    /// Returns the item's members in definition order; a task has none.
    pub(crate) fn members(self) -> Vec<Node<'a>> {
        let items =
            |members: &'a Option<Vec<PlanItem>>| members.iter().flatten().map(Node::Item).collect();
        match self {
            Self::Item(PlanItem::DispatchableTask(_) | PlanItem::PerformableTask(_)) => Vec::new(),
            Self::Item(PlanItem::TaskGroup(group)) | Self::Group(group) => match group {
                TaskGroup::AdhocBranch(g) => items(&g.members),
                TaskGroup::ConditionBranch(g) => items(&g.members),
                TaskGroup::DecisionBranch(g) => items(&g.members),
                TaskGroup::EventBranch(g) => items(&g.members),
                TaskGroup::TaskGroup(g) => items(&g.members),
                TaskGroup::AdhocGroup(g) => g.members.iter().flatten().map(Node::Adhoc).collect(),
                TaskGroup::ConditionGroup(g) => {
                    g.members.iter().flatten().map(Node::Condition).collect()
                }
                TaskGroup::DecisionGroup(g) => {
                    g.members.iter().flatten().map(Node::Decision).collect()
                }
                TaskGroup::EventGroup(g) => g.members.iter().flatten().map(Node::Event).collect(),
            },
            Self::Adhoc(b) => items(&b.members),
            Self::Condition(b) => items(&b.members),
            Self::Decision(b) => items(&b.members),
            Self::Event(b) => items(&b.members),
        }
    }
}
