// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The subject keys of a set of EHRs made inside a caller's transaction
//! (`docs/architecture.md` section 8.5): one statement finds or makes every
//! key, a key made in a transaction that rolls back is gone, a key the
//! store already holds is answered as it is, two makers of one EHR make
//! one row, and a row wrapped under another key-encryption key is refused.

use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, SubjectError};

use crate::support::{admitted, application_store};

const EHR_A: &str = "5e1a2b3c-4d5e-4f60-8a71-92b3c4d5e6f7";
const EHR_B: &str = "6f2b3c4d-5e6f-4071-9b82-a3c4d5e6f708";
const EHR_C: &str = "7a3c4d5e-6f70-4182-8c93-b4d5e6f70819";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

async fn rows(store: &Store) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM subject_key")
        .fetch_one(store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_keys_a_rolled_back_transaction_made_are_gone() {
    if !admitted("the_keys_a_rolled_back_transaction_made_are_gone") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let mut tx = store.pool().begin().await.unwrap();
    let keys = subject::make::keys_for(&mut tx, &[EHR_A, EHR_B], &lookup(), &kek())
        .await
        .unwrap();
    assert_eq!(2, keys.len());
    tx.rollback().await.unwrap();
    assert_eq!(
        0,
        rows(&store).await,
        "a rolled-back transaction leaves no key"
    );
}

#[tokio::test]
async fn the_keys_of_a_set_are_made_once_and_agree_with_the_key_of_each_ehr() {
    if !admitted("the_keys_of_a_set_are_made_once_and_agree_with_the_key_of_each_ehr") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let held = subject::key_for(store.pool(), EHR_A, &lookup(), &kek())
        .await
        .unwrap()
        .key_id();
    let mut tx = store.pool().begin().await.unwrap();
    let keys = subject::make::keys_for(&mut tx, &[EHR_B, EHR_A, EHR_C, EHR_B], &lookup(), &kek())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        vec![EHR_A, EHR_B, EHR_C],
        keys.keys().map(String::as_str).collect::<Vec<_>>(),
        "one key per distinct EHR"
    );
    assert_eq!(
        held,
        keys[EHR_A].key_id(),
        "a held key is answered as it is"
    );
    assert_eq!(3, rows(&store).await);
    for ehr in [EHR_A, EHR_B, EHR_C] {
        let again = subject::key_for(store.pool(), ehr, &lookup(), &kek())
            .await
            .unwrap();
        assert_eq!(keys[ehr].key_id(), again.key_id(), "{ehr}");
    }
}

#[tokio::test]
async fn two_transactions_making_the_key_of_one_ehr_make_one_row() {
    if !admitted("two_transactions_making_the_key_of_one_ehr_make_one_row") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let mut first = store.pool().begin().await.unwrap();
    let made = subject::make::keys_for(&mut first, &[EHR_A], &lookup(), &kek())
        .await
        .unwrap();
    let pool = store.pool().clone();
    let second = tokio::spawn(async move {
        let mut tx = pool.begin().await.unwrap();
        let keys = subject::make::keys_for(&mut tx, &[EHR_A, EHR_B], &lookup(), &kek())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        keys[EHR_A].key_id()
    });
    first.commit().await.unwrap();
    assert_eq!(made[EHR_A].key_id(), second.await.unwrap());
    assert_eq!(2, rows(&store).await);
}

#[tokio::test]
async fn a_row_wrapped_under_another_key_encryption_key_is_refused() {
    if !admitted("a_row_wrapped_under_another_key_encryption_key_is_refused") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let other = Kek::new("kek-2", &[0x5c; 32]).unwrap();
    let held = subject::key_for(store.pool(), EHR_A, &lookup(), &other)
        .await
        .unwrap()
        .key_id();
    let mut tx = store.pool().begin().await.unwrap();
    let refused = subject::make::keys_for(&mut tx, &[EHR_A, EHR_B], &lookup(), &kek())
        .await
        .unwrap_err();
    tx.rollback().await.unwrap();
    assert!(
        matches!(&refused, SubjectError::KekMissing { key_id, kek_id } if *key_id == held && kek_id == "kek-2"),
        "{refused:?}"
    );
    assert_eq!(1, rows(&store).await, "the refusal makes no key");
}
