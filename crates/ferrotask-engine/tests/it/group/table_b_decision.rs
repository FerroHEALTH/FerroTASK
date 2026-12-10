// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Table B, the `DECISION_GROUP` row, every cell "as `CONDITION_GROUP`": one
//! test per column over the condition row's checks.

use ferrotask_engine::group::Choice;

use super::table_b_condition as condition;

#[test]
fn c01_a_branch_event_decides_nothing() {
    condition::c01(Choice::Decision);
}

#[test]
fn c02_no_task_is_available_before_the_decision() {
    condition::c02(Choice::Decision);
}

#[test]
fn c03_an_override_then_commencement() {
    condition::c03(Choice::Decision);
}

#[test]
fn c04_cancelling_a_first_task_decides_nothing() {
    condition::c04(Choice::Decision);
}

#[test]
fn c05_the_value_lies_in_a_branch_in_none_or_is_unknown() {
    condition::c05(Choice::Decision);
}

#[test]
fn c06_a_performers_choice_under_override_type() {
    condition::c06(Choice::Decision);
}

#[test]
fn c07_a_resume_onto_a_branch_of_a_pending_decision() {
    condition::c07(Choice::Decision);
}

#[test]
fn c08_a_resume_that_passes_the_group_never_decides_it() {
    condition::c08(Choice::Decision);
}

#[test]
fn c09_the_choice_groups_own_timeout_is_armed_while_pending() {
    condition::c09(Choice::Decision);
}

#[test]
fn c10_no_branch_timeout_before_the_decision() {
    condition::c10(Choice::Decision);
}

#[test]
fn c11_the_global_timeout_abandons_a_pending_decision() {
    condition::c11(Choice::Decision);
}

#[test]
fn c12_two_branches_race_and_one_commits() {
    condition::c12(Choice::Decision);
}
