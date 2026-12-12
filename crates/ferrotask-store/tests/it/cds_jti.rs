// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS client JWT replay record (docs/architecture.md section 11.2):
//! a `jti` is admitted once across replicas within its window, and its
//! key may be used again once the window ended.

use ferrotask_store::replay::first_use;

use crate::support::{admitted, login_as, migrated};

/// A key in the form `ferrohealth-smart` gives a `jti`: 43 base64url
/// characters.
const PROOF: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn micros_from_now(seconds: i64) -> i64 {
    jiff::Timestamp::now().as_microsecond() + seconds * 1_000_000
}

#[tokio::test]
async fn a_jti_is_admitted_once_across_replicas_within_its_window() {
    if !admitted("a_jti_is_admitted_once_across_replicas_within_its_window") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let one = login_as(&postgres, &owner, "ferrotask_application").await;
    let other = login_as(&postgres, &owner, "ferrotask_application").await;
    let until = micros_from_now(60);
    let (first, second) = tokio::join!(
        first_use(one.pool(), PROOF, until),
        first_use(other.pool(), PROOF, until)
    );
    let admitted: Vec<bool> = vec![first.unwrap(), second.unwrap()];
    assert_eq!(
        admitted.iter().filter(|seen| **seen).count(),
        1,
        "exactly one replica admits the jti: {admitted:?}"
    );
    assert!(
        !first_use(one.pool(), PROOF, until).await.unwrap(),
        "a replay"
    );
}

#[tokio::test]
async fn a_jti_whose_window_ended_may_be_recorded_again() {
    if !admitted("a_jti_whose_window_ended_may_be_recorded_again") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    assert!(
        first_use(store.pool(), PROOF, micros_from_now(-1))
            .await
            .unwrap()
    );
    assert!(
        first_use(store.pool(), PROOF, micros_from_now(60))
            .await
            .unwrap(),
        "an ended window holds no record"
    );
    assert!(
        !first_use(store.pool(), PROOF, micros_from_now(60))
            .await
            .unwrap()
    );
}
