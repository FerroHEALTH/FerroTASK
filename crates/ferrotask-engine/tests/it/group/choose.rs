// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use super::*;

fn branch(id: &str) -> Choice {
    Choice::Branch(id.to_owned())
}

#[test]
fn takes_the_first_true_condition() {
    assert_eq!(
        Ok(branch("b")),
        choice::choose(&condition(true), &Guards::Condition(vec![False, True]))
    );
    assert_eq!(
        Ok(branch("a")),
        choice::choose(&condition(true), &Guards::Condition(vec![True, Unknown]))
    );
}

#[test]
fn waits_on_an_unknown_condition_before_the_first_true() {
    assert_eq!(
        Ok(Choice::Wait),
        choice::choose(&condition(true), &Guards::Condition(vec![Unknown, True]))
    );
}

#[test]
fn takes_the_default_when_every_condition_is_false_or_absent_driven() {
    assert_eq!(
        Ok(branch("z")),
        choice::choose(
            &condition(true),
            &Guards::Condition(vec![False, AbsentDriven])
        )
    );
}

#[test]
fn takes_no_branch_without_a_default() {
    assert_eq!(
        Ok(Choice::NoBranch),
        choice::choose(
            &condition(false),
            &Guards::Condition(vec![AbsentDriven, False])
        )
    );
}

#[test]
fn chooses_a_value_by_its_constraints() {
    let group = choice_group("value", true, "allowed", "required");
    assert_eq!(
        Ok(branch("b")),
        choice::choose(&group, &Guards::Value(Selector::Present(vec![False, True])))
    );
}

#[test]
fn takes_the_default_for_an_absent_driven_selector() {
    let group = choice_group("value", true, "allowed", "required");
    assert_eq!(
        Ok(branch("z")),
        choice::choose(&group, &Guards::Value(Selector::AbsentDriven))
    );
    let group = choice_group("value", false, "allowed", "required");
    assert_eq!(
        Ok(Choice::NoBranch),
        choice::choose(&group, &Guards::Value(Selector::AbsentDriven))
    );
}

#[test]
fn waits_on_an_unknown_selector() {
    let group = choice_group("value", true, "allowed", "required");
    assert_eq!(
        Ok(Choice::Wait),
        choice::choose(&group, &Guards::Value(Selector::Unknown))
    );
}

#[test]
fn takes_the_branch_whose_event_occurs_first() {
    let group = choice_group("event", false, "allowed", "required");
    assert_eq!(
        Ok(Choice::Wait),
        choice::choose(&group, &Guards::Event(None))
    );
    assert_eq!(
        Ok(branch("b")),
        choice::choose(&group, &Guards::Event(Some("b".to_owned())))
    );
}

#[test]
fn takes_the_branch_a_performer_chooses() {
    let group = choice_group("performer", false, "allowed", "required");
    assert_eq!(
        Ok(Choice::Wait),
        choice::choose(&group, &Guards::Performer(None))
    );
    assert_eq!(
        Ok(branch("a")),
        choice::choose(&group, &Guards::Performer(Some("a".to_owned())))
    );
    assert_eq!(
        Err(ChoiceError::UnknownBranch("q".to_owned())),
        choice::choose(&group, &Guards::Performer(Some("q".to_owned())))
    );
}

#[test]
fn refuses_guards_of_another_kind_or_count() {
    assert_eq!(
        Err(ChoiceError::KindMismatch),
        choice::choose(&condition(true), &Guards::Event(None))
    );
    assert_eq!(
        Err(ChoiceError::Count {
            given: 1,
            branches: 2
        }),
        choice::choose(&condition(true), &Guards::Condition(vec![True]))
    );
}

#[test]
fn names_the_unchosen_branches() {
    assert_eq!(
        vec!["a", "z"],
        choice::unchosen(&condition(true), Some("b"))
    );
    assert_eq!(
        vec!["a", "b", "z"],
        choice::unchosen(&condition(true), None)
    );
}
