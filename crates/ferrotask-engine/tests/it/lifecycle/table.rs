// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The table as a whole: the draft's rows, the states and verbs outside it, a group's moves and the never-list.

use super::*;

#[test]
fn the_table_is_the_drafts_row_for_row() {
    let table: Vec<_> = TABLE
        .iter()
        .map(|r| (r.from().clone(), r.verb().clone(), r.to().clone()))
        .collect();
    assert_eq!(draft(), table);
    let pairs: BTreeSet<_> = TABLE
        .iter()
        .map(|r| (r.from().as_str(), r.verb().as_str()))
        .collect();
    assert_eq!(TABLE.len(), pairs.len(), "one row per state and verb");
    assert_eq!(
        9 * 12,
        STATES.len() * VERBS.len(),
        "the grid the cases cover"
    );
}

#[test]
fn every_row_admits_a_cause() {
    for row in &TABLE {
        assert!(every_cause().iter().any(|c| row.admits(c)), "{row:?}");
    }
}

/// Whatever the item, state, verb and cause, a move succeeds only as a row
/// that admits the cause and breaks no never-list rule, and the walk from
/// the start state takes exactly the table's edges.
#[test]
fn no_move_outside_the_table_can_happen() {
    let causes = every_cause();
    for item in [SYSTEM, PERSON, SYSTEM_EHR, Item::Group] {
        for from in &STATES {
            for verb in &VERBS {
                for cause in &causes {
                    if let Ok(to) = transition(item, from, verb, cause) {
                        let row = TABLE
                            .iter()
                            .find(|r| r.from() == from && r.verb() == verb)
                            .expect("a move succeeds only on a row");
                        assert_eq!(row.to(), &to);
                        assert!(row.admits(cause), "{from:?} {verb:?} {cause:?}");
                        assert_eq!(None, never(item, from, verb, cause));
                    }
                }
            }
        }
    }

    let mut seen = BTreeSet::from([START.as_str().to_owned()]);
    let mut walked = BTreeSet::new();
    let mut queue = VecDeque::from([START]);
    while let Some(from) = queue.pop_front() {
        for verb in &VERBS {
            for cause in &causes {
                if let Ok(to) = transition(SYSTEM, &from, verb, cause) {
                    walked.insert((
                        from.as_str().to_owned(),
                        verb.as_str().to_owned(),
                        to.as_str().to_owned(),
                    ));
                    if seen.insert(to.as_str().to_owned()) {
                        queue.push_back(to);
                    }
                }
            }
        }
    }
    let table: BTreeSet<_> = draft()
        .iter()
        .map(|(f, v, t)| {
            (
                f.as_str().to_owned(),
                v.as_str().to_owned(),
                t.as_str().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        table, walked,
        "the walk from planned takes exactly the table"
    );
    assert_eq!(
        STATES.len(),
        seen.len(),
        "every state is reachable from planned"
    );
}

#[test]
fn a_state_outside_the_set_is_refused() {
    let from = TaskState::Other("on-hold".to_owned());
    assert_eq!(
        Err(Refusal::NotAState("on-hold".to_owned())),
        transition(SYSTEM, &from, &TaskTransition::Resume, &Cause::Performer)
    );
    assert_eq!(
        Err(Refusal::NotAState("on-hold".to_owned())),
        outcome(&from)
    );
}

#[test]
fn a_verb_outside_the_set_is_refused() {
    assert_eq!(
        Err(Refusal::NotATransition("claim".to_owned())),
        transition(
            SYSTEM,
            &TaskState::Available,
            &TaskTransition::Other("claim".to_owned()),
            &Cause::Performer
        )
    );
}

#[test]
fn a_group_moves_only_by_mark_in_error() {
    for row in &TABLE {
        let got = transition(Item::Group, row.from(), row.verb(), &Cause::Performer);
        if *row.verb() == TaskTransition::MarkInError {
            assert_eq!(Ok(TaskState::EnteredInError), got);
        } else {
            assert_eq!(
                Err(Refusal::GroupMove {
                    verb: row.verb().clone()
                }),
                got
            );
        }
    }
}

#[test]
fn the_engine_never_marks_a_record_in_error() {
    for item in [SYSTEM, PERSON, Item::Group] {
        for row in TABLE
            .iter()
            .filter(|r| *r.verb() == TaskTransition::MarkInError)
        {
            for engine in engine_moves() {
                let cause = Cause::Engine(engine);
                assert_eq!(
                    Err(Refusal::Never {
                        from: row.from().clone(),
                        verb: TaskTransition::MarkInError,
                        cause: cause.clone(),
                        rule: NeverRule::MarksInError,
                    }),
                    transition(item, row.from(), row.verb(), &cause)
                );
            }
        }
    }
}
