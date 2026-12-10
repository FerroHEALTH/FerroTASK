// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every session runs over TLS 1.3 with the server verified.

use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_store::store::{Store, StoreError};
use ferrotask_store::transport::{StoreOptions, TransportError};
use ferrotask_testkit::containers::postgres;

use crate::support::{admitted, owner};

#[tokio::test]
async fn a_verified_session_runs_over_tls_1_3() {
    if !admitted("a_verified_session_runs_over_tls_1_3") {
        return;
    }
    let postgres = postgres().await.unwrap();
    let store = Store::connect(&owner(&postgres), 1).await.unwrap();
    let version: String =
        sqlx::query_scalar("SELECT version FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!("TLSv1.3", version, "the session runs over TLS 1.3");
}

#[tokio::test]
async fn a_server_under_another_authority_is_refused() {
    if !admitted("a_server_under_another_authority_is_refused") {
        return;
    }
    let postgres = postgres().await.unwrap();
    let stranger = StoreOptions::from_url("store.url", &SecretUrl::new(postgres.url()))
        .unwrap()
        .with_root_certificate(postgres.stranger_ca().as_bytes().to_vec());
    let refused = Store::connect(&stranger, 1).await;
    assert!(
        matches!(refused, Err(StoreError::Connect(_))),
        "a chain to another authority is refused"
    );
}

#[tokio::test]
async fn a_url_that_does_not_verify_never_reaches_the_server() {
    if !admitted("a_url_that_does_not_verify_never_reaches_the_server") {
        return;
    }
    let postgres = postgres().await.unwrap();
    for mode in ["disable", "allow", "prefer", "require", "verify-ca"] {
        let refused =
            StoreOptions::from_url("store.url", &SecretUrl::new(postgres.url_with_mode(mode)));
        assert!(
            matches!(refused, Err(TransportError::Refused(_))),
            "sslmode={mode} is refused"
        );
    }
}
