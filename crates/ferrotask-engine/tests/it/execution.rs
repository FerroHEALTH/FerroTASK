// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution operations of the PROC 2.0.0 draft: `retry` ("Retry"),
//! `cancel_execution` and `abandon_execution` ("Ending an execution") and
//! `replace_execution` ("Running executions and new definition versions"),
//! one case per rule and per refusal of "Execution operations" and "Task
//! operations".

use ferrotask_engine::execution::{
    Act, Attempt, Caller, Concept, EndError, Ended, Ending, Loaded, OpenTask, Replace,
    ReplaceError, Retry, RetryError, Source, Work, end, replace, retry,
};
use ferrotask_engine::lifecycle::{Commits, Enclosing, RetryRefusal};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;

const WORK_PLAN: &str = "org.example.ward::openEHR-PROC-WORK_PLAN.sepsis_bundle.v1.2.0";
const NEWER: &str = "org.example.ward::openEHR-PROC-WORK_PLAN.sepsis_bundle.v1.3.0";

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

fn caller(source: Source) -> Caller {
    Caller {
        source,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

/// A task execution of item `item` in state `state`, number 1, in group 900.
fn task(n: u32, item: &str, state: TaskState) -> TaskExecution {
    TaskExecution {
        uid: uid(n),
        plan_execution: uid(800),
        item_id: item.to_owned(),
        execution_number: 1,
        iteration: Some(2),
        parent: Some(uid(900)),
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        state,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        owner: None,
        business_status: None,
        priority: None,
        correlation_id: None,
        entries: None,
        reported_entries: None,
        decision_result: None,
        started_execution: None,
    }
}

fn execution(status: ExecutionStatus) -> WorkPlanExecution {
    WorkPlanExecution {
        uid: uid(700),
        definition: DefinitionId {
            value: WORK_PLAN.to_owned(),
        },
        manifest: None,
        modules: None,
        subject_kind: SubjectKind::Individual,
        subject: Box::new(PartyProxy::PartySelf(PartySelf { external_ref: None })),
        ehr_id: Some(uid(701)),
        time_zone: "Europe/Amsterdam".to_owned(),
        encounter: None,
        based_on: None,
        part_of: None,
        replaces: None,
        replaced_by: None,
        status,
        created_time: at(),
        activation_time: None,
        timeline_origin: None,
        termination_time: None,
        history_head: uid(702),
    }
}

fn plan(n: u32, status: ExecutionStatus) -> TaskPlanExecution {
    TaskPlanExecution {
        uid: uid(n),
        work_plan_execution: uid(700),
        plan_id: format!("plan{n}"),
        execution_number: 1,
        started_by: None,
        performer: None,
        status,
        start_time: None,
        end_time: None,
    }
}

fn open(execution: &TaskExecution, work: Work) -> OpenTask<'_> {
    OpenTask {
        execution,
        work,
        commits: Commits::NotToEhr,
    }
}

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

/// The task transitions an end recorded, as (task, verb, from, to).
fn moves(ended: &Ended) -> Vec<(HierObjectId, TaskTransition, TaskState, TaskState)> {
    ended
        .events
        .iter()
        .filter_map(|event| match event {
            ExecutionEvent::TaskTransitionEvent(event) => match event.as_ref() {
                TaskTransitionEvent::TaskTransitionEvent(data) => Some((
                    data.item_execution.clone(),
                    data.transition.clone().unwrap(),
                    data.from_state.clone().unwrap(),
                    data.to_state.clone(),
                )),
                TaskTransitionEvent::ItemExecutionCreatedEvent(_) => None,
            },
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
        let event = &retried.event;
        assert_eq!(uid(99), event.item_execution);
        assert_eq!(Some(old.uid.clone()), event.retry_of);
        assert_eq!(TaskState::Planned, event.to_state);
        assert_eq!(
            (None, None),
            (event.from_state.clone(), event.transition.clone())
        );
        assert!(!event.is_group);
        assert_eq!(EventSource::Performer, event.source);
        assert_eq!(Some(Box::new(caller.actor.clone())), event.actor);
        assert_eq!(at, event.time);
    }

    #[test]
    fn a_systems_retry_is_recorded_as_a_service() {
        let old = task(1, "draw_blood", TaskState::Cancelled);
        let (caller, at) = (caller(Source::Service), at());
        let retried = retry(&retry_of(&old, &caller, &at)).unwrap();
        assert_eq!(EventSource::Service, retried.event.source);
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
            .map(|event| match event {
                ExecutionEvent::ExecutionStatusEvent(event) => match event.as_ref() {
                    ExecutionStatusEvent::ExecutionStatusEvent(data) => (
                        data.target.clone(),
                        data.from_status.clone(),
                        data.to_status.clone(),
                    ),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            vec![
                (
                    uid(801),
                    Some(ExecutionStatus::Active),
                    ExecutionStatus::Cancelled
                ),
                (
                    uid(700),
                    Some(ExecutionStatus::Active),
                    ExecutionStatus::Cancelled
                ),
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
                    (
                        uid(1),
                        TaskTransition::Cancel,
                        TaskState::Planned,
                        TaskState::Cancelled
                    ),
                    (
                        uid(2),
                        TaskTransition::Cancel,
                        TaskState::Available,
                        TaskState::Cancelled
                    ),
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
        let ExecutionEvent::StructureEvent(event) = &ended.events[0] else {
            panic!("{:?}", ended.events[0]);
        };
        assert_eq!(StructureEventKind::HoldOpened, event.kind);
        assert_eq!(Some(uid(501)), event.record);
        assert_eq!(Some(uid(1)), event.item_execution);
        assert_eq!(Some("give_fluids".to_owned()), event.item_id);
    }

    #[test]
    fn a_callback_wait_is_cancelled_at_once_and_its_target_told() {
        let waiting = TaskExecution {
            correlation_id: Some("corr-1".to_owned()),
            ..task(1, "lab_order", TaskState::Underway)
        };
        for ending in [Ending::Cancel, Ending::Abandon] {
            let ended = end_with(&ending, &[open(&waiting, Work::Dispatch)]).unwrap();
            let ExecutionEvent::DispatchEvent(sent) = &ended.events[0] else {
                panic!("{:?}", ended.events[0]);
            };
            assert_eq!(DispatchKind::CancelSent, sent.kind);
            assert_eq!("corr-1", sent.correlation_id);
            assert_eq!(uid(1), sent.task_execution);
            assert_eq!(
                vec![(
                    uid(1),
                    TaskTransition::Cancel,
                    TaskState::Underway,
                    TaskState::Cancelled
                )],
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
            assert_eq!(
                vec![(uid(1), verb, TaskState::Underway, to)],
                moves(&ended),
                "{ending:?}"
            );
        }
    }

    #[test]
    fn a_started_decision_task_is_cancelled_under_every_ending() {
        let deciding = task(1, "score", TaskState::Underway);
        for ending in [Ending::Cancel, Ending::Abandon, Ending::Replace(uid(3))] {
            let ended = end_with(&ending, &[open(&deciding, Work::Decision)]).unwrap();
            assert_eq!(
                vec![(
                    uid(1),
                    TaskTransition::Cancel,
                    TaskState::Underway,
                    TaskState::Cancelled
                )],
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
        let actor = Some(Box::new(caller(Source::Performer).actor));
        for event in &ended.events {
            let (source, who, time) = match event {
                ExecutionEvent::TaskTransitionEvent(event) => match event.as_ref() {
                    TaskTransitionEvent::TaskTransitionEvent(data) => {
                        (&data.source, &data.actor, &data.time)
                    }
                    other @ TaskTransitionEvent::ItemExecutionCreatedEvent(_) => {
                        panic!("{other:?}")
                    }
                },
                ExecutionEvent::StructureEvent(data) => (&data.source, &data.actor, &data.time),
                ExecutionEvent::ExecutionStatusEvent(event) => match event.as_ref() {
                    ExecutionStatusEvent::ExecutionStatusEvent(data) => {
                        (&data.source, &data.actor, &data.time)
                    }
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            };
            assert_eq!(
                (&EventSource::Performer, &actor, &at()),
                (source, who, time)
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
        definition: &'a DefinitionId,
        caller: &'a Caller,
        at: &'a Iso8601DateTime,
    ) -> Replace<'a> {
        Replace {
            old,
            plans: &[],
            tasks,
            definition,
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

    fn newer() -> DefinitionId {
        DefinitionId {
            value: NEWER.to_owned(),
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
        let Some(ExecutionEvent::ExecutionStatusEvent(event)) = replaced.old.events.last() else {
            panic!("{:?}", replaced.old.events);
        };
        let ExecutionStatusEvent::ExecutionStatusEvent(data) = event.as_ref() else {
            panic!("{event:?}");
        };
        assert_eq!(Some(uid(710)), data.related_execution);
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
        assert_eq!(definition, new.definition);
        assert_eq!(ExecutionStatus::Planned, new.status);
        assert_eq!(Some(uid(700)), new.replaces);
        assert_eq!((&old.subject, &old.ehr_id), (&new.subject, &new.ehr_id));
        assert_eq!(old.time_zone, new.time_zone);
        assert_eq!(uid(711), new.history_head);
        assert_eq!(None, new.activation_time);
        let created = &replaced.created;
        assert_eq!(uid(710), created.target);
        assert_eq!(Some(uid(700)), created.replaces);
        assert_eq!(Some(uid(700)), created.related_execution);
        assert_eq!(None, created.from_status);
        assert_eq!(ExecutionStatus::Planned, created.to_status);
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
        let definition = old.definition.clone();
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
        assert_eq!(EventSource::System, made.event.source);
        assert_eq!(None, made.event.actor);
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
