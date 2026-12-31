// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reevaluation marks of a run written in one statement inside the
//! caller's transaction (`docs/architecture.md` section 10.1,
//! Recomputation): the run leaves the rows one insert per mark leaves, in
//! the same order, a mark already standing or named twice stays one, a run
//! in a transaction that rolls back leaves no mark, and a run naming a
//! module the store does not hold writes none of its marks. Each case says
//! it skipped and returns at once without `FERROTASK_E2E=1`.

use ferrotask_store::reevaluation;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::support::{admitted, application_store, bytea, run, sqlstate};

const EHR_A: &str = "8b4d5e6f-7081-4293-9da4-c5e6f708192a";
const EHR_B: &str = "9c5e6f70-8192-43a4-8eb5-d6f708192a3b";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

/// Stores the decision modules `module_one` and `module_two`, and returns
/// their content hashes.
async fn modules(owner: &Store) -> (Vec<u8>, Vec<u8>) {
    let mut hashes = Vec::new();
    for name in ["module_one", "module_two"] {
        let canonical = format!(r#"{{"declared":"{name}"}}"#);
        let hash: Vec<u8> = sqlx::query_scalar(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256($1), 'cds', $2, '1.0.0', $1, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) \
             RETURNING content_hash",
        )
        .bind(canonical.as_bytes())
        .bind(name)
        .fetch_one(owner.pool())
        .await
        .unwrap();
        hashes.push(hash);
    }
    let two = hashes.pop().unwrap();
    let one = hashes.pop().unwrap();
    (one, two)
}

/// Returns the subject keys of [`EHR_A`] and [`EHR_B`].
async fn keys(store: &Store) -> (Uuid, Uuid) {
    let a = subject::key_for(store.pool(), EHR_A, &lookup(), &kek())
        .await
        .unwrap()
        .key_id();
    let b = subject::key_for(store.pool(), EHR_B, &lookup(), &kek())
        .await
        .unwrap()
        .key_id();
    (a, b)
}

/// The marks `tx` sees, in mark order.
async fn marks(tx: &mut PgConnection) -> Vec<(Uuid, Option<Vec<u8>>)> {
    sqlx::query_as("SELECT key_id, artefact_hash FROM reevaluation ORDER BY mark_id")
        .fetch_all(&mut *tx)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_run_leaves_the_rows_one_insert_per_mark_leaves() {
    if !admitted("a_run_leaves_the_rows_one_insert_per_mark_leaves") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let (one, two) = modules(&owner).await;
    let (a, b) = keys(&store).await;
    let standing = format!(
        "INSERT INTO reevaluation (key_id, artefact_hash) VALUES ('{a}', {}); \
         INSERT INTO reevaluation (key_id) VALUES ('{b}')",
        bytea(&two)
    );
    run(&store, standing).await.unwrap();
    let run_of: Vec<(Uuid, &[u8])> = vec![
        (b, two.as_slice()),
        (a, one.as_slice()),
        (a, two.as_slice()),
        (b, one.as_slice()),
        (b, two.as_slice()),
    ];

    let mut tx = store.pool().begin().await.unwrap();
    reevaluation::mark(&mut tx, &run_of).await.unwrap();
    let batched = marks(&mut tx).await;
    tx.rollback().await.unwrap();

    let mut tx = store.pool().begin().await.unwrap();
    for (key_id, artefact_hash) in &run_of {
        sqlx::query(
            "INSERT INTO reevaluation (key_id, artefact_hash) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(key_id)
        .bind(artefact_hash)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    let one_by_one = marks(&mut tx).await;
    tx.rollback().await.unwrap();

    assert_eq!(
        one_by_one, batched,
        "a run's marks are the rows one insert per mark writes, in its order"
    );
    assert_eq!(
        vec![
            (a, Some(two.clone())),
            (b, None),
            (b, Some(two.clone())),
            (a, Some(one.clone())),
            (b, Some(one.clone())),
        ],
        batched,
        "a standing mark and a mark named twice stay one, and a mark of every module does not stand for one module"
    );
}

#[tokio::test]
async fn a_run_in_a_rolled_back_transaction_leaves_no_mark() {
    if !admitted("a_run_in_a_rolled_back_transaction_leaves_no_mark") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let (one, two) = modules(&owner).await;
    let (a, b) = keys(&store).await;
    let mut tx = store.pool().begin().await.unwrap();
    reevaluation::mark(&mut tx, &[(a, one.as_slice()), (b, two.as_slice())])
        .await
        .unwrap();
    assert_eq!(2, marks(&mut tx).await.len());
    let statements: i64 = sqlx::query_scalar("SELECT count(DISTINCT cmin::text) FROM reevaluation")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(1, statements, "one statement writes the run's marks");
    tx.rollback().await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM reevaluation")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(0, left, "a rolled-back run leaves no mark");
}

#[tokio::test]
async fn a_run_naming_a_module_the_store_does_not_hold_writes_none_of_its_marks() {
    if !admitted("a_run_naming_a_module_the_store_does_not_hold_writes_none_of_its_marks") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let (one, _two) = modules(&owner).await;
    let (a, b) = keys(&store).await;
    let unknown = [0xab_u8; 32];
    let mut conn = store.pool().acquire().await.unwrap();
    let refused = reevaluation::mark(&mut conn, &[(a, one.as_slice()), (b, unknown.as_slice())])
        .await
        .unwrap_err();
    assert_eq!(
        "23503",
        sqlstate(&refused),
        "a mark of a module the store does not hold is a foreign key violation"
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM reevaluation")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(0, left, "a refused run writes none of its marks");
}

// NOTE: docs/architecture.md section 9.4: two evaluations of one subject never run at once.
#[tokio::test]
async fn a_second_replica_takes_no_mark_of_a_subject_the_first_evaluates() {
    if !admitted("a_second_replica_takes_no_mark_of_a_subject_the_first_evaluates") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let (one, two) = modules(&owner).await;
    let (a, b) = keys(&store).await;
    let mut tx = store.pool().begin().await.unwrap();
    reevaluation::mark(&mut tx, &[(a, &one), (a, &two), (b, &one)])
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut first = store.pool().begin().await.unwrap();
    let mut second = store.pool().begin().await.unwrap();
    let of = |marks: Vec<reevaluation::Mark>| -> Vec<Uuid> {
        marks.into_iter().map(|mark| mark.key_id).collect()
    };
    assert_eq!(
        vec![a],
        of(reevaluation::take(&mut first, 1).await.unwrap())
    );
    assert_eq!(
        vec![b],
        of(reevaluation::take(&mut second, 16).await.unwrap())
    );
}
