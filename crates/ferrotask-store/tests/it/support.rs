// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The suite's harness: the gate, the started and migrated PostgreSQL, a
//! login role per group role, and the refusal codes.

use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::transport::StoreOptions;
use ferrotask_testkit::containers::{E2E_GATE, E2E_GATE_VALUE, Postgres, e2e_enabled, postgres};
use sqlx::AssertSqlSafe;
use sqlx::postgres::PgQueryResult;

/// Returns whether the case may run, saying on standard error why not.
pub(crate) fn admitted(case: &str) -> bool {
    let admitted = e2e_enabled();
    if !admitted {
        eprintln!("skipped {case}: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers");
    }
    admitted
}

/// The options of `url`, verified under the container's authority.
pub(crate) fn options(postgres: &Postgres, url: &str) -> StoreOptions {
    StoreOptions::from_url(&SecretUrl::new(url))
        .unwrap()
        .with_root_certificate(postgres.ca().as_bytes().to_vec())
}

/// The superuser's options, the schema owner the migrations run as.
pub(crate) fn owner(postgres: &Postgres) -> StoreOptions {
    options(postgres, &postgres.url())
}

/// A started PostgreSQL with the migrations applied, and the owner's pool.
pub(crate) async fn migrated() -> (Postgres, Store) {
    let postgres = postgres().await.unwrap();
    migrate(&owner(&postgres)).await.unwrap();
    let store = Store::connect(&owner(&postgres), 2).await.unwrap();
    (postgres, store)
}

/// Creates a login role that is a member of `group`, and returns a pool
/// connected as it.
pub(crate) async fn login_as(postgres: &Postgres, owner: &Store, group: &str) -> Store {
    let login = format!("{group}_login");
    run(
        owner,
        format!("CREATE ROLE {login} LOGIN PASSWORD '{login}' IN ROLE {group}"),
    )
    .await
    .unwrap();
    let url = postgres.url();
    let (_, rest) = url.split_once('@').unwrap();
    let url = format!("postgres://{login}:{login}@{rest}");
    Store::connect(&options(postgres, &url), 2).await.unwrap()
}

/// Runs `statement`, a test's own SQL, as `store`.
pub(crate) async fn run(
    store: &Store,
    statement: impl Into<String>,
) -> Result<PgQueryResult, sqlx::Error> {
    sqlx::raw_sql(AssertSqlSafe(statement.into()))
        .execute(store.pool())
        .await
}

/// The SQLSTATE of a refused statement.
pub(crate) fn sqlstate(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .unwrap()
        .into_owned()
}

/// The constraint a refused statement names.
pub(crate) fn constraint(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .and_then(|error| error.constraint())
        .unwrap()
        .to_owned()
}
