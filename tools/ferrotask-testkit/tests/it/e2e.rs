// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The container smoke tests. Each says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

use ferrotask_testkit::containers::{
    E2E_GATE, E2E_GATE_VALUE, cdr, e2e_enabled, postgres, store_postgres,
};
use sqlx::Connection;
use sqlx::postgres::{PgConnectOptions, PgConnection};
use std::str::FromStr;

/// Returns whether the case may run, saying on standard error why not.
fn admitted(case: &str) -> bool {
    let admitted = e2e_enabled();
    if !admitted {
        eprintln!("skipped {case}: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers");
    }
    admitted
}

/// Returns the options of `url` with `ca` as the authority the client
/// verifies the server under.
fn verified(url: &str, ca: &str) -> PgConnectOptions {
    PgConnectOptions::from_str(url)
        .unwrap()
        .ssl_root_cert_from_pem(ca.as_bytes().to_vec())
}

#[tokio::test]
async fn postgres_serves_tls_1_3_to_a_verifying_client() {
    if !admitted("postgres_serves_tls_1_3_to_a_verifying_client") {
        return;
    }
    let postgres = postgres().await.unwrap();
    let mut connection = PgConnection::connect_with(&verified(&postgres.url(), postgres.ca()))
        .await
        .unwrap();
    let version: String = sqlx::query_scalar("SHOW server_version_num")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    let major = store_postgres().unwrap().tag.split('.').next().unwrap();
    assert!(
        version.starts_with(major),
        "the server is PostgreSQL {major}, got {version}"
    );
    let (ssl, protocol): (bool, Option<String>) =
        sqlx::query_as("SELECT ssl, version FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert!(ssl, "the connection runs over TLS");
    assert_eq!(
        Some("TLSv1.3".to_owned()),
        protocol,
        "the server speaks TLS 1.3 alone"
    );
    connection.close().await.unwrap();
}

#[tokio::test]
async fn postgres_refuses_a_plaintext_client_and_an_unknown_authority() {
    if !admitted("postgres_refuses_a_plaintext_client_and_an_unknown_authority") {
        return;
    }
    let postgres = postgres().await.unwrap();
    let plaintext = PgConnectOptions::from_str(&postgres.url_with_mode("disable")).unwrap();
    assert!(
        PgConnection::connect_with(&plaintext).await.is_err(),
        "a client without TLS is refused"
    );
    let stranger = verified(&postgres.url(), postgres.stranger_ca());
    assert!(
        PgConnection::connect_with(&stranger).await.is_err(),
        "a server outside the client's authority is refused"
    );
}

#[tokio::test]
async fn the_reference_cdr_answers_over_its_verified_database() {
    if !admitted("the_reference_cdr_answers_over_its_verified_database") {
        return;
    }
    let cdr = cdr().await.unwrap();
    let url = format!("{}/definition/template/adl1.4", cdr.base_url());
    let response = reqwest::Client::new()
        .get(&url)
        .header("Accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(
        reqwest::StatusCode::OK,
        response.status(),
        "the CDR lists its templates from its database at {url}"
    );
}
