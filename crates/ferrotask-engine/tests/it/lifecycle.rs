// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The closed transition table of `docs/architecture.md` section 7.3: Figure
//! 13 transition for transition, every state and verb pair, the engine's own
//! moves, the never-list, the by-state timeout rule, callbacks, the load
//! checks of next states and the `Initial` of the aggregate algorithms.

use std::collections::{BTreeSet, VecDeque};

use ferrotask_engine::lifecycle::{
    Aggregate, CallbackOutcome, Cause, Handler, NeverRule, NextStateRefusal, Refusal, ResumeStep,
    START, STATES, TABLE, TimeoutSource, Trigger, Verb, aggregate_state, callback,
    check_next_state, never, or_join_state, timeout, transition,
};
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::{
    self, Abandoned, Available, Cancelled, Completed, Other, Planned, Suspended, Underway,
};

/// Figure 13's sixteen transitions, listed one by one.
const FIGURE_13: [(TaskLifecycle, Verb, TaskLifecycle); 16] = [
    (Planned, Verb::Enable, Available),
    (Planned, Verb::Override, Available),
    (Planned, Verb::NotNeeded, Cancelled),
    (Planned, Verb::CantDo, Abandoned),
    (Available, Verb::Commenced, Underway),
    (Available, Verb::Done, Completed),
    (Available, Verb::NotNeeded, Cancelled),
    (Available, Verb::CantComplete, Abandoned),
    (Underway, Verb::Suspend, Suspended),
    (Suspended, Verb::Resume, Underway),
    (Suspended, Verb::CantComplete, Abandoned),
    (Underway, Verb::Finished, Completed),
    (Underway, Verb::NotNeeded, Cancelled),
    (Underway, Verb::CantComplete, Abandoned),
    (Cancelled, Verb::Retry, Available),
    (Completed, Verb::Redo, Available),
];

fn key(state: TaskLifecycle) -> i32 {
    state.value()
}

#[test]
fn the_table_is_figure_13_transition_for_transition() {
    let table: Vec<_> = TABLE.iter().map(|r| (r.from(), r.verb(), r.to())).collect();
    assert_eq!(FIGURE_13.to_vec(), table);
    let pairs: BTreeSet<_> = TABLE.iter().map(|r| (key(r.from()), r.verb())).collect();
    assert_eq!(16, pairs.len(), "one row per state and verb");
    let edges: BTreeSet<_> = TABLE.iter().map(|r| (key(r.from()), key(r.to()))).collect();
    assert_eq!(15, edges.len(), "planned to available alone has two rows");
    assert!(
        TABLE.iter().all(|r| r.to() != Planned),
        "nothing returns to planned"
    );
}

#[test]
fn every_state_and_verb_pair_is_allowed_or_refused() {
    let causes = Cause::all();
    for from in STATES {
        for verb in Verb::ALL {
            let figure = FIGURE_13.iter().find(|(f, v, _)| *f == from && *v == verb);
            let allowed: Vec<_> = causes
                .iter()
                .filter_map(|c| transition(from, verb, *c).ok())
                .collect();
            if let Some((_, _, to)) = figure {
                assert!(!allowed.is_empty(), "{from:?} {verb}: no cause admitted");
                assert!(allowed.iter().all(|s| s == to), "{from:?} {verb}");
            } else {
                assert!(allowed.is_empty(), "{from:?} {verb}");
                for cause in &causes {
                    assert_eq!(
                        Err(Refusal::NoTransition { from, verb }),
                        transition(from, verb, *cause),
                        "{from:?} {verb} {cause:?}"
                    );
                }
            }
        }
    }
}

/// The property: whatever the state, verb and cause, a move succeeds only
/// as a row of the table that admits the cause and breaks no never-list
/// rule; and every walk from the start state stays on the table's edges.
#[test]
fn no_move_outside_the_table_can_happen() {
    let causes = Cause::all();
    let mut states = STATES.to_vec();
    states.extend([Other(3), Other(-1), Other(7)]);
    for from in &states {
        for verb in Verb::ALL {
            for cause in &causes {
                match transition(*from, verb, *cause) {
                    Ok(to) => {
                        let row = TABLE
                            .iter()
                            .find(|r| r.from() == *from && r.verb() == verb)
                            .expect("a move succeeds only on a row");
                        assert_eq!(row.to(), to);
                        assert!(row.admits(*cause), "{from:?} {verb} {cause:?}");
                        assert_eq!(None, never(*cause, to), "{from:?} {verb} {cause:?}");
                    }
                    Err(Refusal::NotAState(v)) => assert_eq!(Other(v), *from),
                    Err(_) => {}
                }
            }
        }
    }

    let mut seen = BTreeSet::from([key(START)]);
    let mut walked = BTreeSet::new();
    let mut queue = VecDeque::from([START]);
    while let Some(from) = queue.pop_front() {
        for verb in Verb::ALL {
            for cause in &causes {
                if let Ok(to) = transition(from, verb, *cause) {
                    walked.insert((key(from), verb, key(to)));
                    if seen.insert(key(to)) {
                        queue.push_back(to);
                    }
                }
            }
        }
    }
    let figure: BTreeSet<_> = FIGURE_13
        .iter()
        .map(|(f, v, t)| (key(*f), *v, key(*t)))
        .collect();
    assert_eq!(
        figure, walked,
        "the walk from planned takes exactly the table"
    );
    assert_eq!(
        STATES.len(),
        seen.len(),
        "every state is reachable from planned"
    );
}

#[test]
fn every_cause_the_table_admits_keeps_the_never_list() {
    for row in TABLE {
        for cause in Cause::all() {
            if row.admits(cause) {
                assert_eq!(None, never(cause, row.to()), "{row:?} {cause:?}");
            }
        }
    }
}

#[test]
fn the_engine_takes_only_its_own_moves() {
    let engine = |from, verb| -> BTreeSet<String> {
        Cause::all()
            .into_iter()
            .filter(|c| !matches!(c, Cause::Performer | Cause::Callback))
            .filter(|c| transition(from, verb, *c).is_ok())
            .map(|c| format!("{c:?}"))
            .collect()
    };
    let set =
        |items: &[&str]| -> BTreeSet<String> { items.iter().map(|s| (*s).to_owned()).collect() };
    assert_eq!(set(&["Availability"]), engine(Planned, Verb::Enable));
    assert_eq!(set(&[]), engine(Planned, Verb::Override));
    assert_eq!(
        set(&["AutomaticDispatch"]),
        engine(Available, Verb::Commenced)
    );
    assert_eq!(set(&["UnwaitedDispatch"]), engine(Available, Verb::Done));
    assert_eq!(set(&[]), engine(Underway, Verb::Finished));
    assert_eq!(set(&[]), engine(Suspended, Verb::Resume));
    assert_eq!(
        set(&["Resume(CancelCommenced, Human)"]),
        engine(Underway, Verb::NotNeeded)
    );
    assert_eq!(
        set(&[
            "Resume(Retry, Human)",
            "Resume(Retry, PatientData)",
            "Resume(Retry, System)",
            "Resume(Retry, Time)"
        ]),
        engine(Cancelled, Verb::Retry)
    );
    for trigger in Trigger::ALL {
        assert_eq!(
            Ok(Available),
            transition(
                Completed,
                Verb::Redo,
                Cause::Resume(ResumeStep::Redo, trigger)
            )
        );
    }
    for from in [Planned, Available] {
        assert_eq!(
            Ok(Cancelled),
            transition(from, Verb::NotNeeded, Cause::XorCancellation)
        );
        for trigger in Trigger::ALL {
            assert_eq!(
                Ok(Cancelled),
                transition(
                    from,
                    Verb::NotNeeded,
                    Cause::Resume(ResumeStep::CancelUncommenced, trigger)
                )
            );
        }
    }
    assert_eq!(
        Err(Refusal::NotACause {
            from: Underway,
            verb: Verb::NotNeeded,
            cause: Cause::XorCancellation
        }),
        transition(Underway, Verb::NotNeeded, Cause::XorCancellation),
        "underway not_needed has no XOR cause"
    );
    assert_eq!(
        Ok(Abandoned),
        transition(Available, Verb::CantComplete, Cause::WithheldDispatch)
    );
}

#[test]
fn the_never_list_refuses_its_moves_by_name() {
    for trigger in [Trigger::Time, Trigger::PatientData, Trigger::System] {
        let cause = Cause::Resume(ResumeStep::CancelCommenced, trigger);
        assert_eq!(
            Err(Refusal::Never {
                from: Underway,
                verb: Verb::NotNeeded,
                cause,
                rule: NeverRule::UnattendedCancellation
            }),
            transition(Underway, Verb::NotNeeded, cause),
            "a resume on non-human input holds on a commenced task"
        );
        let cause = Cause::TaskWaitNextState(trigger);
        assert_eq!(
            Some(NeverRule::UnattendedCancellation),
            never(cause, Cancelled)
        );
    }
    assert_eq!(
        Some(NeverRule::UnattendedCancellation),
        never(Cause::Callback, Cancelled),
        "a callback never cancels"
    );
    for cause in [
        Cause::TaskWaitNextState(Trigger::PatientData),
        Cause::TimerHandler(Trigger::PatientData),
    ] {
        assert_eq!(
            Some(NeverRule::AbandonOnPatientData),
            never(cause, Abandoned)
        );
        assert!(matches!(
            transition(Planned, Verb::CantDo, cause),
            Err(Refusal::Never {
                rule: NeverRule::AbandonOnPatientData,
                ..
            })
        ));
    }
    for source in TimeoutSource::ALL {
        assert_eq!(
            Some(NeverRule::CompletionByTimeout),
            never(Cause::Timeout(source), Completed)
        );
    }
    for cause in [
        Cause::Availability,
        Cause::AutomaticDispatch,
        Cause::XorCancellation,
        Cause::WithheldDispatch,
    ] {
        assert_eq!(Some(NeverRule::EngineCompletion), never(cause, Completed));
    }
    assert_eq!(None, never(Cause::UnwaitedDispatch, Completed));
}

#[test]
fn a_timeout_moves_a_task_by_its_state_and_never_completes_it() {
    for source in [
        TimeoutSource::TaskWait,
        TimeoutSource::GroupWait,
        TimeoutSource::ChoiceGroup,
        TimeoutSource::Global,
    ] {
        assert_eq!(
            Ok(Verb::CantDo),
            timeout(Planned, source, None),
            "{source:?}"
        );
    }
    for source in [
        TimeoutSource::GroupWait,
        TimeoutSource::ChoiceGroup,
        TimeoutSource::Global,
    ] {
        assert_eq!(
            Ok(Verb::CantComplete),
            timeout(Available, source, None),
            "{source:?}"
        );
    }
    assert!(
        matches!(
            timeout(Available, TimeoutSource::TaskWait, None),
            Err(Refusal::NotACause { .. })
        ),
        "a task's own TASK_WAIT timeout meets only a planned task"
    );
    for from in [Underway, Suspended] {
        for source in [TimeoutSource::Callback, TimeoutSource::Global] {
            assert_eq!(Ok(Verb::CantComplete), timeout(from, source, None));
        }
        assert!(matches!(
            timeout(from, TimeoutSource::TaskWait, None),
            Err(Refusal::NotACause { .. })
        ));
    }
    assert_eq!(
        Ok(Verb::Suspend),
        timeout(Underway, TimeoutSource::Callback, Some(Suspended)),
        "a handler naming suspended suspends"
    );
    assert_eq!(
        Ok(Verb::CantComplete),
        timeout(Underway, TimeoutSource::Global, Some(Suspended)),
        "the global timeout always abandons"
    );
    for from in STATES {
        for source in TimeoutSource::ALL {
            let result = timeout(from, source, Some(Completed));
            assert!(
                matches!(
                    result,
                    Err(Refusal::Never {
                        rule: NeverRule::CompletionByTimeout,
                        ..
                    } | Refusal::NoEdge { .. })
                ) || (source == TimeoutSource::Global && result.is_ok()),
                "{from:?} {source:?}: {result:?}"
            );
            assert_ne!(Ok(Verb::Done), result);
            assert_ne!(Ok(Verb::Finished), result);
        }
    }
    assert!(matches!(
        timeout(Underway, TimeoutSource::Callback, Some(Cancelled)),
        Err(Refusal::Never {
            rule: NeverRule::UnattendedCancellation,
            ..
        })
    ));
    for from in [Completed, Cancelled, Abandoned] {
        assert_eq!(
            Err(Refusal::NoEdge {
                from,
                to: Abandoned
            }),
            timeout(from, TimeoutSource::Global, None)
        );
    }
}

#[test]
fn a_callback_maps_onto_the_table_and_never_chains() {
    assert_eq!(
        CallbackOutcome::Move(Verb::Finished),
        callback(Underway, Completed)
    );
    assert_eq!(
        CallbackOutcome::Move(Verb::CantComplete),
        callback(Underway, Abandoned)
    );
    assert_eq!(
        CallbackOutcome::Move(Verb::Suspend),
        callback(Underway, Suspended)
    );
    assert_eq!(
        CallbackOutcome::Move(Verb::Resume),
        callback(Suspended, Underway)
    );
    assert_eq!(
        CallbackOutcome::Move(Verb::CantComplete),
        callback(Suspended, Abandoned)
    );
    assert_eq!(
        CallbackOutcome::Same,
        callback(Underway, Underway),
        "ISM active"
    );
    assert_eq!(CallbackOutcome::NoEdge, callback(Suspended, Completed));
    assert_eq!(CallbackOutcome::NoEdge, callback(Underway, Available));
    assert_eq!(
        CallbackOutcome::ProposeCancel,
        callback(Underway, Cancelled)
    );
    assert_eq!(
        CallbackOutcome::ProposeCancel,
        callback(Suspended, Cancelled)
    );
    for from in [Completed, Cancelled, Abandoned] {
        assert_eq!(CallbackOutcome::Terminal, callback(from, Completed));
    }
    for from in [Planned, Available] {
        assert_eq!(CallbackOutcome::NotDispatched, callback(from, Completed));
    }
}

#[test]
fn next_states_are_checked_at_load() {
    let ok = |h, s| assert_eq!(Ok(()), check_next_state(h, s), "{h:?} {s:?}");
    let unreachable = |h, s| {
        assert!(
            matches!(
                check_next_state(h, s),
                Err(NextStateRefusal::Unreachable { .. })
            ),
            "{h:?} {s:?}"
        );
    };
    let never_rule = |h, s, rule| {
        assert_eq!(
            Err(NextStateRefusal::Never { state: s, rule }),
            check_next_state(h, s),
            "{h:?} {s:?}"
        );
    };

    ok(Handler::TaskWaitNextState(Trigger::Human), Cancelled);
    ok(Handler::TaskWaitNextState(Trigger::Human), Abandoned);
    ok(Handler::TaskWaitNextState(Trigger::Time), Abandoned);
    never_rule(
        Handler::TaskWaitNextState(Trigger::Time),
        Cancelled,
        NeverRule::UnattendedCancellation,
    );
    never_rule(
        Handler::TaskWaitNextState(Trigger::PatientData),
        Abandoned,
        NeverRule::AbandonOnPatientData,
    );
    for state in [Available, Underway, Suspended, Planned] {
        unreachable(Handler::TaskWaitNextState(Trigger::Human), state);
    }

    ok(Handler::TaskWaitTimeout, Abandoned);
    never_rule(
        Handler::TaskWaitTimeout,
        Completed,
        NeverRule::CompletionByTimeout,
    );
    never_rule(
        Handler::TaskWaitTimeout,
        Cancelled,
        NeverRule::UnattendedCancellation,
    );

    ok(Handler::Reminder(Trigger::Time), Abandoned);
    ok(Handler::Reminder(Trigger::Human), Abandoned);
    ok(Handler::Reminder(Trigger::Human), Cancelled);
    never_rule(
        Handler::Reminder(Trigger::Time),
        Cancelled,
        NeverRule::UnattendedCancellation,
    );
    unreachable(Handler::Reminder(Trigger::Human), Available);
    unreachable(Handler::Reminder(Trigger::Human), Underway);
    assert_eq!(
        Err(NextStateRefusal::StateTriggerReminder),
        check_next_state(Handler::StateTriggerReminder, Abandoned)
    );

    ok(Handler::ChoiceGroupTimeout, Abandoned);
    unreachable(Handler::ChoiceGroupTimeout, Available);
    unreachable(Handler::ChoiceGroupTimeout, Suspended);
    never_rule(
        Handler::ChoiceGroupTimeout,
        Cancelled,
        NeverRule::UnattendedCancellation,
    );

    for state in [Completed, Abandoned, Suspended, Underway] {
        ok(Handler::BlockingCallback, state);
    }
    never_rule(
        Handler::BlockingCallback,
        Cancelled,
        NeverRule::UnattendedCancellation,
    );
    unreachable(Handler::BlockingCallback, Planned);
    unreachable(Handler::BlockingCallback, Available);

    ok(Handler::BlockingCallbackTimeout, Suspended);
    ok(Handler::BlockingCallbackTimeout, Abandoned);
    never_rule(
        Handler::BlockingCallbackTimeout,
        Completed,
        NeverRule::CompletionByTimeout,
    );
    unreachable(Handler::BlockingCallbackTimeout, Underway);

    ok(Handler::NonBlocking, Abandoned);
    never_rule(
        Handler::NonBlocking,
        Cancelled,
        NeverRule::UnattendedCancellation,
    );
    unreachable(Handler::NonBlocking, Suspended);

    assert_eq!(
        Err(NextStateRefusal::NotAState(3)),
        check_next_state(Handler::BlockingCallback, Other(3))
    );
}

#[test]
fn a_task_starts_in_planned_and_initial_is_no_state() {
    assert_eq!(Planned, START);
    assert!(STATES.iter().all(|s| !matches!(s, Other(_))));
    for verb in Verb::ALL {
        assert_eq!(
            Err(Refusal::NotAState(3)),
            transition(Other(3), verb, Cause::Performer)
        );
    }
    assert_eq!(Aggregate::Initial, aggregate_state(&[]));
    assert_eq!(Aggregate::Initial, or_join_state(&[]));
    assert_eq!(
        Aggregate::State(Abandoned),
        aggregate_state(&[Completed, Abandoned, Available])
    );
    assert_eq!(
        Aggregate::State(Available),
        aggregate_state(&[Completed, Available, Underway])
    );
    assert_eq!(
        Aggregate::State(Completed),
        aggregate_state(&[Completed, Cancelled])
    );
    assert_eq!(Aggregate::State(Cancelled), aggregate_state(&[Cancelled]));
    assert_eq!(
        Aggregate::State(Completed),
        or_join_state(&[Underway, Completed])
    );
    assert_eq!(
        Aggregate::State(Underway),
        or_join_state(&[Suspended, Underway, Available])
    );
}
