// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a reach creates: the execution of each item it reaches, with the
//! task, priority and group each item gives it.

use super::{Parallel, Place, Reached};
use crate::execution::Act;
use crate::history;
use crate::lifecycle::START;
use ferrotask_tp::derived::head;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;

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
    if reaching == Reaching::Item && repeat.is_some_and(|repeat| repeat.parallel == Some(true)) {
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
    let group = matches!(item, PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_));
    let created = ItemExecution::GroupExecution(Box::new(GroupExecution {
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
    }));
    let created = match created {
        ItemExecution::GroupExecution(execution) if !group => {
            let mut task = task_of(&execution);
            // NOTE: PROC 2.0.0 draft, "Task priority": a constant is set at creation, and an
            // expression over variables is evaluated over the context by the store's settle.
            task.priority = crate::priority::expression(item, reach.task_definitions)
                .and_then(crate::priority::constant)
                .map(Box::new);
            ItemExecution::TaskExecution(Box::new(task))
        }
        created => created,
    };
    reached
        .events
        .push(history::created(reach.act.header(), &created));
    match created {
        ItemExecution::TaskExecution(task) => {
            reached.tasks.push(*task);
            return;
        }
        ItemExecution::GroupExecution(execution) => reached.groups.push(*execution),
    }
    if let (PlanItem::TaskGroup(group), None, false) = (item, start, reaching == Reaching::Repeat) {
        start_group(group, place.plan_execution, &new, reach, uid, reached);
    }
}

/// The task execution in `START` of the item execution `created`.
pub(super) fn task_of(created: &GroupExecution) -> TaskExecution {
    TaskExecution {
        uid: created.uid.clone(),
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
        priority: None,
        priority_pinned: None,
        correlation_id: None,
        dispatch_refusal: None,
        entries: None,
        reported_entries: None,
        decision_result: None,
        started_execution: None,
    }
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
    // NOTE: PROC 2.0.0 draft, TASK_GROUP.ordering: absent is sequential.
    let first = match group
        .ordering
        .as_ref()
        .unwrap_or(&GroupOrdering::Sequential)
    {
        GroupOrdering::Sequential => 1,
        _ => group.members.len(),
    };
    for member in group.members.iter().take(first) {
        reach_into(member, place, Reaching::Item, reach, uid, reached);
    }
}
