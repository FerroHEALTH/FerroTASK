// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task operation `transition` of the PROC 2.0.0 draft ("Task
//! operations"): a performer's verb through the table, the checks its
//! "caused by" column leaves to the caller, and `Inv_entries_need_commit`.

#![expect(
    clippy::disallowed_types,
    reason = "the plan items are built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::execution::{Act, Caller, Source};
use ferrotask_engine::history::EventRefusal;
use ferrotask_engine::lifecycle::{Commits, Refusal, WorkedBy};
use ferrotask_engine::perform::{Rights, Transition, TransitionRefusal, Work, transition, work};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::{Value, json};

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

fn now() -> ZonedDateTime {
    "2027-01-04T12:00:00+00:00[UTC]".parse().unwrap()
}

fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

/// The act's instant as the history records it.
const RECORDED: &str = "2027-01-04T12:00:00+00:00";

fn nurse() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

fn reason() -> DvCodedText {
    serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT",
        "value": "clinical need",
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "at1"
        }
    }))
    .unwrap()
}

fn task(state: &TaskState) -> TaskExecution {
    serde_json::from_value(json!({
        "_type": "TASK_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid(1).value()},
        "plan_execution": {"_type": "HIER_OBJECT_ID", "value": uid(800).value()},
        "item_id": "give_fluids",
        "execution_number": 1,
        "discretionary": false,
        "state": state.as_str()
    }))
    .unwrap()
}

fn entry() -> LocatableRef {
    serde_json::from_value(json!({
        "_type": "LOCATABLE_REF",
        "namespace": "local",
        "type": "ACTION",
        "id": {"_type": "OBJECT_VERSION_ID", "value": "8849182c-82ad-4088-a07f-48ead4180515::cdr.example::1"},
        "path": "/content[openEHR-EHR-ACTION.medication.v1]"
    }))
    .unwrap()
}

fn performable(extra: &Value) -> PlanItem {
    let mut item = json!({
        "_type": "PERFORMABLE_TASK",
        "id": "give_fluids",
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": "give fluids"},
        "required": true
    });
    if let (Some(item), Some(extra)) = (item.as_object_mut(), extra.as_object()) {
        item.extend(extra.clone());
    }
    serde_json::from_value(item).unwrap()
}

fn entry_action() -> Value {
    json!({"action": {
        "_type": "ENTRY_ACTION",
        "template_id": {"_type": "TEMPLATE_ID", "value": "fluids.administration.v1"}
    }})
}

fn committing() -> Work {
    work(&performable(&entry_action()), None).unwrap()
}

fn moving(
    state: &TaskState,
    verb: &TaskTransition,
    work: &Work,
) -> Result<TaskExecution, TransitionRefusal> {
    let task = task(state);
    let caller = nurse();
    let at = at();
    let now = now();
    transition(&Transition {
        task: &task,
        work,
        verb,
        entries: Vec::new(),
        rights: Rights::default(),
        act: Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        comment: None,
        now: &now,
    })
    .map(|moved| moved.task)
}

#[test]
fn work_reads_who_works_a_task_and_whether_it_commits() {
    let coordination = work(&performable(&json!({})), None).unwrap();
    assert_eq!(WorkedBy::Person, coordination.task.worked_by);
    assert_eq!(Commits::NotToEhr, coordination.task.commits);
    assert_eq!(None, coordination.template);

    let committing = committing();
    assert_eq!(Commits::ToEhr, committing.task.commits);
    assert_eq!(
        Some("fluids.administration.v1"),
        committing
            .template
            .as_ref()
            .map(|template| template.value.as_str())
    );

    let captured = work(
        &performable(&json!({"capture": {
            "_type": "DATA_SET_SPEC",
            "template_id": {"_type": "TEMPLATE_ID", "value": "fluids.balance.v1"}
        }})),
        None,
    )
    .unwrap();
    assert_eq!(
        Commits::ToEhr,
        captured.task.commits,
        "a capture data set commits"
    );

    let definition: TaskDefinition = serde_json::from_value(json!({
        "_type": "TASK_DEFINITION",
        "definition_id": {"_type": "DEFINITION_ID", "value": "org.example.ward::openEHR-PROC-TASK_DEFINITION.give_fluids.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "give fluids"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "task_kind": "performable",
        "action": {"_type": "ENTRY_ACTION", "template_id": {"_type": "TEMPLATE_ID", "value": "fluids.administration.v1"}}
    }))
    .unwrap();
    let refined = work(&performable(&json!({})), Some(&definition)).unwrap();
    assert_eq!(
        Commits::ToEhr,
        refined.task.commits,
        "the task definition's action commits"
    );

    let group: PlanItem = serde_json::from_value(json!({
        "_type": "TASK_GROUP",
        "id": "round",
        "archetype_node_id": "id8",
        "name": {"_type": "DV_TEXT", "value": "round"},
        "required": true,
        "ordering": "sequential",
        "join": "all",
        "members": [{
            "_type": "PERFORMABLE_TASK",
            "id": "assess",
            "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": "assess"},
            "required": true
        }]
    }))
    .unwrap();
    assert_eq!(
        None,
        work(&group, None),
        "a group moves by no performer's verb"
    );
}

#[test]
fn a_performer_commences_and_finishes_a_task_with_its_times() {
    let work = committing();
    let underway = moving(&TaskState::Available, &TaskTransition::Commence, &work).unwrap();
    assert_eq!(TaskState::Underway, underway.state);
    assert_eq!(
        Some(RECORDED.to_owned()),
        underway.start_time.map(|time| time.value)
    );
    assert_eq!(None, underway.end_time);

    let done = moving(&TaskState::Underway, &TaskTransition::Finish, &work).unwrap();
    assert_eq!(TaskState::Completed, done.state);
    assert_eq!(
        Some(RECORDED.to_owned()),
        done.end_time.map(|time| time.value)
    );
}

#[test]
fn the_entries_join_the_task_and_its_event() {
    let work = committing();
    let task = task(&TaskState::Underway);
    let caller = nurse();
    let at = at();
    let now = now();
    let moved = transition(&Transition {
        task: &task,
        work: &work,
        verb: &TaskTransition::Finish,
        entries: vec![entry()],
        rights: Rights::default(),
        act: Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        comment: Some("handed over at the bedside".to_owned()),
        now: &now,
    })
    .unwrap();
    assert_eq!(Some(vec![entry()]), moved.task.entries);
    let ExecutionEvent::TaskTransitionEvent(event) = moved.event.event() else {
        panic!("a transition records a TASK_TRANSITION_EVENT")
    };
    let TaskTransitionEvent::TaskTransitionEvent(event) = event.as_ref() else {
        panic!("a move, not a creation")
    };
    assert_eq!(Some(vec![entry()]), event.entries);
    assert_eq!(EventSource::Performer, event.source);
    assert_eq!(Some(TaskTransition::Finish), event.transition);
    assert_eq!(Some("handed over at the bedside"), event.comment.as_deref());
    assert!(
        event.actor.is_some(),
        "a performer's move names the performer"
    );
}

#[test]
fn a_task_that_commits_nothing_records_no_entries() {
    let work = work(&performable(&json!({})), None).unwrap();
    let task = task(&TaskState::Underway);
    let caller = nurse();
    let at = at();
    let now = now();
    let refused = transition(&Transition {
        task: &task,
        work: &work,
        verb: &TaskTransition::Finish,
        entries: vec![entry()],
        rights: Rights::default(),
        act: Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        comment: None,
        now: &now,
    });
    assert_eq!(Err(TransitionRefusal::EntriesNeedCommit), refused);
}

#[test]
fn a_verb_the_table_refuses_a_performer_is_refused() {
    let work = committing();
    assert!(matches!(
        moving(&TaskState::Planned, &TaskTransition::Enable, &work),
        Err(TransitionRefusal::Move(EventRefusal::Move(
            Refusal::NotAdmitted { .. }
        )))
    ));
    assert!(matches!(
        moving(&TaskState::Completed, &TaskTransition::Finish, &work),
        Err(TransitionRefusal::Move(EventRefusal::Move(
            Refusal::NoTransition { .. }
        )))
    ));
}

#[test]
fn start_early_needs_an_override_and_a_reason() {
    let none = committing();
    assert_eq!(
        Err(TransitionRefusal::NoOverride),
        moving(&TaskState::Planned, &TaskTransition::StartEarly, &none)
    );
    let start = |policy: &str| {
        work(
            &performable(&json!({"start": {
                "_type": "START_SPEC",
                "related": [{
                    "_type": "RELATED_TIMING",
                    "target_id": "assess",
                    "relationship": "after_end"
                }],
                "override": policy,
                "confirmation": "required"
            }})),
            None,
        )
        .unwrap()
    };
    assert_eq!(
        Err(TransitionRefusal::NoOverride),
        moving(
            &TaskState::Planned,
            &TaskTransition::StartEarly,
            &start("prohibited")
        )
    );
    assert_eq!(
        Err(TransitionRefusal::NoReason),
        moving(
            &TaskState::Planned,
            &TaskTransition::StartEarly,
            &start("allowed")
        )
    );

    let allowed = start("with_reason");
    let task = task(&TaskState::Planned);
    let caller = nurse();
    let at = at();
    let now = now();
    let reason = reason();
    let early = transition(&Transition {
        task: &task,
        work: &allowed,
        verb: &TaskTransition::StartEarly,
        entries: Vec::new(),
        rights: Rights::default(),
        act: Act {
            caller: &caller,
            at: &at,
            reason: Some(&reason),
        },
        comment: None,
        now: &now,
    })
    .unwrap();
    assert_eq!(TaskState::Available, early.task.state);
    assert_eq!(
        Some(RECORDED.to_owned()),
        early.task.available_time.map(|time| time.value)
    );
}

#[test]
fn a_performer_cancels_only_a_task_that_is_not_required() {
    let required = committing();
    assert_eq!(
        Err(TransitionRefusal::Required),
        moving(&TaskState::Available, &TaskTransition::Cancel, &required)
    );
    let optional = work(&performable(&json!({"required": false})), None).unwrap();
    assert_eq!(
        TaskState::Cancelled,
        moving(&TaskState::Available, &TaskTransition::Cancel, &optional)
            .unwrap()
            .state
    );
}

#[test]
fn release_is_the_owners_or_a_reassigners_and_clears_the_owner() {
    let work = committing();
    assert_eq!(
        Err(TransitionRefusal::NotOwner),
        moving(&TaskState::Underway, &TaskTransition::Release, &work)
    );
    let mut owned = task(&TaskState::Underway);
    owned.owner = Some(Box::new(nurse().actor));
    let caller = nurse();
    let at = at();
    let now = now();
    let released = transition(&Transition {
        task: &owned,
        work: &work,
        verb: &TaskTransition::Release,
        entries: Vec::new(),
        rights: Rights::default(),
        act: Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        comment: None,
        now: &now,
    })
    .unwrap();
    assert_eq!(TaskState::Available, released.task.state);
    assert_eq!(None, released.task.owner);
}

#[test]
fn mark_in_error_needs_the_right_to_correct_records() {
    let work = committing();
    assert_eq!(
        Err(TransitionRefusal::NotCorrector),
        moving(&TaskState::Completed, &TaskTransition::MarkInError, &work)
    );
    let mut done = task(&TaskState::Completed);
    done.end_time = Some(Box::new(Iso8601DateTime {
        value: "2027-01-03T08:00:00Z".to_owned(),
    }));
    let caller = nurse();
    let at = at();
    let now = now();
    let marked = transition(&Transition {
        task: &done,
        work: &work,
        verb: &TaskTransition::MarkInError,
        entries: Vec::new(),
        rights: Rights {
            reassign: false,
            correct_records: true,
        },
        act: Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        comment: None,
        now: &now,
    })
    .unwrap();
    assert_eq!(TaskState::EnteredInError, marked.task.state);
    assert_eq!(
        Some("2027-01-03T08:00:00Z"),
        marked
            .task
            .end_time
            .as_ref()
            .map(|time| time.value.as_str()),
        "the end the task reached is kept"
    );
}
