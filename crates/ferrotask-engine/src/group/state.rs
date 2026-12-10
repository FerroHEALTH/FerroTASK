// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The lifecycle state of a group (§7.3.1, §7.3.2, section 7.4).

use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle;

use crate::group::{Branch, Decision, Group, Kind, Mode};
use crate::lifecycle::{Aggregate, aggregate_state, or_join_state};

/// The group's lifecycle state.
///
/// A sequential group takes the §7.3.1 algorithm over its members, and a
/// parallel group the §7.3.2 rule of its `concurrency_mode`; a choice group
/// is `xor_one_path`. Where that rule's input set is empty, a group with XOR
/// logic and no chosen branch or an `or_*` group with no commenced branch,
/// the group takes the §7.3.1 algorithm over all its members, so the result
/// is never the patched `Initial` (section 7.4).
#[must_use]
pub fn state(group: &Group) -> TaskLifecycle {
    let branches = group.branches();
    let rule = match group.kind() {
        Kind::Sequential | Kind::Parallel(Mode::AndAllPaths) => {
            aggregate_state(&results(branches.iter()))
        }
        Kind::Parallel(Mode::XorOnePath) | Kind::Choice(..) => match group.decision() {
            Decision::Chosen(b) => branches.get(b).map_or(Aggregate::Initial, |branch| {
                aggregate_state(branch.members())
            }),
            _ => Aggregate::Initial,
        },
        Kind::Parallel(Mode::OrAllStarted) => aggregate_state(&results(commenced(branches))),
        Kind::Parallel(Mode::OrFirstCompleted) => or_join_state(&results(commenced(branches))),
    };
    match rule {
        Aggregate::State(state) => state,
        Aggregate::Initial => over_all(group),
    }
}

/// The §7.3.1 algorithm over every member of the group, which
/// [`Group::new`] holds non-empty.
#[expect(
    clippy::expect_used,
    reason = "Group::new refuses a group or branch with no member, so the set is never empty"
)]
fn over_all(group: &Group) -> TaskLifecycle {
    let all: Vec<TaskLifecycle> = group.all_members().collect();
    match aggregate_state(&all) {
        Aggregate::State(state) => Some(state),
        Aggregate::Initial => None,
    }
    .expect("a group should hold at least one member")
}

fn commenced(branches: &[Branch]) -> impl Iterator<Item = &Branch> {
    branches.iter().filter(|b| b.commenced())
}

/// The §7.3.1 result of each branch, the input set §7.3.2 re-applies.
fn results<'a>(branches: impl Iterator<Item = &'a Branch>) -> Vec<TaskLifecycle> {
    branches
        .filter_map(|b| match aggregate_state(b.members()) {
            Aggregate::State(state) => Some(state),
            Aggregate::Initial => None,
        })
        .collect()
}
