// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Proposals and holds are stored with their history records in the
//! caller's transaction: one pending proposal per move, one open hold per
//! task, each decided or ended once under its row version, and a due hold
//! found by its `hold_until`.

use ferrotask_store::history;
use ferrotask_store::moves::{self, MoveError};
use ferrotask_store::store::Store;
use ferrotask_store::transition::{Build, Recording};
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

use crate::support::{admitted, login_as, migrated, run};

const INSTANCE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00d1);

async fn instance(owner: &Store) {
    run(
        owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode(repeat('aa', 32), 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO plan_instance (instance_id, artefact_hash, key_id, ehr_id_sealed, seal_algorithm, plan_state, materialised) \
             VALUES ('{INSTANCE}', decode(repeat('aa', 32), 'hex'), gen_random_uuid(), decode(repeat('cc', 40), 'hex'), 'aes-256-gcm', 'active', '{{}}')"
        ),
    )
    .await
    .unwrap();
}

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
        transition: Some(TaskTransition::Enable),
        branch_id: None,
        basis: Some(vec!["systolic_pressure".to_owned()]),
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
    data_category: "default",
    subject: None,
};

/// The step's `STRUCTURE_EVENT` of `kind`, naming the proposal or hold.
fn event(kind: &'static str) -> Vec<Build> {
    vec![Box::new(move |sequence| {
        crate::events::event(
            "STRUCTURE_EVENT",
            sequence,
            &serde_json::json!({
                "kind": kind,
                "record": {"_type": "HIER_OBJECT_ID", "value": "7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60"}
            }),
        )
    })]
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
    assert_eq!(3, rows.len(), "each committed step appended its event");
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
        Vec::<moves::Stored<Hold>>::new(),
        moves::due_holds(&mut tx, early, 10).await.unwrap(),
        "a hold is not due before its hold_until"
    );
    let due: Timestamp = "2027-01-04T12:05:00Z".parse().unwrap();
    let found = moves::due_holds(&mut tx, due, 10).await.unwrap();
    assert_eq!(1, found.len());
    assert_eq!(opened, found[0].record);
    assert_eq!(INSTANCE, found[0].instance_id);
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
        moves::due_holds(&mut tx, due, 10).await.unwrap().is_empty(),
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
