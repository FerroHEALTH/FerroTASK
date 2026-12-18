// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Proposals and holds are stored with their history records in the
//! caller's transaction: one pending proposal per move, one open hold per
//! task, each decided or ended once under its row version, and a due hold
//! found by its `hold_until`.

use ferrotask_engine::history::Pending;
use ferrotask_store::history;
use ferrotask_store::moves::{self, MoveError};
use ferrotask_store::store::Store;
use ferrotask_store::timer::ClaimInstant;
use ferrotask_store::transition::Recording;
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::proposal_state::ProposalState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use uuid::Uuid;

use crate::records::seed;
use crate::support::{admitted, login_as, migrated};

const INSTANCE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00d1);

async fn instance(owner: &Store) {
    seed(owner, INSTANCE, None, "underway").await;
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn id(value: &str) -> HierObjectId {
    serde_json::from_value(serde_json::json!({"_type": "HIER_OBJECT_ID", "value": value})).unwrap()
}

fn time(value: &str) -> Iso8601DateTime {
    Iso8601DateTime {
        value: value.to_owned(),
    }
}

fn proposal(uid: &str) -> Proposal {
    Proposal {
        uid: id(uid),
        work_plan_execution: id("2a6b9c1d-3e4f-4a5b-8c7d-9e0f1a2b3c4d"),
        target: id("5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e10"),
        kind: ProposalKind::Enable,
        source: "assess/start".to_owned(),
        transition: Some(TaskTransition::Enable),
        branch_id: None,
        priority: None,
        arguments: None,
        basis: Some(vec!["systolic_pressure".to_owned()]),
        results: None,
        state: ProposalState::Pending,
        created_time: time("2027-01-04T12:00:00Z"),
        decided_time: None,
        decided_by: None,
    }
}

fn hold(uid: &str, until: Option<&str>) -> Hold {
    Hold {
        uid: id(uid),
        work_plan_execution: id("2a6b9c1d-3e4f-4a5b-8c7d-9e0f1a2b3c4d"),
        task_execution: id("5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e10"),
        cause: HoldCause::Exit,
        outcome: TaskTransition::Cancel,
        hold_until: until.map(|until| Box::new(time(until))),
        state: HoldState::Open,
        created_time: time("2027-01-04T12:00:00Z"),
        ended_time: None,
    }
}

const RECORDING: Recording<'static> = Recording {
    subject: None,
    service: None,
    keyring: None,
};

/// The step's `RECORD_EVENT` for `kind`, the proposal's or hold's state
/// change, naming the proposal or hold.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn event(kind: &'static str) -> Vec<Pending> {
    let (class, state) = kind.split_once('_').unwrap();
    let state = match state {
        "made" => "pending",
        "opened" => "open",
        other => other,
    };
    vec![
        Pending::new(crate::events::event(
            "RECORD_EVENT",
            0,
            &serde_json::json!({
                "target": {"_type": "HIER_OBJECT_ID", "value": "7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60"},
                "change": {"_type": class.to_uppercase(), "state": state}
            }),
        ))
        .unwrap(),
    ]
}

#[tokio::test]
async fn a_proposal_is_stored_pending_once_per_move_and_decided_once() {
    if !admitted("a_proposal_is_stored_pending_once_per_move_and_decided_once") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut tx = application.pool().begin().await.unwrap();
    let made = proposal("7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60");
    moves::propose(&mut tx, INSTANCE, &made, RECORDING, event("proposal_made"))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let second = moves::propose(
        &mut tx,
        INSTANCE,
        &proposal("0c4e5a6b-7d8e-4f9a-8b1c-2d3e4f5a6b7c"),
        RECORDING,
        event("proposal_made"),
    )
    .await;
    assert!(matches!(second, Err(MoveError::Duplicate(_))), "{second:?}");
    tx.rollback().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let stored = moves::proposal(&mut tx, made.uid.value())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(made, stored.record);
    assert_eq!(0, stored.row_version);
    assert_eq!(
        1,
        moves::pending(&mut tx, INSTANCE, made.target.value())
            .await
            .unwrap()
            .len()
    );
    let confirmed = Proposal {
        state: ProposalState::Confirmed,
        decided_time: Some(Box::new(time("2027-01-04T12:05:00Z"))),
        ..made.clone()
    };
    moves::decide(
        &mut tx,
        &confirmed,
        0,
        RECORDING,
        event("proposal_confirmed"),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let again = moves::decide(
        &mut tx,
        &confirmed,
        1,
        RECORDING,
        event("proposal_confirmed"),
    )
    .await;
    assert!(
        matches!(again, Err(MoveError::Conflict { expected: 1 })),
        "{again:?}"
    );
    tx.rollback().await.unwrap();

    let reopened = sqlx::query(
        "UPDATE proposal SET proposal_state = 'pending' WHERE proposal_id = '7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60'",
    )
    .execute(owner.pool())
    .await;
    assert!(reopened.is_err(), "a decided proposal is never reopened");

    let mut tx = application.pool().begin().await.unwrap();
    let after = moves::propose(
        &mut tx,
        INSTANCE,
        &proposal("0c4e5a6b-7d8e-4f9a-8b1c-2d3e4f5a6b7c"),
        RECORDING,
        event("proposal_made"),
    )
    .await;
    assert!(
        after.is_ok(),
        "a decided proposal frees its move: {after:?}"
    );
    tx.commit().await.unwrap();

    let rows = history::rows(owner.pool(), INSTANCE).await.unwrap();
    assert_eq!(
        3 + 4,
        rows.len(),
        "each committed step appended its event after the seeded four"
    );
    assert!(
        history::verify(owner.pool(), INSTANCE)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_proposal_that_does_not_exist_is_not_decided() {
    if !admitted("a_proposal_that_does_not_exist_is_not_decided") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut tx = application.pool().begin().await.unwrap();
    let missing = moves::decide(
        &mut tx,
        &proposal("7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60"),
        0,
        RECORDING,
        event("proposal_withdrawn"),
    )
    .await;
    assert!(matches!(missing, Err(MoveError::NotFound)), "{missing:?}");
}

#[tokio::test]
async fn a_hold_is_open_once_per_task_found_when_due_and_ended_once() {
    if !admitted("a_hold_is_open_once_per_task_found_when_due_and_ended_once") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let opened = hold(
        "9b8a7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d",
        Some("2027-01-04T12:05:00Z"),
    );
    let mut tx = application.pool().begin().await.unwrap();
    moves::open_hold(&mut tx, INSTANCE, &opened, RECORDING, event("hold_opened"))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let second = moves::open_hold(
        &mut tx,
        INSTANCE,
        &hold("1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d", None),
        RECORDING,
        event("hold_opened"),
    )
    .await;
    assert!(matches!(second, Err(MoveError::Duplicate(_))), "{second:?}");
    tx.rollback().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let early: Timestamp = "2027-01-04T12:04:59Z".parse().unwrap();
    assert_eq!(
        Vec::<ferrotask_store::execution::Stored<Hold>>::new(),
        moves::due_holds(&mut tx, ClaimInstant::At(early), 10)
            .await
            .unwrap(),
        "a hold is not due before its hold_until"
    );
    let due: Timestamp = "2027-01-04T12:05:00Z".parse().unwrap();
    let found = moves::due_holds(&mut tx, ClaimInstant::At(due), 10)
        .await
        .unwrap();
    assert_eq!(1, found.len());
    assert_eq!(opened, found[0].record);
    assert_eq!(INSTANCE, found[0].execution_id);
    let expired = Hold {
        state: HoldState::Expired,
        ended_time: Some(Box::new(time("2027-01-04T12:05:00Z"))),
        ..opened.clone()
    };
    moves::end_hold(&mut tx, &expired, 0, RECORDING, event("hold_expired"))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let again = moves::end_hold(&mut tx, &expired, 1, RECORDING, event("hold_released")).await;
    assert!(
        matches!(again, Err(MoveError::Conflict { expected: 1 })),
        "{again:?}"
    );
    assert!(
        moves::due_holds(&mut tx, ClaimInstant::At(due), 10)
            .await
            .unwrap()
            .is_empty(),
        "an ended hold is no longer due"
    );
    tx.rollback().await.unwrap();

    let stored = {
        let mut tx = application.pool().begin().await.unwrap();
        moves::hold(&mut tx, opened.uid.value())
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(expired, stored.record);
    assert_eq!(1, stored.row_version);
    assert!(
        history::verify(owner.pool(), INSTANCE)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_step_with_no_event_is_refused() {
    if !admitted("a_step_with_no_event_is_refused") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut tx = application.pool().begin().await.unwrap();
    let refused = moves::propose(
        &mut tx,
        INSTANCE,
        &proposal("7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60"),
        RECORDING,
        Vec::new(),
    )
    .await;
    assert!(matches!(refused, Err(MoveError::Invalid)), "{refused:?}");
}

/// Stores four proposals of the instance, of four kinds, and decides the
/// first three to `confirmed`, `rejected` and `withdrawn`.
async fn proposals_in_every_state(tx: &mut sqlx::PgConnection) -> Vec<Proposal> {
    let mut made = Vec::new();
    for (index, kind) in [
        ProposalKind::Enable,
        ProposalKind::Exit,
        ProposalKind::Trigger,
        ProposalKind::Dispatch,
    ]
    .into_iter()
    .enumerate()
    {
        let one = Proposal {
            kind,
            created_time: time(&format!("2027-01-04T12:0{index}:00Z")),
            ..proposal(&format!("7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a6{index}"))
        };
        moves::propose(tx, INSTANCE, &one, RECORDING, event("proposal_made"))
            .await
            .unwrap();
        made.push(one);
    }
    for (one, (state, step)) in made.iter_mut().zip([
        (ProposalState::Confirmed, "proposal_confirmed"),
        (ProposalState::Rejected, "proposal_rejected"),
        (ProposalState::Withdrawn, "proposal_withdrawn"),
    ]) {
        *one = Proposal {
            state,
            decided_time: Some(Box::new(time("2027-01-04T12:10:00Z"))),
            ..one.clone()
        };
        moves::decide(tx, one, 0, RECORDING, event(step))
            .await
            .unwrap();
    }
    made
}

/// Opens four holds of the instance, one per cause on four tasks, and ends
/// the last three `acknowledged`, `expired` and `released`.
async fn holds_in_every_state(tx: &mut sqlx::PgConnection) -> Vec<Hold> {
    let mut opened = Vec::new();
    for (index, (task, cause)) in [
        ("5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e11", HoldCause::Exit),
        ("5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e12", HoldCause::Join),
        ("5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e13", HoldCause::Timeout),
        (
            "5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e14",
            HoldCause::ExecutionEnd,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let one = Hold {
            task_execution: id(task),
            cause,
            created_time: time(&format!("2027-01-04T12:0{index}:00Z")),
            ..hold(&format!("9b8a7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6{index}"), None)
        };
        moves::open_hold(tx, INSTANCE, &one, RECORDING, event("hold_opened"))
            .await
            .unwrap();
        opened.push(one);
    }
    for (one, (state, step)) in opened.iter_mut().skip(1).zip([
        (HoldState::Acknowledged, "hold_acknowledged"),
        (HoldState::Expired, "hold_expired"),
        (HoldState::Released, "hold_released"),
    ]) {
        *one = Hold {
            state,
            ended_time: Some(Box::new(time("2027-01-04T12:10:00Z"))),
            ..one.clone()
        };
        moves::end_hold(tx, one, 0, RECORDING, event(step))
            .await
            .unwrap();
    }
    opened
}

#[tokio::test]
async fn an_execution_reads_its_own_proposals_and_holds_in_every_state() {
    const OTHER: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00d2);
    if !admitted("an_execution_reads_its_own_proposals_and_holds_in_every_state") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    seed(&owner, OTHER, None, "underway").await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut tx = application.pool().begin().await.unwrap();
    let made = proposals_in_every_state(&mut tx).await;
    moves::propose(
        &mut tx,
        OTHER,
        &proposal("0c4e5a6b-7d8e-4f9a-8b1c-2d3e4f5a6b7c"),
        RECORDING,
        event("proposal_made"),
    )
    .await
    .unwrap();
    let opened = holds_in_every_state(&mut tx).await;
    moves::open_hold(
        &mut tx,
        OTHER,
        &hold("1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d", None),
        RECORDING,
        event("hold_opened"),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let proposals = moves::of_execution::<Proposal>(&mut tx, INSTANCE)
        .await
        .unwrap();
    assert_eq!(
        made,
        proposals
            .iter()
            .map(|stored| stored.record.clone())
            .collect::<Vec<_>>(),
        "every state of the execution's own proposals, in creation order"
    );
    assert_eq!(
        vec![1, 1, 1, 0],
        proposals
            .iter()
            .map(|stored| stored.row_version)
            .collect::<Vec<_>>()
    );
    let holds = moves::of_execution::<Hold>(&mut tx, INSTANCE)
        .await
        .unwrap();
    assert_eq!(
        opened,
        holds
            .iter()
            .map(|stored| stored.record.clone())
            .collect::<Vec<_>>(),
        "every state of the execution's own holds, in creation order"
    );
    assert!(holds.iter().all(|stored| stored.execution_id == INSTANCE));
}
