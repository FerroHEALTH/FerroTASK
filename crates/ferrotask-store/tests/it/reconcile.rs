// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's erasure reconciliation (`docs/architecture.md`
//! section 8.5): only `deleted` and `unknown` raise a candidate, a
//! dismissed candidate is raised again only after a change of status, each
//! unwrap is recorded, a key with no instance is reconciled, and the view
//! before deciding names no EHR id.

use ferrotask_store::erasure::ERASURE_CATEGORY;
use ferrotask_store::privacy::{Decision, Journal, decide};
use ferrotask_store::reconcile::{
    self, CHECKED_EVENT, ReconcileError, Status, UNWRAP_EVENT, open_candidates,
};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use uuid::Uuid;

use crate::journal_sink::{UNREAD, privacy};
use crate::support::{admitted, login_as, migrated, run};

const EHR: &str = "2a6f4c1e-8b3d-4f5a-9c7e-1d2b3a4c5e6f";
const OTHER_EHR: &str = "6e5d4c3b-2a19-4807-a6b5-c4d3e2f1a0b9";

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x61; 32]).unwrap()]).unwrap()
}

fn journal() -> Journal<'static> {
    Journal {
        signer: privacy(),
        view: UNREAD,
    }
}

fn deleted() -> Status {
    Status::Deleted {
        deleted_at: Some("2026-12-01T09:15:00.123456Z".to_owned()),
        audit_reference: Some("0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f".to_owned()),
    }
}

async fn count(store: &Store, statement: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(statement.to_owned()))
        .fetch_one(store.pool())
        .await
        .unwrap()
}

/// Dismisses `candidate` for the privacy officer with `reason`.
async fn dismiss(pool: &sqlx::PgPool, candidate: i64, reason: &str) {
    let mut tx = pool.begin().await.unwrap();
    decide(
        &mut tx,
        journal(),
        candidate,
        "privacy-officer",
        Decision::Dismissed { reason },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// The application role makes a key for `ehr`, as an evaluation does, with
/// no instance.
async fn key(application: &Store, ehr: &str) -> Uuid {
    subject::key_for(application.pool(), ehr, &lookup(), &kek())
        .await
        .unwrap()
        .key_id()
}

#[tokio::test]
async fn reconcile_unwraps_each_key_once_logged_and_reconciles_a_key_with_no_instance() {
    if !admitted("reconcile_unwraps_each_key_once_logged_and_reconciles_a_key_with_no_instance") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy_role = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let first = key(&application, EHR).await;
    let second = key(&application, OTHER_EHR).await;

    let subjects = reconcile::subjects(privacy_role.pool(), &kek())
        .await
        .unwrap();
    let mut found: Vec<(Uuid, String)> = subjects
        .iter()
        .map(|subject| (subject.key_id(), subject.ehr_id().to_owned()))
        .collect();
    found.sort();
    let mut expected = vec![(first, EHR.to_owned()), (second, OTHER_EHR.to_owned())];
    expected.sort();
    assert_eq!(found, expected, "every key, an evaluation's key included");
    for key_id in [first, second] {
        assert_eq!(
            count(
                &owner,
                &format!(
                    "SELECT count(*) FROM history WHERE instance_id = '{key_id}' \
                     AND event_kind = '{UNWRAP_EVENT}' AND data_category = '{ERASURE_CATEGORY}'"
                ),
            )
            .await,
            1,
            "each unwrap is recorded once"
        );
    }
    assert_eq!(
        count(
            &owner,
            &format!(
                "SELECT count(*) FROM history WHERE convert_from(body, 'UTF8') LIKE '%{EHR}%' \
                 OR convert_from(body, 'UTF8') LIKE '%{OTHER_EHR}%'"
            ),
        )
        .await,
        0,
        "no record names an EHR id"
    );
    let wrong = Kek::new("kek-2", &[0x4c; 32]).unwrap();
    assert!(matches!(
        reconcile::subjects(privacy_role.pool(), &wrong).await,
        Err(ReconcileError::KekMissing { .. })
    ));
    privacy_role.close().await;
    application.close().await;
    owner.close().await;
}

#[tokio::test]
async fn only_deleted_and_unknown_raise_and_a_dismissal_holds_until_the_status_changes() {
    if !admitted("only_deleted_and_unknown_raise_and_a_dismissal_holds_until_the_status_changes") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy_role = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let key_id = key(&application, EHR).await;
    let pool = privacy_role.pool();

    assert_eq!(
        reconcile::record(pool, key_id, &Status::Exists)
            .await
            .unwrap(),
        None,
        "a restricted EHR answers exists and raises nothing"
    );
    let unknown = reconcile::record(pool, key_id, &Status::Unknown)
        .await
        .unwrap()
        .expect("unknown raises a candidate");
    assert_eq!(
        reconcile::record(pool, key_id, &Status::Unknown)
            .await
            .unwrap(),
        None,
        "the same status raises no second candidate"
    );
    dismiss(pool, unknown, "the CDR was being migrated").await;
    assert_eq!(
        count(&owner, "SELECT count(*) FROM erasure_request").await,
        0,
        "a dismissal erases nothing"
    );
    assert_eq!(
        reconcile::record(pool, key_id, &Status::Unknown)
            .await
            .unwrap(),
        None,
        "a dismissed candidate is not raised again for the same status"
    );

    let changed = reconcile::record(pool, key_id, &deleted())
        .await
        .unwrap()
        .expect("unknown turning deleted raises anew");
    let (existence, deleted_at, reference): (String, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT existence, to_char(cdr_deleted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.US'), \
             cdr_audit_reference FROM erasure_candidate WHERE candidate_id = $1",
        )
        .bind(changed)
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(existence, "deleted");
    assert_eq!(deleted_at.as_deref(), Some("2026-12-01 09:15:00.123456"));
    assert_eq!(
        reference.as_deref(),
        Some("0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f")
    );
    dismiss(pool, changed, "kept under Art 17(3)(b)").await;
    assert_eq!(
        reconcile::record(pool, key_id, &deleted()).await.unwrap(),
        None,
        "a dismissed deleted candidate is not raised again while deleted"
    );
    assert_eq!(
        reconcile::record(pool, key_id, &Status::Exists)
            .await
            .unwrap(),
        None
    );
    assert!(
        reconcile::record(pool, key_id, &deleted())
            .await
            .unwrap()
            .is_some(),
        "exists then deleted again raises anew"
    );
    assert_eq!(
        count(
            &owner,
            &format!(
                "SELECT count(*) FROM history WHERE instance_id = '{key_id}' AND event_kind = '{CHECKED_EVENT}'"
            ),
        )
        .await,
        5,
        "only a change of status is recorded: exists, unknown, deleted, exists, deleted"
    );
    privacy_role.close().await;
    application.close().await;
    owner.close().await;
}

#[tokio::test]
async fn a_confirm_needs_a_cdr_reference_and_queues_the_erasure() {
    if !admitted("a_confirm_needs_a_cdr_reference_and_queues_the_erasure") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy_role = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let key_id = key(&application, EHR).await;
    let pool = privacy_role.pool();
    let candidate = reconcile::record(pool, key_id, &deleted())
        .await
        .unwrap()
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let refused = decide(
        &mut tx,
        journal(),
        candidate,
        "privacy-officer",
        Decision::Confirmed { cdr_reference: "" },
    )
    .await;
    assert!(
        refused.is_err(),
        "a confirm without a CDR reference is refused"
    );
    drop(tx);

    let mut tx = pool.begin().await.unwrap();
    decide(
        &mut tx,
        journal(),
        candidate,
        "privacy-officer",
        Decision::Confirmed {
            cdr_reference: "0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        count(
            &owner,
            &format!(
                "SELECT count(*) FROM erasure_request WHERE key_id = '{key_id}' AND origin = 'confirmed_candidate'"
            ),
        )
        .await,
        1
    );
    assert_eq!(open_candidates(pool).await.unwrap(), Vec::new());
    privacy_role.close().await;
    application.close().await;
    owner.close().await;
}

#[tokio::test]
async fn the_view_before_deciding_names_the_executions_and_no_ehr_id() {
    if !admitted("the_view_before_deciding_names_the_executions_and_no_ehr_id") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy_role = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let key = subject::key_for(application.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    run(
        &application,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
    )
    .await
    .unwrap();
    run(&application, crate::records::DEPLOY).await.unwrap();
    for (n, state) in [(1_u128, "active"), (2, "completed")] {
        let execution = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0c00 + n);
        let record =
            serde_json::to_vec(&crate::records::work_plan(execution, state, true)).unwrap();
        sqlx::query(
            "INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, key_id, record_sealed, seal_algorithm, \
             deployment_id, deployment_version, data_category) \
             VALUES ($1, decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'individual', $4, $2, $3, 'aes-256-gcm', \
             'dddddddd-0000-4000-8000-0000000000d1', 1, 'local|default')",
        )
        .bind(execution)
        .bind(key.key_id())
        .bind(
            key.seal(
                format!("work_plan_execution.record_sealed/{execution}").as_str(),
                &record,
            )
            .unwrap(),
        )
        .bind(state)
        .execute(application.pool())
        .await
        .unwrap();
    }
    let subjects = reconcile::subjects(privacy_role.pool(), &kek())
        .await
        .unwrap();
    assert_eq!(subjects.len(), 1);
    reconcile::record(privacy_role.pool(), key.key_id(), &deleted())
        .await
        .unwrap();

    let views = open_candidates(privacy_role.pool()).await.unwrap();
    assert_eq!(views.len(), 1);
    let view = &views[0];
    assert_eq!(view.key_id, key.key_id());
    assert_eq!(view.existence, "deleted");
    assert_eq!(
        view.cdr_audit_reference.as_deref(),
        Some("0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f")
    );
    assert!(view.cdr_deleted_at.is_some());
    assert!(view.checked_at.is_some(), "when the check ran");
    assert!(!view.erase_event, "no feed erase event was received");
    assert_eq!(view.executions.len(), 2);
    assert_eq!(view.running(), 1);
    assert!(
        view.executions
            .iter()
            .all(|execution| execution.artefact == hex::encode(crate::support::EMPTY_OBJECT))
    );
    assert!(
        !format!("{views:?}").contains(EHR),
        "the view names no EHR id"
    );
    privacy_role.close().await;
    application.close().await;
    owner.close().await;
}
