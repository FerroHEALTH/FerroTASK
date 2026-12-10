// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task groups (`docs/architecture.md` section 7.4): one test per Table B
//! cell, row by row, the aggregate state of a group with no chosen or
//! commenced branch, and the load checks.

mod load;
mod state;
mod table_b_adhoc;
mod table_b_condition;
mod table_b_decision;
mod table_b_event;
mod table_b_or_first;
mod table_b_parallel;
mod table_b_xor;

use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::group::decide::{Action, Decided, Outcome, TaskMove, decide};
use ferrotask_engine::group::{Branch, Choice, Decision, Group, Kind, Override, Pending};
use ferrotask_engine::lifecycle::{self, Cause, ResumeStep, TimeoutSource, Verb};
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::{
    self, Available, Cancelled, Planned, Underway,
};

/// A group of `kind` whose branches hold `branches`, commenced where the
/// flag says, decided at `decision`.
pub(crate) fn group(
    kind: Kind,
    branches: &[(&[TaskLifecycle], bool)],
    decision: Decision,
) -> Group {
    Group::new(
        kind,
        branches
            .iter()
            .map(|(members, commenced)| Branch::new(members.to_vec(), *commenced))
            .collect(),
        decision,
    )
    .expect("a well-formed group")
}

/// Two branches of two members each, every member in `first` then planned,
/// none commenced.
pub(crate) fn two(kind: Kind, first: TaskLifecycle, decision: Decision) -> Group {
    group(
        kind,
        &[(&[first, Planned], false), (&[first, Planned], false)],
        decision,
    )
}

/// A choice group of `choice` under `policy`.
pub(crate) const fn choice(choice: Choice, policy: Override) -> Kind {
    Kind::Choice(choice, policy)
}

/// The XOR cancellation of `branches`, each holding two open members.
pub(crate) fn cancelled(branches: &[usize]) -> Vec<TaskMove> {
    branches
        .iter()
        .flat_map(|b| {
            (0..2).map(move |m| TaskMove {
                branch: *b,
                member: m,
                verb: Verb::NotNeeded,
                cause: Cause::XorCancellation,
            })
        })
        .collect()
}

/// The decision of a two-branch group for `branch`.
pub(crate) fn decided(branch: Option<usize>) -> Outcome {
    let left: Vec<usize> = (0..2).filter(|b| Some(*b) != branch).collect();
    Outcome::Decided(Decided {
        branch,
        cancelled: cancelled(&left),
        left,
    })
}

/// The first task of each of two branches abandoned by `source` from
/// `first`.
pub(crate) fn abandoned(first: TaskLifecycle, source: TimeoutSource) -> Outcome {
    let verb = lifecycle::timeout(first, source, None).expect("an abandon edge");
    Outcome::Abandoned(
        (0..2)
            .map(|b| TaskMove {
                branch: b,
                member: 0,
                verb,
                cause: Cause::Timeout(source),
            })
            .collect(),
    )
}

/// An event on `branch` reading `trigger`.
pub(crate) const fn event(branch: usize, trigger: Trigger) -> Action {
    Action::BranchEvent { branch, trigger }
}

/// A resume onto `branch`.
pub(crate) const fn resume(branch: usize, firing: Firing, steered_by: Trigger) -> Action {
    Action::ResumeOnto {
        branch,
        firing,
        steered_by,
    }
}

/// A pending proposal for `branch`.
pub(crate) const fn proposal(branch: Option<usize>) -> Decision {
    Decision::Pending(Pending::Proposal(branch))
}

/// The column 8 checks every row shares: an unknown wait or evaluation
/// stops the resume; a known one cancels each task nobody commenced and
/// is held by a commenced task unless a human fires it.
pub(crate) fn passes(kind: Kind, decision: Decision) {
    let unknown = Action::ResumePasses {
        known: false,
        trigger: lifecycle::Trigger::System,
    };
    assert_eq!(
        decide(&two(kind, Planned, decision), unknown),
        Outcome::Stopped
    );
    let held = group(
        kind,
        &[(&[Underway, Planned], true), (&[Available, Planned], false)],
        decision,
    );
    let Outcome::Passed(system) = decide(
        &held,
        Action::ResumePasses {
            known: true,
            trigger: lifecycle::Trigger::System,
        },
    ) else {
        panic!("a known group is passed");
    };
    assert_eq!(system.holding, vec![(0, 0)]);
    assert_eq!(system.cancelled.len(), 3);
    assert!(system.cancelled.iter().all(
        |m| m.cause == Cause::Resume(ResumeStep::CancelUncommenced, lifecycle::Trigger::System)
    ));
    let Outcome::Passed(human) = decide(
        &held,
        Action::ResumePasses {
            known: true,
            trigger: lifecycle::Trigger::Human,
        },
    ) else {
        panic!("a known group is passed");
    };
    assert_eq!(human.holding, Vec::new());
    assert!(human.cancelled.contains(&TaskMove {
        branch: 0,
        member: 0,
        verb: Verb::NotNeeded,
        cause: Cause::Resume(ResumeStep::CancelCommenced, lifecycle::Trigger::Human),
    }));
}

/// The column 12 check every row with XOR logic shares, from `before`: once
/// one side decided, a commencement on another branch is refused before it
/// commences and a losing event is recorded with no effect.
pub(crate) fn race(kind: Kind, first: TaskLifecycle, before: Decision) {
    let undecided = two(kind, first, before);
    let Outcome::Decided(won) = decide(&undecided, Action::Commence { branch: 0 }) else {
        panic!("the first commencement decides");
    };
    assert_eq!(won.branch, Some(0));
    let after = group(
        kind,
        &[
            (&[Underway, Planned], true),
            (&[Cancelled, Cancelled], false),
        ],
        Decision::Chosen(0),
    );
    assert_eq!(
        decide(&after, Action::Commence { branch: 1 }),
        Outcome::Refused(ferrotask_engine::group::decide::Refusal::Decided)
    );
    assert_eq!(
        decide(&after, event(1, Trigger::Workflow)),
        Outcome::Recorded
    );
}
