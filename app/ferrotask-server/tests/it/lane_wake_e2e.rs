// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The wake-ups of the commit and recovery lanes against the store (#1000):
//! a point made or released while the commit lane rests notifies its
//! channel, the lane's own claim does not, and the lane's next due instant
//! is the point's retry; safe mode entered while the recovery lane rests
//! notifies its channel. Each case says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

use std::time::Duration;

use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::store::Store;
use ferrotask_store::wake;
use sqlx::postgres::PgListener;
use uuid::Uuid;

use crate::deploy_e2e::run_sql;
use crate::settings_e2e::{admitted, stores};

/// A listener on `channel` of `store`.
async fn listening(store: &Store, channel: &str) -> PgListener {
    let mut listener = PgListener::connect_with(store.pool()).await.unwrap();
    listener.listen(channel).await.unwrap();
    listener
}

/// Whether `listener` hears a notification within `within`.
async fn heard(listener: &mut PgListener, within: Duration) -> bool {
    tokio::time::timeout(within, listener.recv()).await.is_ok()
}

#[tokio::test]
async fn a_point_made_or_released_while_the_commit_lane_rests_wakes_it_and_its_claim_does_not() {
    const CASE: &str =
        "a_point_made_or_released_while_the_commit_lane_rests_wakes_it_and_its_claim_does_not";
    if !admitted(CASE) {
        return;
    }
    let stores = stores().await;
    let mut listener = listening(&stores.owner, wake::COMMIT).await;
    let at_rest = wake::commit(stores.application.pool()).await.unwrap();
    assert_eq!(None, at_rest.at, "no point waits");

    let id = Uuid::now_v7();
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256('{id}'::bytea), 'tp', 'org.example::openEHR-PROC-WORK_PLAN.woken.v1.0.0', '1.0.0', '{id}'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO subject_key (key_id, ehr_index, wrapped_key, kek_id, lookup_key_id, ehr_id_sealed, \
             ehr_index_algorithm, wrap_algorithm, seal_algorithm) \
             VALUES ('{id}', sha256('{id}'::bytea), '\\x01', 'kek-1', 'lookup-1', decode(repeat('dd', 40), 'hex'), \
             'hmac-sha-256', 'aes-256-kwp', 'aes-256-gcm'); \
             INSERT INTO commit_point (commit_id, decision_uid, act_sealed, artefact_hash, commit_key, template_id, key_id, \
               ehr_id_sealed, composition_sealed, commit_state, seal_algorithm) \
             VALUES ('{id}', '{id}', decode(repeat('cc', 40), 'hex'), sha256('{id}'::bytea), '{id}::/definition/tasks/1::woken::1', 'woken.v1', \
               '{id}', decode(repeat('aa', 40), 'hex'), decode(repeat('bb', 40), 'hex'), 'intent', 'aes-256-gcm')"
        ),
    )
    .await;
    assert!(
        heard(&mut listener, Duration::from_secs(5)).await,
        "a point made wakes the lane"
    );

    run_sql(
        &stores.owner,
        format!(
            "UPDATE commit_point SET claimed_by = 'replica-a', \
             claimed_until = clock_timestamp() + interval '1 minute' WHERE commit_id = '{id}'"
        ),
    )
    .await;
    assert!(
        !heard(&mut listener, Duration::from_secs(1)).await,
        "the lane's own claim wakes nothing"
    );
    let leased = wake::commit(stores.application.pool()).await.unwrap();
    let left = leased.at.unwrap().duration_since(leased.now).as_secs_f64();
    assert!((50.0..=60.0).contains(&left), "the lease holds it: {left}");

    run_sql(
        &stores.owner,
        format!(
            "UPDATE commit_point SET claimed_by = NULL, claimed_until = NULL, attempts = 1, \
             next_attempt_at = clock_timestamp() + interval '30 seconds' WHERE commit_id = '{id}'"
        ),
    )
    .await;
    assert!(
        heard(&mut listener, Duration::from_secs(5)).await,
        "a point released for its retry wakes the lane"
    );
    let retry = wake::commit(stores.application.pool()).await.unwrap();
    let left = retry.at.unwrap().duration_since(retry.now).as_secs_f64();
    assert!((20.0..=30.0).contains(&left), "the retry is next: {left}");
}

#[tokio::test]
async fn safe_mode_entered_while_the_recovery_lane_rests_wakes_it() {
    if !admitted("safe_mode_entered_while_the_recovery_lane_rests_wakes_it") {
        return;
    }
    let stores = stores().await;
    let mut listener = listening(&stores.owner, wake::RECOVERY).await;
    assert!(
        !heard(&mut listener, Duration::from_secs(1)).await,
        "nothing wakes a lane at rest"
    );
    let lane = stores.lane(&stores.application);
    enter_safe_mode(
        stores.application.pool(),
        lane.signer(),
        lane.view().highest,
    )
    .await
    .unwrap();
    assert!(
        heard(&mut listener, Duration::from_secs(5)).await,
        "safe mode wakes the recovery lane"
    );
}
