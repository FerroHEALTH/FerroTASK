// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `serve` at rest: with no request and every lane running (the scheduler,
//! the journal publisher, the change, recovery, commit, dispatch and
//! cancellation, and subscription delivery lanes), its lanes run at most
//! [`IDLE_TRANSACTIONS_PER_SECOND`] transactions a second against the
//! store, counted by `pg_stat_database` over [`WINDOW`] once the server is
//! ready (#1000, the family's idle limit). The case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

use std::time::Duration;

use ferrotask_testkit::containers::postgres;
use sqlx::AssertSqlSafe;

use crate::settings_e2e::admitted;
use crate::support::{Journal, file, free_address, job, job_stores, job_urls, serve, terminate};

/// The family's idle limit, and `ferrohealth-perf`'s default.
const IDLE_TRANSACTIONS_PER_SECOND: i64 = 5;

/// How long the count settles once the server is ready: an idle backend
/// reports its transactions within ten seconds (PostgreSQL 18, "The
/// Cumulative Statistics System"), so the start's own are counted before
/// the window opens.
const SETTLE: Duration = Duration::from_secs(11);

/// How long the server is watched at rest.
const WINDOW: Duration = Duration::from_secs(30);

/// The transactions the store's database has committed and rolled back.
async fn transactions(owner: &ferrotask_store::store::Store) -> i64 {
    sqlx::query_scalar(
        "SELECT (xact_commit + xact_rollback)::bigint FROM pg_stat_database \
         WHERE datname = current_database()",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn serve_at_rest_runs_at_most_5_transactions_a_second() {
    if !admitted("serve_at_rest_runs_at_most_5_transactions_a_second") {
        return;
    }
    let postgres = postgres().await.unwrap();
    let urls = job_urls(&postgres);
    let journal = Journal::new();
    let spool = crate::access::Spool::new();
    let address = free_address();
    let generated = rcgen::generate_simple_self_signed(vec!["cdr.example".to_owned()]).unwrap();
    let assertion = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65).unwrap();
    let (key, roots) = (
        file(&assertion.serialize_pem()),
        file(&generated.cert.pem()),
    );
    let (key, roots) = (key.path().display(), roots.path().display());
    let config = file(&format!(
        "profile = \"development\"\n\
         [server]\nlisten = \"{address}\"\nshutdown_timeout = \"5s\"\n\
         [store]\nurl = \"{}\"\nowner_url = \"{}\"\n\
         [auth]\npublic_url = \"https://ferrotask.example\"\n\
         [keys]\n{}[[keys.lookup]]\nid = \"lookup-a\"\nsecret = \"{}\"\n\
         [keys.kek]\nid = \"kek-1\"\nsecret = \"{}\"\n\
         [credentials.service_cdr.oauth]\ntoken_endpoint = \"https://127.0.0.1:9/token\"\n\
         client_id = \"ferrotask\"\nclient_auth = \"private_key_jwt\"\nprivate_key_file = \"{key}\"\n\
         [credentials.service_cdr.tls]\ntrust_roots_file = \"{roots}\"\n\
         [credentials.outbound]\ntrust_roots_file = \"{roots}\"\n\
         [[credentials.systems]]\nservice = \"https://lab.example/orders\"\n\
         [credentials.systems.endpoint]\nurl = \"https://127.0.0.1:9\"\n\
         [credentials.systems.endpoint.tls]\ntrust_roots_file = \"{roots}\"\n{}{}",
        urls.application,
        urls.owner,
        journal.key_line(),
        "6c".repeat(32),
        "4b".repeat(32),
        spool.table(),
        journal.sink_table()
    ));
    let output = job(config.path(), &["migrate"]);
    assert!(output.status.success(), "{output:?}");
    let (owner, _application) = job_stores(urls.owner.clone(), urls.application.clone()).await;
    let server = serve(config.path(), address);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !job(config.path(), &["healthcheck"]).status.success() {
        assert!(std::time::Instant::now() < deadline, "ready within 20 s");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    tokio::time::sleep(SETTLE).await;
    sqlx::raw_sql(AssertSqlSafe(
        "CREATE EXTENSION IF NOT EXISTS pg_stat_statements; SELECT pg_stat_statements_reset()"
            .to_owned(),
    ))
    .execute(owner.pool())
    .await
    .unwrap();
    let before = transactions(&owner).await;
    tokio::time::sleep(WINDOW).await;
    let after = transactions(&owner).await;
    let top: Vec<(i64, String)> = sqlx::query_as(
        "SELECT calls, left(regexp_replace(query, '\\s+', ' ', 'g'), 120) FROM pg_stat_statements \
         ORDER BY calls DESC LIMIT 25",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    let status = terminate(server, Duration::from_secs(10));
    assert!(status.success(), "{status:?}");
    // NOTE: no specification governs this: our own design; the two reads of the count are this test's own.
    let ran = after - before - 2;
    let window = i64::try_from(WINDOW.as_secs()).unwrap();
    let statements = top
        .iter()
        .map(|(calls, query)| format!("{calls:>5} {query}"))
        .collect::<Vec<_>>()
        .join("\n");
    eprintln!("{ran} transactions in {window} s at rest:\n{statements}");
    assert!(
        ran <= IDLE_TRANSACTIONS_PER_SECOND * window,
        "{ran} transactions in {window} s at rest:\n{statements}"
    );
}
