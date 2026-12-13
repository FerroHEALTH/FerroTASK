// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a reach creates: the execution of each item it reaches, with the
//! task, priority and group each item gives it.

use super::{Parallel, Place, Reached, head};
use crate::execution::Act;
use crate::lifecycle::START;
use crate::perform;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::item_execution_created_event::ItemExecutionCreatedEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

/// What every item a reach creates shares: the task definitions its tasks
/// refine and the act that reaches them.
#[derive(Clone, Copy)]
pub(super) struct Reach<'a> {
    pub(super) task_definitions: &'a [TaskDefinition],
    pub(super) act: &'a Act<'a>,
}

/// What a reach of an item creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reaching {
    /// The item as execution reaches it.
    Item,
    /// Instance n of a parallel repeat.
    Instance(i32),
    /// A parallel repeat's own execution, alone.
    Repeat,
}

pub(super) fn reach_into(
    item: &PlanItem,
    place: Place<'_>,
    reaching: Reaching,
    reach: Reach<'_>,
    uid: &mut dyn FnMut() -> HierObjectId,
    reached: &mut Reached,
) {
    let (id, repeat, start) = head(item);
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC, Iterations: a parallel repeat evaluates `instances`
    // once, when the item is reached, and creates every instance then.
    if reaching == Reaching::Item && repeat.is_some_and(|repeat| repeat.parallel) {
        reached.parallel.push(Parallel {
            item_id: id.to_owned(),
            plan_execution: place.plan_execution.clone(),
            parent: place.parent.cloned(),
        });
        return;
    }
    let (iteration, number) = match reaching {
        Reaching::Item => (repeat.map(|_| 1), 1),
        Reaching::Instance(instance) => (Some(instance), instance),
        Reaching::Repeat => (None, 1),
    };
    let new = uid();
    let header = reach.act.header();
    let group = matches!(item, PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_));
    let created = ItemExecutionCreatedEvent {
        sequence: 0,
        time: header.time,
        source: header.source,
        actor: header.actor,
        reason: None,
        comment: None,
        item_execution: new.clone(),
        item_id: id.to_owned(),
        execution_number: number,
        transition: None,
        from_state: None,
        to_state: START,
        entries: None,
        proposal: None,
        plan_execution: place.plan_execution.clone(),
        is_group: group,
        iteration,
        parent: place.parent.cloned(),
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        priority: priority(item, reach.task_definitions),
        earliest_start: None,
        due_time: None,
    };
    let task = (!group).then(|| task_of(&created));
    reached
        .events
        .push(ExecutionEvent::TaskTransitionEvent(Box::new(
            TaskTransitionEvent::ItemExecutionCreatedEvent(Box::new(created)),
        )));
    if let Some(task) = task {
        reached.tasks.push(task);
        return;
    }
    reached.groups.push(GroupExecution {
        uid: new.clone(),
        plan_execution: place.plan_execution.clone(),
        item_id: id.to_owned(),
        execution_number: number,
        iteration,
        parent: place.parent.cloned(),
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        state: START,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        chosen_branch: None,
        added_items: None,
    });
    if let (PlanItem::TaskGroup(group), None, false) = (item, start, reaching == Reaching::Repeat) {
        start_group(group, place.plan_execution, &new, reach, uid, reached);
    }
}

/// The task execution in `START` that `created` creates.
pub(super) fn task_of(created: &ItemExecutionCreatedEvent) -> TaskExecution {
    TaskExecution {
        uid: created.item_execution.clone(),
        plan_execution: created.plan_execution.clone(),
        item_id: created.item_id.clone(),
        execution_number: created.execution_number,
        iteration: created.iteration,
        parent: created.parent.clone(),
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        state: START,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        owner: None,
        business_status: None,
        priority: created.priority.clone(),
        correlation_id: None,
        entries: None,
        reported_entries: None,
        decision_result: None,
        started_execution: None,
    }
}

/// The `priority` a task execution of `item` starts with: the item's own,
/// else the one of the task definition among `task_definitions` it
/// refines; `None` for a group.
pub(super) fn priority(
    item: &PlanItem,
    task_definitions: &[TaskDefinition],
) -> Option<Box<DvCodedText>> {
    let own = match item {
        PlanItem::PerformableTask(task) => task.priority.as_ref(),
        PlanItem::SubPlanTask(task) => task.priority.as_ref(),
        PlanItem::DecisionTask(task) => task.priority.as_ref(),
        PlanItem::HandOffTask(task) => task.priority.as_ref(),
        PlanItem::ExternalRequestTask(task) => task.priority.as_ref(),
        PlanItem::SystemRequestTask(task) => task.priority.as_ref(),
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => return None,
    };
    // NOTE: PROC 2.0.0 draft, TASK_EXECUTION.priority and the refinement rule: the task's own, else its definition's.
    own.or_else(|| {
        perform::refined(item, task_definitions).and_then(|definition| definition.priority.as_ref())
    })
    .cloned()
}

/// Reaches the first members of a task group that starts.
pub(super) fn start_group(
    group: &TaskGroup,
    plan_execution: &HierObjectId,
    execution: &HierObjectId,
    reach: Reach<'_>,
    uid: &mut dyn FnMut() -> HierObjectId,
    reached: &mut Reached,
) {
    let place = Place {
        plan_execution,
        parent: Some(execution),
    };
    let first = match group.ordering {
        GroupOrdering::Sequential => 1,
        _ => group.members.len(),
    };
    for member in group.members.iter().take(first) {
        reach_into(member, place, Reaching::Item, reach, uid, reached);
    }
}
