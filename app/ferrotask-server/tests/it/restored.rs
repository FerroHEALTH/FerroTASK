// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A restore of an older store for the end-to-end cases: the store's
//! database is copied at a point and the copy later put back under the same
//! name, on the same cluster, as a point-in-time restore leaves it.

use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_store::store::Store;
use ferrotask_store::transport::StoreOptions;

use crate::deploy_e2e::run_sql;
use crate::settings_e2e::Database;

/// The superuser's connection to the cluster's maintenance database.
pub(crate) async fn maintenance(postgres: &Database) -> Store {
    let url = postgres.url().replace("/ferrotask?", "/postgres?");
    let options = StoreOptions::from_url("store.owner_url", &SecretUrl::new(url))
        .unwrap()
        .with_root_certificate(postgres.ca().as_bytes().to_vec());
    Store::connect(&options, 1).await.unwrap()
}

/// Ends every other session on the store's database; each pool opens a new
/// connection on its next use.
async fn disconnect(maintenance: &Store) {
    run_sql(
        maintenance,
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
         WHERE datname = 'ferrotask' AND pid <> pg_backend_pid()"
            .to_owned(),
    )
    .await;
}

/// Copies the store's database as it is now.
pub(crate) async fn copy(maintenance: &Store) {
    disconnect(maintenance).await;
    run_sql(
        maintenance,
        "CREATE DATABASE ferrotask_copy TEMPLATE ferrotask".to_owned(),
    )
    .await;
}

/// Puts the copy back in place of the store's database.
pub(crate) async fn restore(maintenance: &Store) {
    disconnect(maintenance).await;
    run_sql(
        maintenance,
        "DROP DATABASE ferrotask WITH (FORCE)".to_owned(),
    )
    .await;
    run_sql(
        maintenance,
        "CREATE DATABASE ferrotask TEMPLATE ferrotask_copy".to_owned(),
    )
    .await;
}
