// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! New definition versions, replacement and retirement
//! (`docs/architecture.md` sections 7.2 and 25.10): an execution keeps its
//! definition, a replacement abandons the old execution for a new one on a
//! newer version, and a retired artefact refuses new executions and
//! evaluations, lets running executions continue and stops its grants.

use ferrotask_store::artefact::{
    ApprovalState, ArtefactError, Retirement, Use, admit, grant, retire, state,
};
use std::sync::LazyLock;

use ferrotask_store::execution::{self, Change, ExecutionError, Replacement};
use ferrotask_store::history;
use ferrotask_store::journal::SinkView;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use uuid::Uuid;

use crate::events;
use crate::records::{self, EHR, pending, recording};
use crate::support::{admitted, constraint, login_as, migrated, run, signer};

const PLANNED: &str = "planned";
const ABANDONED: &str = "abandoned";

const V1: [u8; 32] = [0xa1; 32];
const V2: [u8; 32] = [0xa2; 32];
const OTHER: [u8; 32] = [0xb1; 32];
const DRAFT: [u8; 32] = [0xd1; 32];
const OPT: [u8; 32] = [0xcc; 32];

/// The one subject every instance of the suite belongs to.
static SUBJECT: LazyLock<SubjectKey> = LazyLock::new(|| SubjectKey::generate().unwrap());

/// Uploads a Task Planning artefact under `declared_id`.
async fn upload(store: &Store, hash: &[u8; 32], declared_id: &str) {
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES ('\\x{}', 'tp', '{declared_id}', '1', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            hex::encode(hash)
        ),
    )
    .await
    .unwrap();
}

/// Approves an uploaded artefact over [`OPT`] and grants it A2b `score`.
async fn approve(store: &Store, hash: &[u8; 32]) {
    let hash = hex::encode(hash);
    let opt = hex::encode(OPT);
    run(
        store,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES ('\\x{hash}', 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{\"out\": \"score\"}}', decode(repeat('ee', 32), 'hex'), ARRAY['\\x{opt}'::bytea]); \
             INSERT INTO automation_grant (artefact_hash, state, actions, approver, reason, risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, journal_entry, template_hashes) \
             VALUES ('\\x{hash}', 'enabled', ARRAY['score'], 'approver', 'ok', 'risk-1', 'law', 'substantial_public_interest', 'measures-1', 'dpia-1', decode(repeat('ee', 32), 'hex'), ARRAY['\\x{opt}'::bytea])"
        ),
    )
    .await
    .unwrap();
}

async fn new_instance(store: &Store, id: Uuid, artefact: &[u8; 32]) -> Result<(), ExecutionError> {
    let mut tx = store.pool().begin().await.unwrap();
    execution::create(
        &mut tx,
        artefact,
        &records::work_plan(id, PLANNED, true),
        pending([records::created(id, true)]),
        recording(Some(&SUBJECT)),
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(())
}

async fn retire_now(store: &Store, artefact: &[u8; 32]) -> Result<i64, ArtefactError> {
    let mut tx = store.pool().begin().await.unwrap();
    let seq = retire(
        &mut tx,
        signer().as_ref(),
        SinkView {
            highest: None,
            writable: true,
        },
        &Retirement {
            artefact,
            retirer: "approver",
            role: "clinical-approver",
            reason: "superseded",
            risk_reference: "risk-2",
        },
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(seq)
}

/// The newest event of `id`'s history, which holds `count` events, opened
/// under the subject's key when sealed.
async fn last_event(store: &Store, id: Uuid, count: usize) -> ExecutionEvent {
    let rows = history::rows(store.pool(), id).await.unwrap();
    assert_eq!(count, rows.len(), "the events in the history of {id}");
    let row = &rows[count - 1];
    let body = match row.seal_algorithm.as_deref() {
        Some(algorithm) => SUBJECT
            .open(history::BODY_COLUMN, algorithm, &row.body)
            .unwrap()
            .to_vec(),
        None => row.body.clone(),
    };
    history::decode(&row.event_kind, &body).unwrap().unwrap()
}

async fn instance_row(store: &Store, id: Uuid) -> (Vec<u8>, String, Option<Uuid>) {
    sqlx::query_as(
        "SELECT artefact_hash, status, key_id FROM work_plan_execution WHERE execution_id = $1",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await
    .unwrap()
}

async fn restart_once(
    store: &Store,
    old: Uuid,
    new: Uuid,
    artefact: &[u8; 32],
) -> Result<(), ExecutionError> {
    let ended = events::status(0, old, PLANNED, ABANDONED, Some(new));
    restart_with(store, old, new, artefact, ended).await
}

async fn restart_with(
    store: &Store,
    old: Uuid,
    new: Uuid,
    artefact: &[u8; 32],
    ended: ExecutionEvent,
) -> Result<(), ExecutionError> {
    let mut tx = store.pool().begin().await.unwrap();
    let running = match execution::work_plan(&mut tx, old, Some(&SUBJECT)).await {
        Ok(running) => running,
        Err(error) => return Err(error),
    };
    let mut abandoned = records::work_plan(old, ABANDONED, true);
    abandoned.replaced_by = Some(new.into());
    let mut created = records::work_plan(new, PLANNED, true);
    created.replaces = Some(old.into());
    execution::replace(
        &mut tx,
        Replacement {
            artefact,
            old: Change {
                work_plan: Some((&abandoned, running.row_version)),
                ..Change::default()
            },
            holds: &[],
            old_events: pending([ended]),
            new: &created,
            new_events: pending([events::created(0, new, EHR, Some(old))]),
        },
        recording(Some(&SUBJECT)),
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(())
}

#[tokio::test]
async fn a_retired_artefact_refuses_new_instances_and_evaluations_and_stops_its_grants() {
    if !admitted("a_retired_artefact_refuses_new_instances_and_evaluations_and_stops_its_grants") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application, &V1, "plan").await;
    approve(&application, &V1).await;
    let running = Uuid::from_u128(1);
    new_instance(&application, running, &V1).await.unwrap();
    let mut conn = application.pool().acquire().await.unwrap();
    assert!(
        grant(&mut conn, &V1, &[OPT]).await.unwrap().is_some(),
        "the grant acts on the approved artefact"
    );

    let seq = retire_now(&application, &V1).await.unwrap();

    assert_eq!(ApprovalState::Retired, state(&mut conn, &V1).await.unwrap());
    assert!(
        matches!(
            new_instance(&application, Uuid::from_u128(2), &V1).await,
            Err(ExecutionError::Artefact(ArtefactError::Retired))
        ),
        "no new instance of a retired artefact"
    );
    let mut tx = application.pool().begin().await.unwrap();
    assert!(
        matches!(
            admit(&mut tx, &V1, Use::Evaluation).await,
            Err(ArtefactError::Retired)
        ),
        "no new evaluation from a hook or the API"
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        None,
        grant(&mut conn, &V1, &[OPT]).await.unwrap(),
        "the grant on the retired hash stops"
    );
    run(
        &application,
        format!(
            "UPDATE work_plan_execution SET status = 'active' WHERE execution_id = '{running}'"
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        "active",
        instance_row(&application, running).await.1,
        "the running instance continues on the retired artefact"
    );
    let (journal_entry, entry_hash): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT a.journal_entry, o.entry_hash FROM approval a, journal_outbox o \
         WHERE a.state = 'retired' AND o.seq = $1",
    )
    .bind(seq)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        entry_hash, journal_entry,
        "the retirement row names its signed journal entry"
    );
    assert!(
        matches!(
            retire_now(&application, &V1).await,
            Err(ArtefactError::Retired)
        ),
        "a retired artefact is not retired twice"
    );
}

#[tokio::test]
async fn a_draft_is_neither_admitted_nor_retired() {
    if !admitted("a_draft_is_neither_admitted_nor_retired") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application, &DRAFT, "draft").await;
    assert!(
        matches!(
            new_instance(&application, Uuid::from_u128(3), &DRAFT).await,
            Err(ExecutionError::Artefact(ArtefactError::NotApproved))
        ),
        "no instance of an unapproved artefact"
    );
    assert!(
        matches!(
            retire_now(&application, &DRAFT).await,
            Err(ArtefactError::NotApproved)
        ),
        "only an approved artefact is retired"
    );
    assert!(
        matches!(
            new_instance(&application, Uuid::from_u128(4), &OTHER).await,
            Err(ExecutionError::Artefact(ArtefactError::Unknown))
        ),
        "no instance of an artefact the store does not hold"
    );
}

#[tokio::test]
async fn terminate_and_restart_abandons_the_old_instance_for_the_new_version() {
    if !admitted("terminate_and_restart_abandons_the_old_instance_for_the_new_version") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    for (hash, declared_id) in [(&V1, "plan"), (&V2, "plan"), (&OTHER, "other")] {
        upload(&application, hash, declared_id).await;
        approve(&application, hash).await;
    }
    let old = Uuid::from_u128(10);
    let new = Uuid::from_u128(11);
    new_instance(&application, old, &V1).await.unwrap();
    let restart_to =
        |artefact: &'static [u8; 32], new: Uuid| restart_once(&application, old, new, artefact);

    assert!(
        matches!(
            restart_to(&OTHER, Uuid::from_u128(12)).await,
            Err(ExecutionError::NotANewVersion)
        ),
        "another artefact's plan is no new version"
    );
    assert!(
        matches!(
            restart_to(&V1, Uuid::from_u128(12)).await,
            Err(ExecutionError::NotANewVersion)
        ),
        "the same version is no new version"
    );
    let unnamed = events::status(0, old, PLANNED, ABANDONED, None);
    assert!(
        matches!(
            restart_with(&application, old, new, &V2, unnamed).await,
            Err(ExecutionError::Replacement)
        ),
        "the old execution's end names its replacement (rule E16)"
    );
    restart_to(&V2, new).await.unwrap();

    let (artefact, plan_state, _) = instance_row(&application, old).await;
    assert_eq!(
        (V1.to_vec(), ABANDONED),
        (artefact, plan_state.as_str()),
        "the old instance ends abandoned on its own version"
    );
    assert_eq!(
        (V2.to_vec(), PLANNED.to_owned(), Some(SUBJECT.key_id())),
        instance_row(&application, new).await,
        "the new instance runs the new version for the same subject"
    );
    assert_eq!(
        events::status(2, old, PLANNED, ABANDONED, Some(new)),
        last_event(&application, old, 2).await,
        "the old history names the new execution"
    );
    assert_eq!(
        events::created(1, new, EHR, Some(old)),
        last_event(&application, new, 1).await,
        "the new history's creation names the old execution"
    );
    for id in [old, new] {
        assert!(
            history::verify(application.pool(), id)
                .await
                .unwrap()
                .is_some(),
            "each chain verifies"
        );
    }
    assert!(
        matches!(
            restart_to(&V2, Uuid::from_u128(13)).await,
            Err(ExecutionError::Ended(state)) if state == ABANDONED
        ),
        "an abandoned instance is not restarted again"
    );
}

#[tokio::test]
async fn a_restart_onto_a_retired_version_is_refused() {
    if !admitted("a_restart_onto_a_retired_version_is_refused") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    for hash in [&V1, &V2] {
        upload(&application, hash, "plan").await;
        approve(&application, hash).await;
    }
    let old = Uuid::from_u128(20);
    new_instance(&application, old, &V1).await.unwrap();
    retire_now(&application, &V2).await.unwrap();
    let refused = restart_once(&application, old, Uuid::from_u128(21), &V2).await;
    assert!(
        matches!(
            refused,
            Err(ExecutionError::Artefact(ArtefactError::Retired))
        ),
        "a retired version takes no new instance: {refused:?}"
    );
    assert_eq!(
        PLANNED,
        instance_row(&application, old).await.1,
        "a refused restart leaves the old instance running"
    );
}

#[tokio::test]
async fn an_instance_keeps_its_artefact() {
    if !admitted("an_instance_keeps_its_artefact") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    for hash in [&V1, &V2] {
        upload(&application, hash, "plan").await;
        approve(&application, hash).await;
    }
    let id = Uuid::from_u128(30);
    new_instance(&application, id, &V1).await.unwrap();
    let error = run(
        &application,
        format!(
            "UPDATE work_plan_execution SET artefact_hash = '\\x{}' WHERE execution_id = '{id}'",
            hex::encode(V2)
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        "work_plan_execution_keeps_definition",
        constraint(&error),
        "no live migration to a new version"
    );
}
