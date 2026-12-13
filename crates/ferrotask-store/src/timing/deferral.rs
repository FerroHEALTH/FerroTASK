// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The instant a deferred iteration of a sequential repeat ends (PROC 2.0.0
//! draft, `REPEAT_SPEC`). No specification governs the store: our own
//! design.

use ferrotask_engine::arm::{self, Appointments, ArmError, Specs, Timeline};
use jiff::Timestamp;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

/// The instant a deferral of an iteration of `item_id`, of the task plan
/// `plan_id`, reached at `reached` ends: the timeout the iteration was
/// armed with, or `None` when the item has none.
///
/// # Errors
///
/// Returns an [`ArmError`] for a timeout that does not compute.
pub(super) fn due(
    definition: &WorkPlan,
    plan_id: Option<&str>,
    item_id: &str,
    (reached, timeline): (Timestamp, &Timeline),
    appointments: &dyn Appointments,
) -> Result<Option<Timestamp>, ArmError> {
    let Some(specs) = plan_id.and_then(|plan_id| Specs::find(definition, plan_id, item_id)) else {
        return Ok(None);
    };
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC: unknown defers the iteration until it is known or the
    // item's timeout fires, which TIMEOUT_SPEC counts from the reach of the iteration's execution.
    Ok(arm::arm(
        &Specs {
            start: None,
            exit: None,
            ..specs
        },
        reached,
        timeline,
        appointments,
    )?
    .due_time)
}
