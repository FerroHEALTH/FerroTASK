// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `jti` of each admitted CDS client JWT, held for its window.
//!
//! A replay on any replica is refused (CDS Hooks 2.0.1, Trusting CDS
//! Clients; `docs/architecture.md` section 11.2).
//! A record is keyed by the hash `ferrohealth-smart` gives it, never the
//! `jti` itself. Recording one and learning whether it was unseen is one
//! statement, so two replicas racing with one JWT are not both admitted. No
//! specification governs the storage: our own design.

use sqlx::PgPool;

/// Records `proof` and returns whether it was unseen.
///
/// The record lasts until `until_micros`, microseconds since the Unix
/// epoch; `false` is a replay. A record whose window ended is dropped
/// first, so a key may be used again after it.
///
/// # Errors
///
/// Returns the database error when the store cannot answer.
pub async fn first_use(pool: &PgPool, proof: &str, until_micros: i64) -> Result<bool, sqlx::Error> {
    sqlx::query("DELETE FROM cds_jti WHERE until < clock_timestamp() AND proof <> $1")
        .bind(proof)
        .execute(pool)
        .await?;
    let recorded: Option<bool> = sqlx::query_scalar(
        "INSERT INTO cds_jti (proof, until) \
         VALUES ($1, timestamptz 'epoch' + $2 * interval '1 microsecond') \
         ON CONFLICT (proof) DO UPDATE SET until = EXCLUDED.until \
         WHERE cds_jti.until < clock_timestamp() \
         RETURNING true",
    )
    .bind(proof)
    .bind(until_micros)
    .fetch_optional(pool)
    .await?;
    // NOTE: no specification governs this: our own design; no row back is a conflict with a record still in its window.
    Ok(recorded.is_some())
}
