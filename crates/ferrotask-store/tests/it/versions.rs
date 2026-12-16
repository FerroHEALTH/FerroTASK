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

use ferrotask_store::deployment::{Deployed, DeploymentId};
use ferrotask_store::execution::replace::Replacement;
use ferrotask_store::execution::{self, Change, ExecutionError};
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

// Each hash is the SHA-256 of the canonical bytes `{"v":"<name>"}` that [`upload`] stores under it.
const V1: [u8; 32] = [
    0x36, 0x49, 0x77, 0x1a, 0x80, 0x92, 0xb1, 0x1d, 0x7d, 0xfa, 0x7c, 0xe3, 0x87, 0xcb, 0xac, 0xce,
    0xc8, 0xdb, 0xb7, 0xa7, 0x33, 0x91, 0x7a, 0xb6, 0x82, 0xb3, 0xe3, 0x89, 0x3a, 0xdb, 0x34, 0xa5,
];
const V2: [u8; 32] = [
    0xd6, 0xbf, 0xaa, 0x73, 0xe8, 0xaf, 0xc3, 0x18, 0xa2, 0x04, 0x13, 0x1b, 0xcc, 0xde, 0x5c, 0x99,
    0xfd, 0x53, 0xd4, 0x1f, 0x66, 0xa4, 0x52, 0x95, 0x76, 0xe4, 0xbb, 0x66, 0x4d, 0x07, 0x28, 0x14,
];
const OTHER: [u8; 32] = [
    0x10, 0xb3, 0xcf, 0x7a, 0xad, 0xb1, 0x5b, 0x90, 0x70, 0x75, 0xf5, 0xd7, 0xbf, 0xf8, 0xef, 0x7c,
    0xfa, 0x85, 0x8c, 0x39, 0x5c, 0xb9, 0xfb, 0x6f, 0x72, 0x9f, 0x57, 0x31, 0x3e, 0x14, 0xcd, 0x69,
];
const DRAFT: [u8; 32] = [
    0xd6, 0xe0, 0xbc, 0x10, 0x39, 0x2a, 0x3b, 0xf2, 0x7b, 0x31, 0xfd, 0x05, 0xb3, 0xf8, 0x6d, 0xb9,
    0x0c, 0xfe, 0xc7, 0x60, 0x59, 0x95, 0x8b, 0x7a, 0xf3, 0x60, 0x88, 0xcf, 0x8d, 0xc8, 0x08, 0x84,
];

/// The canonical bytes stored under `hash`, one of the four above.
fn canonical(hash: &[u8; 32]) -> String {
    let name = [(V1, "a1"), (V2, "a2"), (OTHER, "b1"), (DRAFT, "d1")]
        .into_iter()
        .find(|(known, _)| known == hash)
        .map(|(_, name)| name)
        .unwrap();
    format!(r#"{{"v":"{name}"}}"#)
}
const OPT: [u8; 32] = [0xcc; 32];

/// The one subject every instance of the suite belongs to.
static SUBJECT: LazyLock<SubjectKey> = LazyLock::new(crate::support::subject_key);

/// Uploads a Task Planning artefact under `declared_id`.
async fn upload(store: &Store, hash: &[u8; 32], declared_id: &str) {
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES ('\\x{}', 'tp', '{declared_id}', '1', convert_to('{}', 'UTF8'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            hex::encode(hash),
            canonical(hash)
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
             INSERT INTO automation_grant (artefact_hash, state, actions, outputs, approver, reason, risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, journal_entry, template_hashes) \
             VALUES ('\\x{hash}', 'enabled', ARRAY['score'], ARRAY['out'], 'approver', 'ok', 'risk-1', 'law', 'substantial_public_interest', 'measures-1', 'dpia-1', decode(repeat('ee', 32), 'hex'), ARRAY['\\x{opt}'::bytea])"
        ),
    )
    .await
    .unwrap();
}

/// A deployment of `artefact` when the store holds it, else one that names
/// no deployment, which an artefact the store does not hold never reaches.
async fn deployment_of(store: &Store, artefact: &[u8; 32]) -> Deployed {
    let held: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM artefact WHERE content_hash = $1)")
            .bind(artefact.as_slice())
            .fetch_one(store.pool())
            .await
            .unwrap();
    if held {
        records::deployed(store, artefact).await
    } else {
        Deployed {
            deployment: DeploymentId::new(Uuid::nil().to_string()),
            version: 1,
        }
    }
}

async fn new_instance(store: &Store, id: Uuid, artefact: &[u8; 32]) -> Result<(), ExecutionError> {
    let deployment = deployment_of(store, artefact).await;
    let mut tx = store.pool().begin().await.unwrap();
    execution::create(
        &mut tx,
        artefact,
        &records::work_plan(id, PLANNED, true),
        pending([records::created(id, true)]),
        &deployment,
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
    let ended = events::status(0, old, ABANDONED, Some(new));
    restart_with(store, old, new, artefact, ended).await
}

async fn restart_with(
    store: &Store,
    old: Uuid,
    new: Uuid,
    artefact: &[u8; 32],
    ended: ExecutionEvent,
) -> Result<(), ExecutionError> {
    let deployment = deployment_of(store, artefact).await;
    let mut tx = store.pool().begin().await.unwrap();
    let running = match execution::work_plan(&mut tx, old, Some(&SUBJECT)).await {
        Ok(running) => running,
        Err(error) => return Err(error),
    };
    let mut abandoned = records::work_plan(old, ABANDONED, true);
    abandoned.replaced_by = Some(new.into());
    let mut created = records::work_plan(new, PLANNED, true);
    created.replaces = Some(old.into());
    execution::replace::replace(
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
            deployed: &deployment,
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
        grant(&mut conn, &V1, &[OPT], Some("out"))
            .await
            .unwrap()
            .is_some(),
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
        grant(&mut conn, &V1, &[OPT], Some("out")).await.unwrap(),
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
    let unnamed = events::status(0, old, ABANDONED, None);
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
        events::status(2, old, ABANDONED, Some(new)),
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
