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

mod ending {
    use super::*;

    #[test]
    fn cancel_ends_the_execution_and_its_open_plans() {
        let ended = end_with(&Ending::Cancel, &[]).unwrap();
        assert_eq!(ExecutionStatus::Cancelled, ended.execution.status);
        assert_eq!(Some(Box::new(at())), ended.execution.termination_time);
        assert_eq!(None, ended.execution.replaced_by);
        assert_eq!(1, ended.plans.len(), "the completed plan stays as it is");
        assert_eq!(uid(801), ended.plans[0].uid);
        assert_eq!(ExecutionStatus::Cancelled, ended.plans[0].status);
        assert_eq!(Some(Box::new(at())), ended.plans[0].end_time);
        let statuses: Vec<_> = ended
            .events
            .iter()
            .map(|event| {
                let event = json(event);
                (event["target"].clone(), event["change"]["status"].clone())
            })
            .collect();
        assert_eq!(
            vec![
                (uid_json(&uid(801)), serde_json::json!("cancelled")),
                (uid_json(&uid(700)), serde_json::json!("cancelled")),
            ],
            statuses,
            "the plans first, the work plan execution last"
        );
    }

    #[test]
    fn abandon_ends_the_execution_abandoned() {
        let ended = end_with(&Ending::Abandon, &[]).unwrap();
        assert_eq!(ExecutionStatus::Abandoned, ended.execution.status);
        assert_eq!(ExecutionStatus::Abandoned, ended.plans[0].status);
    }

    #[test]
    fn a_planned_execution_is_cancelled() {
        let caller = caller(Source::Performer);
        let at = at();
        let ended = end(
            &execution(ExecutionStatus::Planned),
            &[],
            &[],
            &Ending::Cancel,
            &Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
            &mut || uid(1),
        )
        .unwrap();
        assert_eq!(ExecutionStatus::Cancelled, ended.execution.status);
    }

    #[test]
    fn tasks_nobody_started_are_cancelled_under_every_ending() {
        let planned = task(1, "a", TaskState::Planned);
        let available = task(2, "b", TaskState::Available);
        for ending in [Ending::Cancel, Ending::Abandon, Ending::Replace(uid(3))] {
            let ended = end_with(
                &ending,
                &[
                    open(&planned, Work::Person),
                    open(&available, Work::Dispatch),
                ],
            )
            .unwrap();
            assert_eq!(
                vec![
                    (uid(1), TaskTransition::Cancel, TaskState::Cancelled),
                    (uid(2), TaskTransition::Cancel, TaskState::Cancelled),
                ],
                moves(&ended),
                "{ending:?}"
            );
            assert!(
                ended
                    .tasks
                    .iter()
                    .all(|task| task.state == TaskState::Cancelled
                        && task.end_time == Some(Box::new(at())))
            );
        }
    }

    #[test]
    fn a_persons_started_task_is_held_with_the_endings_outcome() {
        for (ending, outcome) in [
            (Ending::Cancel, TaskTransition::Cancel),
            (Ending::Abandon, TaskTransition::Abandon),
            (Ending::Replace(uid(3)), TaskTransition::Cancel),
        ] {
            for state in [TaskState::Underway, TaskState::Suspended] {
                let started = task(1, "give_fluids", state.clone());
                let ended = end_with(&ending, &[open(&started, Work::Person)]).unwrap();
                assert_eq!(0, moves(&ended).len(), "the task does not move");
                assert_eq!(0, ended.tasks.len());
                assert_eq!(1, ended.holds.len());
                let hold = &ended.holds[0];
                assert_eq!(uid(501), hold.uid);
                assert_eq!(uid(700), hold.work_plan_execution);
                assert_eq!(uid(1), hold.task_execution);
                assert_eq!(HoldCause::ExecutionEnd, hold.cause);
                assert_eq!(outcome, hold.outcome, "{ending:?} {state:?}");
                assert_eq!(HoldState::Open, hold.state);
                assert_eq!(None, hold.hold_until);
                assert_eq!(at(), hold.created_time);
            }
        }
    }

    #[test]
    fn a_hold_is_recorded_as_hold_opened_naming_it() {
        let started = task(1, "give_fluids", TaskState::Underway);
        let ended = end_with(&Ending::Cancel, &[open(&started, Work::Person)]).unwrap();
        let event = json(&ended.events[0]);
        assert_eq!("RECORD_EVENT", event["_type"]);
        assert_eq!(uid_json(&uid(501)), event["target"]);
        assert_eq!("HOLD", event["change"]["_type"]);
        assert_eq!("open", event["change"]["state"]);
        assert_eq!(uid_json(&uid(1)), event["change"]["task_execution"]);
    }

    #[test]
    fn a_callback_wait_is_cancelled_at_once_and_its_target_told() {
        let waiting = TaskExecution {
            correlation_id: Some("corr-1".to_owned()),
            ..task(1, "lab_order", TaskState::Underway)
        };
        for ending in [Ending::Cancel, Ending::Abandon] {
            let ended = end_with(&ending, &[open(&waiting, Work::Dispatch)]).unwrap();
            let ExecutionEvent::DispatchEvent(sent) = ended.events[0].event() else {
                panic!("{:?}", ended.events[0]);
            };
            assert_eq!(DispatchKind::CancelSent, sent.kind);
            assert_eq!("corr-1", sent.correlation_id);
            assert_eq!(
                vec![(uid(1), TaskTransition::Cancel, TaskState::Cancelled)],
                moves(&ended),
                "{ending:?}"
            );
            assert_eq!(0, ended.holds.len());
        }
    }

    #[test]
    fn a_callback_wait_with_no_correlation_id_is_refused() {
        let waiting = task(1, "lab_order", TaskState::Underway);
        assert_eq!(
            Err(EndError::NoCorrelation(uid(1))),
            end_with(&Ending::Cancel, &[open(&waiting, Work::Dispatch)])
        );
    }

    #[test]
    fn a_sub_plan_task_takes_its_plans_status() {
        let sub_plan = task(1, "escalate", TaskState::Underway);
        for (ending, verb, to) in [
            (Ending::Cancel, TaskTransition::Cancel, TaskState::Cancelled),
            (
                Ending::Abandon,
                TaskTransition::Abandon,
                TaskState::Abandoned,
            ),
            (
                Ending::Replace(uid(3)),
                TaskTransition::Abandon,
                TaskState::Abandoned,
            ),
        ] {
            let ended = end_with(&ending, &[open(&sub_plan, Work::SubPlan)]).unwrap();
            assert_eq!(vec![(uid(1), verb, to)], moves(&ended), "{ending:?}");
        }
    }

    #[test]
    fn a_started_decision_task_is_cancelled_under_every_ending() {
        let deciding = task(1, "score", TaskState::Underway);
        for ending in [Ending::Cancel, Ending::Abandon, Ending::Replace(uid(3))] {
            let ended = end_with(&ending, &[open(&deciding, Work::Decision)]).unwrap();
            assert_eq!(
                vec![(uid(1), TaskTransition::Cancel, TaskState::Cancelled)],
                moves(&ended),
                "{ending:?}"
            );
        }
    }

    #[test]
    fn every_event_names_the_caller() {
        let planned = task(1, "a", TaskState::Planned);
        let started = task(2, "b", TaskState::Underway);
        let ended = end_with(
            &Ending::Cancel,
            &[open(&planned, Work::Person), open(&started, Work::Person)],
        )
        .unwrap();
        assert_eq!(
            4,
            ended.events.len(),
            "a move, a hold, a plan and the execution"
        );
        let actor = serde_json::to_value(caller(Source::Performer).actor).unwrap();
        for event in &ended.events {
            let event = json(event);
            assert_eq!(
                (
                    &serde_json::json!("performer"),
                    &actor,
                    &serde_json::json!(at().value)
                ),
                (&event["source"], &event["actor"], &event["time"]["value"])
            );
        }
    }

    #[test]
    fn an_ended_execution_is_not_ended_again() {
        let caller = caller(Source::Performer);
        let at = at();
        for status in [
            ExecutionStatus::Completed,
            ExecutionStatus::Cancelled,
            ExecutionStatus::Abandoned,
            ExecutionStatus::Failed,
            ExecutionStatus::EnteredInError,
        ] {
            let got = end(
                &execution(status.clone()),
                &[],
                &[],
                &Ending::Abandon,
                &Act {
                    caller: &caller,
                    at: &at,
                    reason: None,
                },
                &mut || uid(1),
            );
            assert_eq!(Err(EndError::Ended(status)), got);
        }
    }

    #[test]
    fn a_status_outside_the_set_is_refused() {
        let caller = caller(Source::Performer);
        let at = at();
        let got = end(
            &execution(ExecutionStatus::Other("paused".to_owned())),
            &[],
            &[],
            &Ending::Cancel,
            &Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
            &mut || uid(1),
        );
        assert_eq!(Err(EndError::NotAStatus("paused".to_owned())), got);
    }

    #[test]
    fn a_terminal_task_given_as_open_is_refused() {
        let done = task(1, "a", TaskState::Completed);
        assert_eq!(
            Err(EndError::NotOpen(uid(1))),
            end_with(&Ending::Cancel, &[open(&done, Work::Person)])
        );
    }
}

mod replacing {
    use super::*;

    fn request<'a>(
        old: &'a WorkPlanExecution,
        tasks: &'a [OpenTask<'a>],
        definition: &'a WorkPlan,
        caller: &'a Caller,
        at: &'a Iso8601DateTime,
    ) -> Replace<'a> {
        Replace {
            old,
            plans: &[],
            tasks,
            definition,
            parameters: &[],
            loaded: Loaded::Usable,
            concept: Concept::Same,
            manifest: None,
            modules: None,
            uid: uid(710),
            history_head: uid(711),
            act: Act {
                caller,
                at,
                reason: None,
            },
        }
    }

    /// The newer version, with the parameters `crate::phase::plain` declares.
    fn declaring() -> WorkPlan {
        let mut plan = crate::phase::plain();
        plan.definition_id = DefinitionId {
            value: NEWER.to_owned(),
        };
        plan
    }

    /// The newer version, declaring no parameter.
    fn newer() -> WorkPlan {
        WorkPlan {
            context: None,
            ..declaring()
        }
    }

    #[test]
    fn replace_abandons_the_old_execution_and_names_the_new() {
        let old = execution(ExecutionStatus::Active);
        let (definition, caller, at) = (newer(), caller(Source::Performer), at());
        let replaced = replace(&request(&old, &[], &definition, &caller, &at), &mut || {
            uid(1)
        })
        .unwrap();
        assert_eq!(ExecutionStatus::Abandoned, replaced.old.execution.status);
        assert_eq!(Some(uid(710)), replaced.old.execution.replaced_by);
        let event = json(replaced.old.events.last().unwrap());
        assert_eq!(uid_json(&uid(700)), event["target"]);
        assert_eq!(uid_json(&uid(710)), event["change"]["replaced_by"]);
    }

    #[test]
    fn the_new_execution_starts_planned_for_the_same_subject_naming_the_old() {
        let old = execution(ExecutionStatus::Active);
        let (definition, caller, at) = (newer(), caller(Source::Performer), at());
        let replaced = replace(&request(&old, &[], &definition, &caller, &at), &mut || {
            uid(1)
        })
        .unwrap();
        let new = &replaced.new;
        assert_eq!(uid(710), new.uid);
        assert_eq!(definition.definition_id, new.definition);
        assert_eq!(ExecutionStatus::Planned, new.status);
        assert_eq!(Some(uid(700)), new.replaces);
        assert_eq!((&old.subject, &old.ehr_id), (&new.subject, &new.ehr_id));
        assert_eq!(old.time_zone, new.time_zone);
        assert_eq!(uid(711), new.history_head);
        assert_eq!(None, new.activation_time);
        assert_eq!(1, replaced.created.len(), "no parameter, no value event");
        let created = json(&replaced.created[0]);
        assert_eq!(uid_json(&uid(710)), created["target"]);
        assert_eq!(uid_json(&uid(700)), created["change"]["replaces"]);
        assert_eq!("planned", created["change"]["status"]);
    }

    #[test]
    fn the_old_executions_started_work_is_held_with_outcome_cancel() {
        let old = execution(ExecutionStatus::Active);
        let started = task(1, "give_fluids", TaskState::Underway);
        let tasks = [open(&started, Work::Person)];
        let (definition, caller, at) = (newer(), caller(Source::Performer), at());
        let replaced = replace(
            &request(&old, &tasks, &definition, &caller, &at),
            &mut || uid(2),
        )
        .unwrap();
        assert_eq!(TaskTransition::Cancel, replaced.old.holds[0].outcome);
    }

    #[test]
    fn a_definition_not_loaded_is_refused() {
        let old = execution(ExecutionStatus::Active);
        let (definition, caller, at) = (newer(), caller(Source::Performer), at());
        let request = Replace {
            loaded: Loaded::No,
            ..request(&old, &[], &definition, &caller, &at)
        };
        assert_eq!(
            Err(ReplaceError::NotLoaded),
            replace(&request, &mut || uid(1))
        );
    }

    #[test]
    fn a_definition_neither_published_nor_a_candidate_is_refused() {
        let old = execution(ExecutionStatus::Active);
        let (definition, caller, at) = (newer(), caller(Source::Performer), at());
        let request = Replace {
            loaded: Loaded::NotUsable,
            ..request(&old, &[], &definition, &caller, &at)
        };
        assert_eq!(
            Err(ReplaceError::NotUsable),
            replace(&request, &mut || uid(1))
        );
    }

    #[test]
    fn a_definition_of_another_concept_is_refused() {
        let old = execution(ExecutionStatus::Active);
        let (definition, caller, at) = (newer(), caller(Source::Performer), at());
        let request = Replace {
            concept: Concept::Other,
            ..request(&old, &[], &definition, &caller, &at)
        };
        assert_eq!(
            Err(ReplaceError::ConceptDiffers),
            replace(&request, &mut || uid(1))
        );
    }

    #[test]
    fn the_version_the_execution_runs_is_refused() {
        let old = execution(ExecutionStatus::Active);
        let definition = WorkPlan {
            definition_id: old.definition.clone(),
            ..newer()
        };
        let (caller, at) = (caller(Source::Performer), at());
        assert_eq!(
            Err(ReplaceError::SameVersion),
            replace(&request(&old, &[], &definition, &caller, &at), &mut || {
                uid(1)
            })
        );
    }

    #[test]
    fn an_ended_execution_is_not_replaced() {
        let old = execution(ExecutionStatus::Completed);
        let (definition, caller, at) = (newer(), caller(Source::Performer), at());
        assert_eq!(
            Err(ReplaceError::End(EndError::Ended(
                ExecutionStatus::Completed
            ))),
            replace(&request(&old, &[], &definition, &caller, &at), &mut || {
                uid(1)
            })
        );
    }
    /// Replaces an active execution with `declaring ()`, supplying `parameters`.
    fn replace_supplying(parameters: &[Supplied]) -> Result<Replaced, ReplaceError> {
        let old = execution(ExecutionStatus::Active);
        let (definition, caller, at) = (declaring(), caller(Source::Performer), at());
        replace(
            &Replace {
                parameters,
                ..request(&old, &[], &definition, &caller, &at)
            },
            &mut || uid(1),
        )
    }

    // NOTE: PROC 2.0.0 draft, "Running executions and new definition versions": the new execution starts from its beginning, so it takes its parameters as create_execution does.
    #[test]
    fn a_supplied_parameter_is_a_value_of_the_new_execution_and_a_set_event() {
        let replaced = replace_supplying(&[crate::phase::volume()]).unwrap();
        assert_eq!(
            vec![(
                crate::phase::volume().name,
                Some(Box::new(crate::phase::volume().value))
            )],
            replaced
                .values
                .iter()
                .map(|value| (value.variable.clone(), value.value.clone()))
                .collect::<Vec<_>>()
        );
        assert!(
            replaced
                .values
                .iter()
                .all(|value| value.work_plan_execution == uid(710)),
            "each value is the new execution's"
        );
        let event = json(&replaced.created[1]);
        assert_eq!(uid_json(&replaced.values[0].uid), event["target"]);
        assert_eq!("CONTEXT_VALUE", event["change"]["_type"]);
        assert_eq!("target_volume", event["change"]["variable"]);
        assert_eq!(None, event["change"].get("value"), "never the value");
        assert_eq!(2, replaced.created.len());
    }

    #[test]
    fn an_optional_parameter_left_out_is_left_to_its_default() {
        let replaced = replace_supplying(&[crate::phase::volume()]).unwrap();
        assert_eq!(vec!["rate".to_owned()], replaced.defaults);
    }

    #[test]
    fn a_missing_mandatory_parameter_is_refused() {
        assert_eq!(
            Err(ReplaceError::Parameter(CreateError::Missing(
                "target_volume".to_owned()
            ))),
            replace_supplying(&[])
        );
    }

    #[test]
    fn an_ill_typed_parameter_is_refused() {
        let parameters = [Supplied {
            r#type: "String".to_owned(),
            ..crate::phase::volume()
        }];
        assert_eq!(
            Err(ReplaceError::Parameter(CreateError::IllTyped {
                name: "target_volume".to_owned(),
                expected: "Integer".to_owned(),
                found: "String".to_owned(),
            })),
            replace_supplying(&parameters)
        );
    }

    #[test]
    fn an_undeclared_parameter_is_refused() {
        let parameters = [
            crate::phase::volume(),
            Supplied {
                name: "flow".to_owned(),
                ..crate::phase::volume()
            },
        ];
        assert_eq!(
            Err(ReplaceError::Parameter(CreateError::Unknown(
                "flow".to_owned()
            ))),
            replace_supplying(&parameters)
        );
    }

    #[test]
    fn a_parameter_supplied_twice_is_refused() {
        let parameters = [crate::phase::volume(), crate::phase::volume()];
        assert_eq!(
            Err(ReplaceError::Parameter(CreateError::Twice(
                "target_volume".to_owned()
            ))),
            replace_supplying(&parameters)
        );
    }
}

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
