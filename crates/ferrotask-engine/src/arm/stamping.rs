// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timers a stamped plan arms, and the gate and plan they are armed under.

use super::{Appointments, ArmError, RecordTimers, Specs, Timeline, arm, instant};
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;

/// The timers of each task plan in `plans` that started.
pub(super) fn plan_timers(
    plans: &[TaskPlanExecution],
    definition: &WorkPlan,
    timeline: &Timeline,
    appointments: &dyn Appointments,
) -> Result<Vec<RecordTimers>, ArmError> {
    let mut armed = Vec::new();
    for plan in plans {
        let (Some(start), Some(spec)) = (
            plan.start_time.as_deref(),
            definition.plans.iter().find(|spec| spec.id == plan.plan_id),
        ) else {
            continue;
        };
        let timers = arm(
            &Specs::of_plan(spec),
            instant(start)?,
            timeline,
            appointments,
        )?;
        if !timers.timers.is_empty() {
            armed.push(RecordTimers {
                record: plan.uid.clone(),
                timers: timers.timers,
                branches: Vec::new(),
            });
        }
    }
    Ok(armed)
}

/// The gate of the first iteration of the scheduled sequential repeat
/// `item_id` reached at `at`, if it is one.
pub(super) fn first_gate(
    definition: &WorkPlan,
    item_id: &str,
    iteration: Option<i32>,
    at: Timestamp,
    timeline: &Timeline,
) -> Result<Option<Timestamp>, ArmError> {
    let (Some(1), Some(item)) = (iteration, crate::phase::plan_item(definition, item_id)) else {
        return Ok(None);
    };
    let Some(repeat) = crate::phase::repeat_of(item) else {
        return Ok(None);
    };
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC: a schedule gives the iterations' start times, so the
    // first iteration starts at the first schedule instant too.
    crate::repeat::sequential::first(repeat, at, timeline).map_err(|error| match error {
        crate::repeat::sequential::SequentialError::Schedule(fault) => ArmError::Schedule(fault),
        _ => ArmError::Range,
    })
}

/// The plan id of the task plan execution `plan_execution` among `plans`.
pub(super) fn plan_of(
    plans: &[TaskPlanExecution],
    plan_execution: &HierObjectId,
) -> Option<String> {
    plans
        .iter()
        .find(|plan| &plan.uid == plan_execution)
        .map(|plan| plan.plan_id.clone())
}
