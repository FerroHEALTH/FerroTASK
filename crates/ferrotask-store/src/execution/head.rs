// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The columns an item execution's row keeps beside its record: its head,
//! and whether it names a patient. No specification governs the store: our
//! own design.

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;

/// Whether an item execution names a patient: a `focus`, an `ehr_id`, or
/// entries a task committed or a dispatch target reported.
pub(crate) fn names_a_patient(item: &ItemExecution) -> bool {
    match item {
        ItemExecution::GroupExecution(group) => group.focus.is_some() || group.ehr_id.is_some(),
        ItemExecution::TaskExecution(task) => {
            task.focus.is_some()
                || task.ehr_id.is_some()
                || task.entries.is_some()
                || task.reported_entries.is_some()
        }
    }
}

/// The uid, plan execution, state and parent of an item execution.
pub(crate) struct ItemHead<'a> {
    pub(crate) uid: &'a HierObjectId,
    pub(crate) plan_execution: &'a HierObjectId,
    pub(super) is_group: bool,
    pub(crate) item_id: &'a str,
    pub(crate) execution_number: i32,
    pub(super) parent: Option<&'a HierObjectId>,
    pub(super) retry_of: Option<&'a HierObjectId>,
    pub(super) state: &'a TaskState,
}

pub(crate) fn item_head(item: &ItemExecution) -> ItemHead<'_> {
    match item {
        ItemExecution::GroupExecution(group) => ItemHead {
            uid: &group.uid,
            plan_execution: &group.plan_execution,
            is_group: true,
            item_id: &group.item_id,
            execution_number: group.execution_number,
            parent: group.parent.as_ref(),
            retry_of: group.retry_of.as_ref(),
            state: &group.state,
        },
        ItemExecution::TaskExecution(task) => ItemHead {
            uid: &task.uid,
            plan_execution: &task.plan_execution,
            is_group: false,
            item_id: &task.item_id,
            execution_number: task.execution_number,
            parent: task.parent.as_ref(),
            retry_of: task.retry_of.as_ref(),
            state: &task.state,
        },
    }
}
