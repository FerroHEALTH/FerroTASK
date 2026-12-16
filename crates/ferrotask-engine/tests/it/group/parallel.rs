// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use super::*;

#[test]
fn is_planned_while_no_member_is_enabled() {
    assert_eq!(
        Ok(open(TaskState::Planned)),
        aggregate::parallel(Join::All, &[planned(), planned()])
    );
}

#[test]
fn is_available_while_some_member_is_and_none_has_started() {
    assert_eq!(
        Ok(open(TaskState::Available)),
        aggregate::parallel(Join::All, &[available(), planned()])
    );
}

#[test]
fn is_suspended_while_every_open_member_is_suspended() {
    assert_eq!(
        Ok(open(TaskState::Suspended)),
        aggregate::parallel(Join::All, &[suspended(), ended(TaskState::Completed, 1)])
    );
}

#[test]
fn is_underway_otherwise() {
    assert_eq!(
        Ok(open(TaskState::Underway)),
        aggregate::parallel(Join::All, &[suspended(), underway(), available()])
    );
}

#[test]
fn with_join_all_completes_when_every_required_member_succeeded() {
    assert_eq!(
        Ok(open(TaskState::Completed)),
        aggregate::parallel(
            Join::All,
            &[
                ended(TaskState::Completed, 2),
                optional(ended(TaskState::Abandoned, 1))
            ]
        )
    );
}

#[test]
fn with_join_all_waits_for_every_member_after_a_failure() {
    assert_eq!(
        Ok(open(TaskState::Underway)),
        aggregate::parallel(Join::All, &[ended(TaskState::Failed, 1), underway()])
    );
}

#[test]
fn with_join_all_ends_in_the_first_required_failure() {
    assert_eq!(
        Ok(open(TaskState::Failed)),
        aggregate::parallel(
            Join::All,
            &[
                ended(TaskState::Abandoned, 4),
                ended(TaskState::Failed, 2),
                ended(TaskState::Completed, 1)
            ]
        )
    );
}

#[test]
fn with_join_any_completes_on_one_completion_and_closes_the_open_members() {
    assert_eq!(
        Ok(closing(TaskState::Completed, vec![0, 2])),
        aggregate::parallel(
            Join::Any,
            &[underway(), ended(TaskState::Completed, 1), planned()]
        )
    );
}

#[test]
fn with_join_count_completes_on_the_count() {
    let members = [
        ended(TaskState::Completed, 1),
        underway(),
        ended(TaskState::Completed, 2),
    ];
    assert_eq!(
        Ok(closing(TaskState::Completed, vec![1])),
        aggregate::parallel(Join::Count(2), &members)
    );
    assert_eq!(
        Ok(open(TaskState::Underway)),
        aggregate::parallel(Join::Count(3), &members)
    );
}

#[test]
fn ends_in_the_failure_that_made_the_join_unreachable() {
    assert_eq!(
        Ok(closing(TaskState::Abandoned, vec![2])),
        aggregate::parallel(
            Join::Count(2),
            &[
                ended(TaskState::Failed, 1),
                ended(TaskState::Abandoned, 3),
                underway()
            ]
        )
    );
}

#[test]
fn ends_cancelled_when_a_cancellation_made_the_join_unreachable() {
    assert_eq!(
        Ok(open(TaskState::Cancelled)),
        aggregate::parallel(
            Join::Any,
            &[ended(TaskState::Failed, 1), ended(TaskState::Cancelled, 2)]
        )
    );
}
