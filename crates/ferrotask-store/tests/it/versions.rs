// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! New artefact versions, terminate-and-restart and retirement
//! (`docs/architecture.md` sections 7.2 and 25.10): an instance keeps its
//! artefact, a restart abandons the old instance for a new one on a newer
//! version, and a retired artefact refuses new instances and evaluations,
//! lets running instances continue and stops its grants.

use ferrotask_store::artefact::{
    ApprovalState, ArtefactError, Retirement, Use, admit, grant, retire, state,
};
use ferrotask_store::history::{self, Event};
use ferrotask_store::instance::{
    ABANDONED, InstanceError, MATERIALISED, NewInstance, Restart, materialise, restart,
};
use ferrotask_store::journal::SinkView;
use ferrotask_store::store::Store;
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::support::{admitted, constraint, login_as, migrated, run, signer};

const V1: [u8; 32] = [0xa1; 32];
const V2: [u8; 32] = [0xa2; 32];
const OTHER: [u8; 32] = [0xb1; 32];
const DRAFT: [u8; 32] = [0xd1; 32];
const OPT: [u8; 32] = [0xcc; 32];
const KEY: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00f1);
const SEALED: [u8; 40] = [0x5e; 40];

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
             INSERT INTO automation_grant (artefact_hash, actions, approver, reason, risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, journal_entry, template_hashes) \
             VALUES ('\\x{hash}', ARRAY['score'], 'approver', 'ok', 'risk-1', 'b', 'g', 'measures-1', 'dpia-1', decode(repeat('ee', 32), 'hex'), ARRAY['\\x{opt}'::bytea])"
        ),
    )
    .await
    .unwrap();
}

fn plan() -> Box<RawValue> {
    RawValue::from_string("{}".to_owned()).unwrap()
}

async fn new_instance(store: &Store, id: Uuid, artefact: &[u8; 32]) -> Result<(), InstanceError> {
    let materialised = plan();
    let mut tx = store.pool().begin().await.unwrap();
    materialise(
        &mut tx,
        &NewInstance {
            instance_id: id,
            artefact,
            key_id: KEY,
            ehr_id_sealed: &SEALED,
            seal_algorithm: "aes-256-gcm",
            materialised: &materialised,
        },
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

/// The detail the last plan event of `id`'s history names, with the history
/// holding that one event.
async fn last_link(store: &Store, id: Uuid) -> Option<(String, String)> {
    let rows = history::rows(store.pool(), id).await.unwrap();
    assert_eq!(1, rows.len(), "one plan event in the history of {id}");
    let row = rows.last()?;
    match Event::decode(&row.event_kind, &row.body).unwrap()? {
        Event::Plan(plan) => plan.details.into_iter().next(),
        Event::Task(_) => None,
    }
}

async fn instance_row(store: &Store, id: Uuid) -> (Vec<u8>, String, Uuid, Vec<u8>) {
    sqlx::query_as(
        "SELECT artefact_hash, plan_state, key_id, ehr_id_sealed FROM plan_instance WHERE instance_id = $1",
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
) -> Result<(), InstanceError> {
    let materialised = plan();
    let mut tx = store.pool().begin().await.unwrap();
    restart(
        &mut tx,
        &Restart {
            old,
            new,
            artefact,
            materialised: &materialised,
            at: "2026-12-10T10:00:00Z",
            data_category: "default",
            retain_until_micros: 1_900_000_000_000_000,
        },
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
            Err(InstanceError::Artefact(ArtefactError::Retired))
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
        format!("UPDATE plan_instance SET plan_state = 'active' WHERE instance_id = '{running}'"),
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
            Err(InstanceError::Artefact(ArtefactError::NotApproved))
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
            Err(InstanceError::Artefact(ArtefactError::Unknown))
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
            Err(InstanceError::NotANewVersion)
        ),
        "another artefact's plan is no new version"
    );
    assert!(
        matches!(
            restart_to(&V1, Uuid::from_u128(12)).await,
            Err(InstanceError::NotANewVersion)
        ),
        "the same version is no new version"
    );
    restart_to(&V2, new).await.unwrap();

    let (artefact, plan_state, _, _) = instance_row(&application, old).await;
    assert_eq!(
        (V1.to_vec(), ABANDONED),
        (artefact, plan_state.as_str()),
        "the old instance ends abandoned on its own version"
    );
    assert_eq!(
        (V2.to_vec(), MATERIALISED.to_owned(), KEY, SEALED.to_vec()),
        instance_row(&application, new).await,
        "the new instance runs the new version for the same subject"
    );
    assert_eq!(
        Some(("replaced_by".to_owned(), new.to_string())),
        last_link(&application, old).await,
        "the old history names the new instance"
    );
    assert_eq!(
        Some(("replaces".to_owned(), old.to_string())),
        last_link(&application, new).await,
        "the new history's root names the old instance"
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
            Err(InstanceError::Ended(state)) if state == ABANDONED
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
    let materialised = plan();
    let mut tx = application.pool().begin().await.unwrap();
    let refused = restart(
        &mut tx,
        &Restart {
            old,
            new: Uuid::from_u128(21),
            artefact: &V2,
            materialised: &materialised,
            at: "2026-12-10T10:00:00Z",
            data_category: "default",
            retain_until_micros: 1_900_000_000_000_000,
        },
    )
    .await;
    assert!(
        matches!(
            refused,
            Err(InstanceError::Artefact(ArtefactError::Retired))
        ),
        "a retired version takes no new instance: {refused:?}"
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        "materialised",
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
            "UPDATE plan_instance SET artefact_hash = '\\x{}' WHERE instance_id = '{id}'",
            hex::encode(V2)
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        "plan_instance_keeps_artefact",
        constraint(&error),
        "no live migration to a new version"
    );
}
