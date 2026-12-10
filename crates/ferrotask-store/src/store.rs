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

/// The per-purpose migration files of the execution store, in order.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// The database roles the migrations create. A deployment grants each one
/// to the login role of the process that does its work.
pub const ROLES: [&str; 4] = [
    "ferrotask_application",
    "ferrotask_signer",
    "ferrotask_retention",
    "ferrotask_privacy",
];

/// The oldest PostgreSQL the store runs on, 18, as a `server_version_num`.
///
/// The family runs 19 by default and the store keeps 18 for
/// operators who have not moved yet. No specification governs the minimum:
/// our own design.
pub const MINIMUM_SERVER_VERSION: i32 = 180_000;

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
    /// The server runs a PostgreSQL older than [`MINIMUM_SERVER_VERSION`].
    #[error(
        "the store runs PostgreSQL server_version_num {found}, and FerroTASK needs PostgreSQL 18 or newer ({required})"
    )]
    UnsupportedServer {
        /// The `server_version_num` the server reported.
        found: i32,
        /// [`MINIMUM_SERVER_VERSION`].
        required: i32,
    },
}

/// The connection pool of one database role, every session verified as TLS
/// 1.3.
#[derive(Debug, Clone)]
pub struct Store {
    pool: PgPool,
}

impl Store {
    /// Opens a pool of at most `connections` sessions, each checked to run
    /// over TLS 1.3 before it is handed out, and refuses a server older
    /// than [`MINIMUM_SERVER_VERSION`].
    ///
    /// # Errors
    ///
    /// [`StoreError::Connect`] when the first session cannot be opened, when
    /// the server's certificate or host name does not verify, or when the
    /// server reports the session as plaintext or as another TLS version,
    /// and [`StoreError::UnsupportedServer`] when it runs an older
    /// PostgreSQL.
    pub async fn connect(options: &StoreOptions, connections: u32) -> Result<Self, StoreError> {
        let pool = PgPoolOptions::new()
            .max_connections(connections)
            .after_connect(|connection, _meta| Box::pin(verify_session(connection)))
            .connect_with(options.connect().clone())
            .await
            .map_err(StoreError::Connect)?;
        let mut connection = pool.acquire().await.map_err(StoreError::Connect)?;
        check_server(&mut connection).await?;
        drop(connection);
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

    /// Reads how the migrations the store's owner applied stand against
    /// this build's.
    ///
    /// # Errors
    ///
    /// [`StoreError::Connect`] when no session opens or the read fails.
    pub async fn schema(&self) -> Result<Schema, StoreError> {
        let applied: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations WHERE success")
                .fetch_all(&self.pool)
                .await
                .map_err(StoreError::Connect)?;
        Ok(Schema::judge(&applied))
    }

    /// Closes every session of the pool.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// How the store's schema stands against the migrations of this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schema {
    /// Every migration of this build is applied, as this build carries it,
    /// and no other.
    Current,
    /// Some migrations of this build are not applied yet; `ferrotask migrate`
    /// applies them under the owner's credential.
    Behind {
        /// How many are missing.
        missing: usize,
    },
    /// The store holds migrations this build does not carry: a later build
    /// migrated it.
    Ahead {
        /// How many this build does not know.
        unknown: usize,
    },
    /// An applied migration differs from the one this build carries.
    Changed {
        /// How many differ.
        changed: usize,
    },
}

impl Schema {
    /// Judges the `applied` versions and checksums against [`MIGRATOR`]: a
    /// changed migration first, then an unknown one, then a missing one.
    fn judge(applied: &[(i64, Vec<u8>)]) -> Self {
        let changed = applied
            .iter()
            .filter(|(version, checksum)| {
                MIGRATOR.iter().any(|migration| {
                    migration.version == *version
                        && migration.checksum.as_ref() != checksum.as_slice()
                })
            })
            .count();
        let unknown = applied
            .iter()
            .filter(|(version, _)| {
                !MIGRATOR
                    .iter()
                    .any(|migration| migration.version == *version)
            })
            .count();
        let missing = MIGRATOR
            .iter()
            .filter(|migration| {
                !applied
                    .iter()
                    .any(|(version, _)| *version == migration.version)
            })
            .count();
        if changed > 0 {
            Self::Changed { changed }
        } else if unknown > 0 {
            Self::Ahead { unknown }
        } else if missing > 0 {
            Self::Behind { missing }
        } else {
            Self::Current
        }
    }
}

/// Applies every pending migration over one owner session, under the
/// advisory lock, after refusing a server older than
/// [`MINIMUM_SERVER_VERSION`].
///
/// # Errors
///
/// [`StoreError::Connect`] and [`StoreError::UnsupportedServer`] as for
/// [`Store::connect`], and [`StoreError::Migrate`] when a migration fails, when an applied migration
/// differs from the one this build carries, or when the lock cannot be
/// taken.
pub async fn migrate(owner: &StoreOptions) -> Result<(), StoreError> {
    let mut connection = PgConnection::connect_with(owner.connect())
        .await
        .map_err(StoreError::Connect)?;
    verify_session(&mut connection)
        .await
        .map_err(StoreError::Connect)?;
    check_server(&mut connection).await?;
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

/// Asks the server for its release and refuses it when older than
/// [`MINIMUM_SERVER_VERSION`].
async fn check_server(connection: &mut PgConnection) -> Result<(), StoreError> {
    let found: i32 =
        sqlx::query_scalar("SELECT pg_catalog.current_setting('server_version_num')::int")
            .fetch_one(connection.as_mut())
            .await
            .map_err(StoreError::Connect)?;
    supported(found)
}

/// Refuses a `server_version_num` older than [`MINIMUM_SERVER_VERSION`].
fn supported(found: i32) -> Result<(), StoreError> {
    if found < MINIMUM_SERVER_VERSION {
        return Err(StoreError::UnsupportedServer {
            found,
            required: MINIMUM_SERVER_VERSION,
        });
    }
    Ok(())
}

/// Carries a refused session as the driver's TLS error.
fn refused(refusal: SessionRefusal) -> sqlx::Error {
    sqlx::Error::Tls(Box::new(refusal))
}

#[cfg(test)]
mod tests {
    use super::{MIGRATOR, Schema, StoreError, supported};

    #[test]
    fn a_server_older_than_postgresql_18_is_refused_with_both_versions() {
        let refused = supported(170_009).unwrap_err();
        assert!(matches!(
            refused,
            StoreError::UnsupportedServer {
                found: 170_009,
                required: 180_000
            }
        ));
        assert_eq!(
            "the store runs PostgreSQL server_version_num 170009, and FerroTASK needs PostgreSQL 18 or newer (180000)",
            refused.to_string()
        );
    }

    #[test]
    fn postgresql_18_19_and_newer_are_accepted() {
        for found in [180_000, 180_007, 190_000, 200_000] {
            assert!(supported(found).is_ok(), "{found}");
        }
    }

    fn applied() -> Vec<(i64, Vec<u8>)> {
        MIGRATOR
            .iter()
            .map(|migration| (migration.version, migration.checksum.to_vec()))
            .collect()
    }

    #[test]
    fn every_migration_as_carried_is_current() {
        assert_eq!(Schema::Current, Schema::judge(&applied()));
    }

    #[test]
    fn a_missing_migration_is_behind() {
        let mut applied = applied();
        applied.pop();
        assert_eq!(Schema::Behind { missing: 1 }, Schema::judge(&applied));
    }

    #[test]
    fn a_migration_this_build_does_not_carry_is_ahead() {
        let mut applied = applied();
        applied.push((99_999, vec![0; 48]));
        assert_eq!(Schema::Ahead { unknown: 1 }, Schema::judge(&applied));
    }

    #[test]
    fn a_changed_checksum_is_changed_even_when_behind() {
        let mut applied = applied();
        applied.pop();
        applied[0].1 = vec![0; 48];
        assert_eq!(Schema::Changed { changed: 1 }, Schema::judge(&applied));
    }
}
