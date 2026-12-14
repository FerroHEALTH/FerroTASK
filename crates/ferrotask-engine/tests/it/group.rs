// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task groups, choices and discretionary items of the PROC 2.0.0 draft:
//! a case per rule of "Aggregate state", the choice by each `choice_kind`,
//! its confirmation and override, and the admission of a discretionary
//! item with its `STRUCTURE_EVENT`.

use crate::fixture::performable;
use ferrotask_engine::condition::context::Origin;
use ferrotask_engine::group::Classification::{AbsentDriven, False, True, Unknown};
use ferrotask_engine::group::aggregate::{
    self, Aggregate, AggregateError, ChoiceStatus, Join, Member, Progress, Shape, ShapeError,
};
use ferrotask_engine::group::choice::{
    self, Choice, ChoiceError, Guards, OverrideRefusal, Selector,
};
use ferrotask_engine::group::discretionary::{self, AdditionRefusal, Performs, Requester};
use ferrotask_engine::history::{self, Attribution, Header};
use ferrotask_engine::lifecycle::{Enclosing, Necessity, Refusal};
use ferrotask_engine::moves::confirmation::Effect;
use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
use openehr_proc::draft::proc_2_0::definition::discretionary_item::DiscretionaryItem;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::json;

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn task_group(ordering: &str, join: &str, join_count: Option<i64>, members: usize) -> TaskGroup {
    let members: Vec<serde_json::Value> = (0..members)
        .map(|n| performable(&format!("t{n}")))
        .collect();
    let mut group = json!({
        "_type": "TASK_GROUP",
        "id": "g",
        "archetype_node_id": "id1",
        "name": {"_type": "DV_TEXT", "value": "A group"},
        "required": true,
        "ordering": ordering,
        "join": join,
        "members": members
    });
    if let Some(count) = join_count {
        group["join_count"] = json!(count);
    }
    serde_json::from_value(group).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn guard(kind: &str) -> serde_json::Value {
    match kind {
        "condition" => {
            json!({"condition": {"_type": "CONTEXT_EXPRESSION", "expression": "x", "type": "Boolean"}})
        }
        "value" => {
            json!({"value_constraint": {"_type": "CONTEXT_EXPRESSION", "expression": "selected = 1", "type": "Boolean"}})
        }
        "event" => {
            json!({"event": {"_type": "NOTIFICATION_EVENT", "kind": {"_type": "DV_CODED_TEXT", "value": "Arrived", "defining_code": {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": "at2"}}}})
        }
        _ => json!({}),
    }
}

/// A choice group of `kind` with branches `a`, `b` and, when `default`, an
/// else branch `z`.
#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn choice_group(kind: &str, default: bool, r#override: &str, confirmation: &str) -> ChoiceGroup {
    let mut branches: Vec<serde_json::Value> = ["a", "b"]
        .iter()
        .map(|id| {
            let mut branch = json!({"_type": "CHOICE_BRANCH", "id": id, "is_default": false, "body": performable(&format!("{id}_body"))});
            if let (Some(branch), serde_json::Value::Object(guard)) = (branch.as_object_mut(), guard(kind)) {
                branch.extend(guard);
            }
            branch
        })
        .collect();
    if default {
        branches.push(json!({"_type": "CHOICE_BRANCH", "id": "z", "is_default": true, "body": performable("z_body")}));
    }
    let mut group = json!({
        "_type": "CHOICE_GROUP",
        "id": "c",
        "archetype_node_id": "id3",
        "name": {"_type": "DV_TEXT", "value": "A choice"},
        "required": true,
        "choice_kind": kind,
        "override": r#override,
        "confirmation": confirmation,
        "branches": branches
    });
    if kind == "value" {
        group["selector"] =
            json!({"_type": "CONTEXT_EXPRESSION", "expression": "score", "type": "Integer"});
    }
    serde_json::from_value(group).unwrap()
}

fn condition(default: bool) -> ChoiceGroup {
    choice_group("condition", default, "allowed", "required")
}

fn member(state: TaskState, progress: Progress, ended_at: Option<i64>) -> Member {
    Member {
        state,
        required: Necessity::Required,
        progress,
        ended_at,
    }
}

fn planned() -> Member {
    member(TaskState::Planned, Progress::NotEnabled, None)
}

fn available() -> Member {
    member(TaskState::Available, Progress::Enabled, None)
}

fn underway() -> Member {
    member(TaskState::Underway, Progress::Started, None)
}

fn suspended() -> Member {
    member(TaskState::Suspended, Progress::Started, None)
}

fn ended(state: TaskState, at: i64) -> Member {
    member(state, Progress::Started, Some(at))
}

fn optional(mut member: Member) -> Member {
    member.required = Necessity::Optional;
    member
}

fn open(state: TaskState) -> Aggregate {
    Aggregate {
        state,
        close: Vec::new(),
    }
}

fn closing(state: TaskState, close: Vec<usize>) -> Aggregate {
    Aggregate { state, close }
}

mod sequential {
    use super::*;

    #[test]
    fn is_planned_until_its_first_member_is_enabled() {
        assert_eq!(
            Ok(open(TaskState::Planned)),
            aggregate::sequential(&[planned(), planned()])
        );
    }

    #[test]
    fn is_available_while_its_current_member_is_and_none_has_started() {
        assert_eq!(
            Ok(open(TaskState::Available)),
            aggregate::sequential(&[available(), planned()])
        );
    }

    #[test]
    fn is_underway_from_the_first_commence() {
        assert_eq!(
            Ok(open(TaskState::Underway)),
            aggregate::sequential(&[ended(TaskState::Completed, 1), available()])
        );
    }

    #[test]
    fn is_suspended_while_every_open_member_is_suspended() {
        assert_eq!(
            Ok(open(TaskState::Suspended)),
            aggregate::sequential(&[ended(TaskState::Completed, 1), suspended(), planned()])
        );
    }

    #[test]
    fn completes_when_every_required_member_succeeded() {
        assert_eq!(
            Ok(open(TaskState::Completed)),
            aggregate::sequential(&[
                ended(TaskState::Completed, 1),
                ended(TaskState::Cancelled, 2),
                optional(ended(TaskState::Failed, 3)),
            ])
        );
    }

    #[test]
    fn ends_at_the_first_required_failure_and_closes_the_rest() {
        assert_eq!(
            Ok(closing(TaskState::Abandoned, vec![3])),
            aggregate::sequential(&[
                ended(TaskState::Completed, 1),
                ended(TaskState::Failed, 5),
                ended(TaskState::Abandoned, 4),
                planned(),
            ])
        );
    }

    #[test]
    fn counts_an_entered_in_error_member_as_absent() {
        assert_eq!(
            Ok(open(TaskState::Completed)),
            aggregate::sequential(&[
                ended(TaskState::Completed, 1),
                ended(TaskState::EnteredInError, 2),
            ])
        );
        assert_eq!(
            Ok(open(TaskState::Available)),
            aggregate::sequential(&[ended(TaskState::EnteredInError, 2), available()])
        );
    }

    #[test]
    fn refuses_a_terminal_member_with_no_end() {
        assert_eq!(
            Err(AggregateError::NoEnd(0)),
            aggregate::sequential(&[member(TaskState::Completed, Progress::Started, None)])
        );
    }

    #[test]
    fn refuses_a_state_outside_the_set() {
        assert_eq!(
            Err(AggregateError::State(Refusal::NotAState("x".to_owned()))),
            aggregate::sequential(&[member(
                TaskState::Other("x".to_owned()),
                Progress::Enabled,
                None
            )])
        );
    }
}

mod parallel {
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
}

mod choice_state {
    use super::*;

    #[test]
    fn is_planned_while_it_waits() {
        assert_eq!(
            Ok(TaskState::Planned),
            aggregate::choice(&ChoiceStatus::Waiting)
        );
    }

    #[test]
    fn is_available_while_it_waits_for_a_performer() {
        assert_eq!(
            Ok(TaskState::Available),
            aggregate::choice(&ChoiceStatus::AwaitingPerformer)
        );
    }

    #[test]
    fn takes_the_state_of_the_chosen_body() {
        assert_eq!(
            Ok(TaskState::Underway),
            aggregate::choice(&ChoiceStatus::Chosen(TaskState::Underway))
        );
    }

    #[test]
    fn ends_cancelled_with_no_branch() {
        assert_eq!(
            Ok(TaskState::Cancelled),
            aggregate::choice(&ChoiceStatus::NoBranch)
        );
    }
}

mod shape {
    use super::*;

    #[test]
    fn reads_each_ordering_and_join() {
        assert_eq!(
            Ok(Shape::Sequential),
            Shape::of(&task_group("sequential", "all", None, 2))
        );
        assert_eq!(
            Ok(Shape::Parallel(Join::Any)),
            Shape::of(&task_group("parallel", "any", None, 2))
        );
        assert_eq!(
            Ok(Shape::Parallel(Join::Count(2))),
            Shape::of(&task_group("parallel", "count", Some(2), 2))
        );
    }

    #[test]
    fn refuses_a_sequential_group_that_does_not_join_all() {
        assert_eq!(
            Err(ShapeError::SequentialJoin),
            Shape::of(&task_group("sequential", "any", None, 2))
        );
    }

    #[test]
    fn refuses_a_join_count_outside_its_bounds() {
        for (join, count) in [
            ("count", Some(0)),
            ("count", Some(3)),
            ("count", Some(-1)),
            ("count", None),
            ("all", Some(1)),
        ] {
            assert_eq!(
                Err(ShapeError::JoinCount),
                Shape::of(&task_group("parallel", join, count, 2)),
                "{join} {count:?}"
            );
        }
    }
}

mod choose {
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
}

mod confirmation {
    use super::*;

    #[test]
    fn proposes_a_choice_derived_from_patient_data() {
        assert_eq!(
            Ok(Effect::Propose),
            choice::effect(&condition(false), Origin::Patient)
        );
    }

    #[test]
    fn takes_effect_at_once_when_the_definition_says_none() {
        let group = choice_group("condition", false, "allowed", "none");
        assert_eq!(Ok(Effect::AtOnce), choice::effect(&group, Origin::Patient));
    }

    #[test]
    fn takes_a_workflow_or_performer_choice_at_once() {
        assert_eq!(
            Ok(Effect::AtOnce),
            choice::effect(&condition(false), Origin::Workflow)
        );
        let group = choice_group("performer", false, "allowed", "required");
        assert_eq!(Ok(Effect::AtOnce), choice::effect(&group, Origin::Patient));
    }
}

mod overrides {
    use super::*;

    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn reason() -> DvCodedText {
        serde_json::from_value(json!({
            "_type": "DV_CODED_TEXT",
            "value": "Clinical judgement",
            "defining_code": {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": "at1"}
        }))
        .unwrap()
    }

    fn group(policy: &str) -> ChoiceGroup {
        choice_group("condition", false, policy, "required")
    }

    #[test]
    fn allows_another_branch_before_the_body_starts() {
        assert_eq!(
            Ok("b".to_owned()),
            choice::override_branch(&group("allowed"), "a", "b", Progress::Enabled, None)
        );
    }

    #[test]
    fn refuses_a_prohibited_override() {
        assert_eq!(
            Err(OverrideRefusal::Prohibited),
            choice::override_branch(
                &group("prohibited"),
                "a",
                "b",
                Progress::NotEnabled,
                Some(&reason())
            )
        );
    }

    #[test]
    fn asks_a_reason_of_a_with_reason_override() {
        assert_eq!(
            Err(OverrideRefusal::NoReason),
            choice::override_branch(&group("with_reason"), "a", "b", Progress::NotEnabled, None)
        );
        assert_eq!(
            Ok("b".to_owned()),
            choice::override_branch(
                &group("with_reason"),
                "a",
                "b",
                Progress::NotEnabled,
                Some(&reason())
            )
        );
    }

    #[test]
    fn refuses_an_override_once_the_body_started() {
        assert_eq!(
            Err(OverrideRefusal::BodyStarted),
            choice::override_branch(&group("allowed"), "a", "b", Progress::Started, None)
        );
    }

    #[test]
    fn refuses_the_chosen_branch_and_an_unknown_one() {
        assert_eq!(
            Err(OverrideRefusal::SameBranch),
            choice::override_branch(&group("allowed"), "a", "a", Progress::NotEnabled, None)
        );
        assert_eq!(
            Err(OverrideRefusal::Choice(ChoiceError::UnknownBranch(
                "q".to_owned()
            ))),
            choice::override_branch(&group("allowed"), "a", "q", Progress::NotEnabled, None)
        );
    }
}

mod additions {
    use super::*;

    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn role(code: &str) -> DvCodedText {
        serde_json::from_value(json!({
            "_type": "DV_CODED_TEXT",
            "value": code,
            "defining_code": {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": code}
        }))
        .unwrap()
    }

    #[expect(
        clippy::disallowed_types,
        reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
    )]
    fn offer(applicability: bool, roles: Option<&[&str]>, max: Option<i64>) -> DiscretionaryItem {
        let mut item = json!({"_type": "DISCRETIONARY_ITEM", "item": performable("extra")});
        if applicability {
            item["applicability"] =
                json!({"_type": "CONTEXT_EXPRESSION", "expression": "x", "type": "Boolean"});
        }
        if let Some(roles) = roles {
            let roles: Vec<serde_json::Value> = roles
                .iter()
                .map(|code| serde_json::to_value(role(code)).unwrap())
                .collect();
            item["authorised_roles"] = json!(roles);
        }
        if let Some(max) = max {
            item["max_additions"] = json!(max);
        }
        serde_json::from_value(item).unwrap()
    }

    fn requester(roles: &[DvCodedText], performs: Performs) -> Requester<'_> {
        Requester {
            roles,
            performs_group: performs,
        }
    }

    #[test]
    fn admits_the_groups_performer_once_by_default() {
        let offer = offer(false, None, None);
        let by = requester(&[], Performs::Group);
        assert_eq!(
            Ok(()),
            discretionary::admit(&offer, Enclosing::Open, None, &by, 0)
        );
        assert_eq!(
            Err(AdditionRefusal::LimitReached(1)),
            discretionary::admit(&offer, Enclosing::Open, None, &by, 1)
        );
    }

    #[test]
    fn refuses_another_performer_without_authorised_roles() {
        assert_eq!(
            Err(AdditionRefusal::NotAuthorised),
            discretionary::admit(
                &offer(false, None, None),
                Enclosing::Open,
                None,
                &requester(&[], Performs::Other),
                0
            )
        );
    }

    #[test]
    fn admits_only_an_authorised_role() {
        let offer = offer(false, Some(&["nurse"]), None);
        let nurse = [role("nurse")];
        let porter = [role("porter")];
        assert_eq!(
            Ok(()),
            discretionary::admit(
                &offer,
                Enclosing::Open,
                None,
                &requester(&nurse, Performs::Other),
                0
            )
        );
        assert_eq!(
            Err(AdditionRefusal::NotAuthorised),
            discretionary::admit(
                &offer,
                Enclosing::Open,
                None,
                &requester(&porter, Performs::Group),
                0
            )
        );
    }

    #[test]
    fn admits_only_while_applicability_is_true() {
        let offer = offer(true, None, None);
        let by = requester(&[], Performs::Group);
        assert_eq!(
            Ok(()),
            discretionary::admit(&offer, Enclosing::Open, Some(True), &by, 0)
        );
        for outcome in [False, AbsentDriven, Unknown] {
            assert_eq!(
                Err(AdditionRefusal::NotApplicable),
                discretionary::admit(&offer, Enclosing::Open, Some(outcome), &by, 0)
            );
        }
        assert_eq!(
            Err(AdditionRefusal::NotEvaluated),
            discretionary::admit(&offer, Enclosing::Open, None, &by, 0)
        );
    }

    #[test]
    fn admits_up_to_max_additions() {
        let offer = offer(false, None, Some(3));
        let by = requester(&[], Performs::Group);
        assert_eq!(
            Ok(()),
            discretionary::admit(&offer, Enclosing::Open, None, &by, 2)
        );
        assert_eq!(
            Err(AdditionRefusal::LimitReached(3)),
            discretionary::admit(&offer, Enclosing::Open, None, &by, 3)
        );
    }

    #[test]
    fn refuses_an_addition_to_an_ended_group() {
        assert_eq!(
            Err(AdditionRefusal::GroupEnded),
            discretionary::admit(
                &offer(false, None, None),
                Enclosing::Ended,
                None,
                &requester(&[], Performs::Group),
                0
            )
        );
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn records_the_addition_as_a_change_of_the_group_by_its_actor() {
        let actor: PartyProxy = serde_json::from_value(json!({"_type": "PARTY_SELF"})).unwrap();
        let group: GroupExecution = serde_json::from_value(json!({
            "_type": "GROUP_EXECUTION",
            "uid": {"_type": "HIER_OBJECT_ID", "value": "5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e10"},
            "plan_execution": {"_type": "HIER_OBJECT_ID", "value": "5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e11"},
            "item_id": "round",
            "execution_number": 1,
            "discretionary": false,
            "state": "underway"
        }))
        .unwrap();
        let mut grown = group.clone();
        grown
            .added_items
            .get_or_insert_with(Vec::new)
            .push(discretionary::item_id(&offer(false, None, None).item).to_owned());
        let header = Header::at(
            serde_json::from_value(
                json!({"_type": "Iso8601_date_time", "value": "2027-01-04T12:00:00Z"}),
            )
            .unwrap(),
            Attribution::new(EventSource::Performer, Some(actor.clone())).unwrap(),
        );
        let event = history::changed(header, &group, &grown).unwrap().at(7);
        let ExecutionEvent::RecordEvent(event) = event else {
            panic!("an addition is a RECORD_EVENT");
        };
        assert_eq!(EventSource::Performer, event.source);
        assert_eq!(Some(Box::new(actor)), event.actor);
        assert_eq!(Some(group.uid), event.target);
        assert_eq!(
            json!(["extra"]),
            event.change.as_deref().unwrap()["added_items"]
        );
        assert_eq!(7, event.sequence);
    }
}
