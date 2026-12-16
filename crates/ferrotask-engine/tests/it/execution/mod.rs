// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution operations of the PROC 2.0.0 draft: `retry` ("Retry"),
//! `cancel_execution` and `abandon_execution` ("Ending an execution") and
//! `replace_execution` ("Running executions and new definition versions"),
//! one case per rule and per refusal of "Execution operations" and "Task
//! operations".

use crate::fixture::{at, caller, execution, json, open, plan, task, uid, uid_json};
use ferrotask_engine::execution::{
    Act, Attempt, Caller, Concept, EndError, Ended, Ending, Loaded, OpenTask, Replace,
    ReplaceError, Replaced, Retry, RetryError, Source, Work, end, replace, retry,
};
use ferrotask_engine::lifecycle::{Enclosing, RetryRefusal};
use ferrotask_engine::phase::{CreateError, Supplied};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;

const NEWER: &str = "org.example.ward::openEHR-PROC-WORK_PLAN.sepsis_bundle.v1.3.0";

/// A retry of `old` in an active execution and an open group, number 5.
fn retry_of<'a>(old: &'a TaskExecution, caller: &'a Caller, at: &'a Iso8601DateTime) -> Retry<'a> {
    Retry {
        old,
        execution: &ExecutionStatus::Active,
        enclosing: Enclosing::Open,
        attempt: Attempt::Latest,
        number: 5,
        uid: uid(99),
        act: Act {
            caller,
            at,
            reason: None,
        },
    }
}

/// Ends the active execution 700 by `ending` with `tasks` and plans 801
/// (active) and 802 (completed).
fn end_with(ending: &Ending, tasks: &[OpenTask<'_>]) -> Result<Ended, EndError> {
    let caller = caller(Source::Performer);
    let at = at();
    let mut next = 500;
    end(
        &execution(ExecutionStatus::Active),
        &[
            plan(801, ExecutionStatus::Active),
            plan(802, ExecutionStatus::Completed),
        ],
        tasks,
        ending,
        &Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        &mut || {
            next += 1;
            uid(next)
        },
    )
}

/// The task transitions an end recorded, as (task, verb, to).
fn moves(ended: &Ended) -> Vec<(HierObjectId, TaskTransition, TaskState)> {
    ended
        .events
        .iter()
        .filter_map(|event| match event.event() {
            ExecutionEvent::TaskTransitionEvent(event) => Some((
                event.target.clone().unwrap(),
                event.transition.clone(),
                TaskState::from_wire(event.change.as_deref().unwrap()["state"].as_str().unwrap()),
            )),
            _ => None,
        })
        .collect()
}

mod retrying {
    use super::*;

    #[test]
    fn retry_creates_a_planned_execution_of_the_same_item_naming_the_old() {
        let old = TaskExecution {
            focus: None,
            ..task(1, "draw_blood", TaskState::Failed)
        };
        let (caller, at) = (caller(Source::Performer), at());
        let retried = retry(&retry_of(&old, &caller, &at)).unwrap();
        let new = &retried.execution;
        assert_eq!(TaskState::Planned, new.state);
        assert_eq!(5, new.execution_number);
        assert_eq!(Some(old.uid.clone()), new.retry_of);
        assert_eq!(old.parent, new.parent, "the same group execution");
        assert_eq!(old.item_id, new.item_id);
        assert_eq!(old.iteration, new.iteration);
        assert_eq!(old.plan_execution, new.plan_execution);
        assert_eq!(None, new.end_time);
    }

    #[test]
    fn retry_is_recorded_by_its_creation_event() {
        let old = task(1, "draw_blood", TaskState::Abandoned);
        let (caller, at) = (caller(Source::Performer), at());
        let retried = retry(&retry_of(&old, &caller, &at)).unwrap();
        let event = json(&retried.event);
        assert_eq!("RECORD_EVENT", event["_type"], "a creation names no verb");
        assert_eq!(uid_json(&uid(99)), event["target"]);
        assert_eq!(uid_json(&old.uid), event["change"]["retry_of"]);
        assert_eq!("planned", event["change"]["state"]);
        assert_eq!("TASK_EXECUTION", event["change"]["_type"]);
        assert_eq!("performer", event["source"]);
        assert_eq!(serde_json::to_value(&caller.actor).unwrap(), event["actor"]);
        assert_eq!(at.value, event["time"]["value"]);
    }

    #[test]
    fn a_systems_retry_is_recorded_as_a_service() {
        let old = task(1, "draw_blood", TaskState::Cancelled);
        let (caller, at) = (caller(Source::Service), at());
        let retried = retry(&retry_of(&old, &caller, &at)).unwrap();
        assert_eq!("service", json(&retried.event)["source"]);
    }

    #[test]
    fn a_completed_or_open_task_is_not_retried() {
        let (caller, at) = (caller(Source::Performer), at());
        for state in [
            TaskState::Completed,
            TaskState::Planned,
            TaskState::Underway,
            TaskState::EnteredInError,
        ] {
            let old = task(1, "draw_blood", state.clone());
            assert_eq!(
                Err(RetryError::Lifecycle(RetryRefusal::NotRetriable(state))),
                retry(&retry_of(&old, &caller, &at))
            );
        }
    }

    #[test]
    fn a_task_in_an_ended_group_is_not_retried() {
        let old = task(1, "draw_blood", TaskState::Failed);
        let (caller, at) = (caller(Source::Performer), at());
        let request = Retry {
            enclosing: Enclosing::Ended,
            ..retry_of(&old, &caller, &at)
        };
        assert_eq!(
            Err(RetryError::Lifecycle(RetryRefusal::EnclosingEnded)),
            retry(&request)
        );
    }

    #[test]
    fn a_suspended_execution_creates_no_retry() {
        let old = task(1, "draw_blood", TaskState::Failed);
        let (caller, at) = (caller(Source::Performer), at());
        let request = Retry {
            execution: &ExecutionStatus::Suspended,
            ..retry_of(&old, &caller, &at)
        };
        assert_eq!(Err(RetryError::Suspended), retry(&request));
    }

    #[test]
    fn an_execution_that_is_not_active_creates_no_retry() {
        let old = task(1, "draw_blood", TaskState::Failed);
        let (caller, at) = (caller(Source::Performer), at());
        for status in [
            ExecutionStatus::Planned,
            ExecutionStatus::Cancelled,
            ExecutionStatus::Completed,
        ] {
            let request = Retry {
                execution: &status,
                ..retry_of(&old, &caller, &at)
            };
            assert_eq!(Err(RetryError::NotActive(status.clone())), retry(&request));
        }
    }

    #[test]
    fn an_execution_retried_already_is_not_retried_again() {
        let old = task(1, "draw_blood", TaskState::Failed);
        let (caller, at) = (caller(Source::Performer), at());
        let request = Retry {
            attempt: Attempt::Retried,
            ..retry_of(&old, &caller, &at)
        };
        assert_eq!(Err(RetryError::Retried), retry(&request));
    }

    #[test]
    fn the_new_number_follows_the_old() {
        let old = TaskExecution {
            execution_number: 5,
            ..task(1, "draw_blood", TaskState::Failed)
        };
        let (caller, at) = (caller(Source::Performer), at());
        assert_eq!(
            Err(RetryError::Number { number: 5, old: 5 }),
            retry(&retry_of(&old, &caller, &at))
        );
    }
}

mod ending;

mod replacing;

mod entered_in_error {
    use ferrotask_engine::execution::{Recreate, recreate};
    use ferrotask_engine::lifecycle::Necessity;

    use super::*;

    fn request<'a>(
        old: &'a TaskExecution,
        required: Necessity,
        enclosing: Enclosing,
        at: &'a Iso8601DateTime,
    ) -> Recreate<'a> {
        Recreate {
            old,
            execution: &ExecutionStatus::Active,
            required,
            enclosing,
            number: 5,
            uid: uid(90),
            at,
        }
    }

    // NOTE: PROC 2.0.0 draft, "Entered in error": a required item is created again while its group is open.
    #[test]
    fn a_required_item_in_an_open_group_is_created_again_in_planned_by_the_engine() {
        let old = task(1, "draw_blood", TaskState::EnteredInError);
        let at = at();
        let made = recreate(&request(&old, Necessity::Required, Enclosing::Open, &at))
            .unwrap()
            .unwrap();
        assert_eq!(TaskState::Planned, made.execution.state);
        assert_eq!(5, made.execution.execution_number);
        assert_eq!(Some(old.uid.clone()), made.execution.retry_of);
        let event = json(&made.event);
        assert_eq!("system", event["source"]);
        assert_eq!(None, event.get("actor"));
    }

    #[test]
    fn an_optional_item_or_an_ended_group_creates_nothing() {
        let old = task(1, "draw_blood", TaskState::EnteredInError);
        let at = at();
        assert_eq!(
            None,
            recreate(&request(&old, Necessity::Optional, Enclosing::Open, &at)).unwrap()
        );
        assert_eq!(
            None,
            recreate(&request(&old, Necessity::Required, Enclosing::Ended, &at)).unwrap()
        );
    }
}
