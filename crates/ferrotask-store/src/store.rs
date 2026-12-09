// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The connection pool of one database role, and the migrations the owner
//! role applies.
//!
//! The migrations run under the schema owner's credential, never under one
//! of the four roles the server and its jobs run as, because an owner holds
//! every privilege on its tables and is exempt from their row-level
//! policies. sqlx takes PostgreSQL's session advisory lock around a
//! migration run, so a second replica starting at the same time waits for
//! the first and then finds nothing left to apply. No specification governs
//! this: our own design.

use sqlx::Connection as _;
use sqlx::migrate::{MigrateError, Migrator};
use sqlx::postgres::{PgConnection, PgPool, PgPoolOptions};

use crate::transport::{SessionRefusal, StoreOptions, judge_session};

/// The forward-only migrations of the execution store, in order.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// The database roles the migrations create. A deployment grants each one
/// to the login role of the process that does its work.
pub const ROLES: [&str; 4] = [
    "ferrotask_application",
    "ferrotask_signer",
    "ferrotask_retention",
    "ferrotask_privacy",
];

/// A failure to reach the store or to migrate it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// The connection failed, or a session ran over anything but TLS 1.3.
    #[error("the store could not connect")]
    Connect(#[source] sqlx::Error),
    /// A migration failed or the advisory lock could not be taken.
    #[error("the store's migrations failed")]
    Migrate(#[source] MigrateError),
}

/// The connection pool of one database role, every session verified as TLS
/// 1.3.
#[derive(Debug, Clone)]
pub struct Store {
    pool: PgPool,
}

impl Store {
    /// Opens a pool of at most `connections` sessions, each checked to run
    /// over TLS 1.3 before it is handed out.
    ///
    /// # Errors
    ///
    /// [`StoreError::Connect`] when the first session cannot be opened, when
    /// the server's certificate or host name does not verify, or when the
    /// server reports the session as plaintext or as another TLS version.
    pub async fn connect(options: &StoreOptions, connections: u32) -> Result<Self, StoreError> {
        let pool = PgPoolOptions::new()
            .max_connections(connections)
            .after_connect(|connection, _meta| Box::pin(verify_session(connection)))
            .connect_with(options.connect().clone())
            .await
            .map_err(StoreError::Connect)?;
        Ok(Self { pool })
    }

    /// Returns a pool of at most `connections` sessions that opens none
    /// until one is asked for, each checked as [`Store::connect`] checks
    /// them, so a server starts while its database is down and reports it.
    #[must_use]
    pub fn lazy(options: &StoreOptions, connections: u32) -> Self {
        let pool = PgPoolOptions::new()
            .max_connections(connections)
            .after_connect(|connection, _meta| Box::pin(verify_session(connection)))
            .connect_lazy_with(options.connect().clone());
        Self { pool }
    }

    /// Returns the pool.
    #[must_use]
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Reads which migrations of this build the store's owner has applied.
    ///
    /// # Errors
    ///
    /// [`StoreError::Connect`] when no session opens or the read fails.
    pub async fn schema(&self) -> Result<Schema, StoreError> {
        let applied: Vec<i64> =
            sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success")
                .fetch_all(&self.pool)
                .await
                .map_err(StoreError::Connect)?;
        let missing = MIGRATOR
            .iter()
            .filter(|migration| !applied.contains(&migration.version))
            .count();
        Ok(if missing == 0 {
            Schema::Current
        } else {
            Schema::Behind { missing }
        })
    }

    /// Closes every session of the pool.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// How the store's schema stands against the migrations of this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schema {
    /// Every migration of this build is applied.
    Current,
    /// Some migrations of this build are not applied yet; `ferrotask migrate`
    /// applies them under the owner's credential.
    Behind {
        /// How many are missing.
        missing: usize,
    },
}

/// Applies every pending migration over one owner session, under the
/// advisory lock.
///
/// # Errors
///
/// [`StoreError::Connect`] as for [`Store::connect`], and
/// [`StoreError::Migrate`] when a migration fails, when an applied migration
/// differs from the one this build carries, or when the lock cannot be
/// taken.
pub async fn migrate(owner: &StoreOptions) -> Result<(), StoreError> {
    let mut connection = PgConnection::connect_with(owner.connect())
        .await
        .map_err(StoreError::Connect)?;
    verify_session(&mut connection)
        .await
        .map_err(StoreError::Connect)?;
    MIGRATOR
        .run(&mut connection)
        .await
        .map_err(StoreError::Migrate)?;
    connection.close().await.map_err(StoreError::Connect)
}

/// Asks the server how the session runs and refuses it unless over TLS 1.3.
async fn verify_session(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    let (ssl, version): (bool, Option<String>) = sqlx::query_as(
        "SELECT ssl, version FROM pg_catalog.pg_stat_ssl WHERE pid = pg_catalog.pg_backend_pid()",
    )
    .fetch_one(connection.as_mut())
    .await?;
    judge_session(ssl, version.as_deref()).map_err(refused)
}

/// Carries a refused session as the driver's TLS error.
fn refused(refusal: SessionRefusal) -> sqlx::Error {
    sqlx::Error::Tls(Box::new(refusal))
}
