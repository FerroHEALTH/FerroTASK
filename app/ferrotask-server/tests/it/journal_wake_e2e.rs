// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal publisher wakes on an entry another lane writes
//! (`docs/architecture.md` section 8.5, #1025): with its retry interval an
//! hour, a settings change committed through a lane of its own reaches the
//! sink within seconds, so the publisher runs on the notification and not
//! on a clock. The case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrotask_operator_api::settings::Group;
use ferrotask_server::settings::snapshot::SettingsCache;

use crate::hooks_e2e::set;
use crate::settings_e2e::{admitted, certificates, seeded};

/// The rows of the outbox the publisher has not appended to the sink.
async fn unpublished(stores: &crate::settings_e2e::Stores) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM journal_outbox WHERE published_at IS NULL")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap()
}

/// Waits up to `bound` for every outbox row to be published.
async fn drained(stores: &crate::settings_e2e::Stores, bound: Duration) -> bool {
    let deadline = Instant::now() + bound;
    while Instant::now() < deadline {
        if unpublished(stores).await == 0 {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test]
async fn an_entry_another_lane_writes_is_published_on_its_notification() {
    if !admitted("an_entry_another_lane_writes_is_published_on_its_notification") {
        return;
    }
    let stores = seeded().await;
    set(
        &stores,
        Group::Journal,
        r#"{"publish_interval_seconds":3600}"#,
    )
    .await;
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let publisher = stores.lane(&stores.application);
    let (_stop, stopped) = tokio::sync::watch::channel(false);
    let following = tokio::spawn(Arc::clone(&publisher).follow(cache, certificates(), stopped));
    assert!(
        drained(&stores, Duration::from_secs(10)).await,
        "the first pass publishes what is there"
    );
    set(
        &stores,
        Group::Locale,
        r#"{"default_language":"nl","time_zone":"Europe/Amsterdam","territory":"NL"}"#,
    )
    .await;
    assert!(
        drained(&stores, Duration::from_secs(10)).await,
        "an entry another lane wrote is published within seconds, not at the hourly retry"
    );
    following.abort();
}
