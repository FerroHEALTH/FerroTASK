// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `migrate` under the schema owner and `serve` as the application role,
//! against PostgreSQL 19 (or 18) over TLS 1.3. Each case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

use std::time::Duration;

use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrotask_testkit::containers::{E2E_GATE, E2E_GATE_VALUE, e2e_enabled, postgres};
use sqlx::AssertSqlSafe;

use crate::support::{file, free_address, job, serve, terminate};

#[tokio::test]
async fn serve_is_ready_once_the_owner_has_migrated() {
    if !e2e_enabled() {
        eprintln!(
            "skipped serve_is_ready_once_the_owner_has_migrated: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers"
        );
        return;
    }
    let postgres = postgres().await.unwrap();
    let ca = file(postgres.ca());
    let root = ca.path().display();
    let owner = format!("{}&sslrootcert={root}", postgres.url());
    let (_, rest) = postgres
        .url()
        .split_once('@')
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .unwrap();
    let application = format!("postgres://task_app:task_app@{rest}&sslrootcert={root}");
    let key =
        Key::generate(&["FerroTASK application journal <journal@ferrotask.invalid>"]).unwrap();
    let key_file = file(
        &String::from_utf8(encode(&[key.signed().clone()], Encoding::Armored).unwrap()).unwrap(),
    );
    let address = free_address();
    let config = file(&format!(
        "profile = \"development\"\n\
         [server]\nlisten = \"{address}\"\nshutdown_timeout = \"5s\"\n\
         [store]\nurl = \"{application}\"\nowner_url = \"{owner}\"\n\
         [keys]\njournal_file = \"{}\"\n",
        key_file.path().display()
    ));
    let server = serve(config.path(), address);
    let output = job(config.path(), &["healthcheck"]);
    assert!(!output.status.success(), "not ready before the migrations");

    let output = job(config.path(), &["migrate"]);
    assert!(output.status.success(), "{output:?}");
    let options = ferrotask_store::transport::StoreOptions::from_url(
        "store.owner_url",
        &ferrohealth_secret::secret_url::SecretUrl::new(owner),
    )
    .unwrap();
    let store = ferrotask_store::store::Store::connect(&options, 1)
        .await
        .unwrap();
    sqlx::raw_sql(AssertSqlSafe(
        "CREATE ROLE task_app LOGIN PASSWORD 'task_app' IN ROLE ferrotask_application".to_owned(),
    ))
    .execute(store.pool())
    .await
    .unwrap();

    // NOTE: FerroTASK #277, docs/architecture.md section 25.11: the replica reads the
    // seeded settings within one refresh tick of the migration.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let output = loop {
        let output = job(config.path(), &["healthcheck"]);
        if output.status.success() || std::time::Instant::now() > deadline {
            break output;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert!(output.status.success(), "ready once migrated: {output:?}");
    let status = terminate(server, Duration::from_secs(10));
    assert!(status.success(), "{status:?}");
}
