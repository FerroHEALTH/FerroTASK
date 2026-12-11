// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The testkit's store primary with a streaming standby behind one address
//! (PostgreSQL 19 documentation, section 26.2): what the primary committed
//! reaches the standby, and after the primary is fenced and the standby
//! promoted the address leads to a writable server on a new timeline.

use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_store::store::Store;
use ferrotask_store::transport::StoreOptions;
use ferrotask_testkit::standby::standby_pair;

use crate::support::{admitted, run};

const TIMELINE: &str =
    "SELECT timeline_id::bigint FROM pg_split_walfile_name(pg_walfile_name(pg_current_wal_lsn()))";

async fn connect(url: &str, ca: &str) -> Store {
    let options = StoreOptions::from_url("store.url", &SecretUrl::new(url))
        .unwrap()
        .with_root_certificate(ca.as_bytes().to_vec());
    Store::connect(&options, 1).await.unwrap()
}

#[tokio::test]
async fn a_promoted_standby_serves_the_primarys_data_on_a_new_timeline() {
    if !admitted("a_promoted_standby_serves_the_primarys_data_on_a_new_timeline") {
        return;
    }
    let pair = standby_pair().await.unwrap();
    let primary = connect(&pair.url(), pair.ca()).await;
    run(
        &primary,
        "CREATE TABLE standby_probe (n int); INSERT INTO standby_probe VALUES (7)".to_owned(),
    )
    .await
    .unwrap();
    let before: i64 = sqlx::query_scalar(TIMELINE)
        .fetch_one(primary.pool())
        .await
        .unwrap();
    pair.promote().await.unwrap();

    let promoted = connect(&pair.url(), pair.ca()).await;
    let recovering: bool = sqlx::query_scalar("SELECT pg_is_in_recovery()")
        .fetch_one(promoted.pool())
        .await
        .unwrap();
    assert!(!recovering, "the address leads to the promoted standby");
    let after: i64 = sqlx::query_scalar(TIMELINE)
        .fetch_one(promoted.pool())
        .await
        .unwrap();
    assert!(
        after > before,
        "a promotion starts a new timeline: {before} to {after}"
    );
    let kept: i32 = sqlx::query_scalar("SELECT n FROM standby_probe")
        .fetch_one(promoted.pool())
        .await
        .unwrap();
    assert_eq!(7, kept, "what the primary committed reached the standby");
    run(&promoted, "INSERT INTO standby_probe VALUES (8)".to_owned())
        .await
        .unwrap();
}
