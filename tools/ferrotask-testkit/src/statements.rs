// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The count gates of the perf gate (`docs/architecture.md` section 16).
//!
//! A gate counts the SQL statements one operation runs, read from
//! `pg_stat_statements` in the testkit's PostgreSQL, which loads it, or the
//! calls it makes to another server.
//!
//! A count does not depend on the runner's load, so it is judged on every
//! pull request. Each gate's ceiling is committed in
//! `conformance/bench/statements.json`; a count above it fails, one below
//! it passes and says the ceiling can come down. A ceiling only falls. No
//! specification governs the gate: our own design.

use std::collections::BTreeMap;

use sqlx::PgPool;

/// The committed ceilings, by gate.
const CEILINGS: &str = include_str!("../../../conformance/bench/statements.json");

/// A count gate that did not hold.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GateError {
    /// The committed ceilings do not read.
    #[error("conformance/bench/statements.json does not read")]
    Ceilings(#[source] serde_json::Error),
    /// The gate has no committed ceiling.
    #[error("conformance/bench/statements.json has no ceiling for {gate}")]
    Unknown {
        /// The gate.
        gate: String,
    },
    /// The operation counted more than its ceiling.
    #[error("{gate} counted {counted}, over its ceiling of {ceiling}")]
    Over {
        /// The gate.
        gate: String,
        /// The statements counted.
        counted: i64,
        /// The committed ceiling.
        ceiling: i64,
    },
    /// A statement failed.
    #[error("the statement count could not be read")]
    Store(#[source] sqlx::Error),
}

/// The ceiling file: one count per gate, beside a note of what it counts.
#[derive(Debug, serde::Deserialize)]
struct Ceilings {
    ceilings: BTreeMap<String, i64>,
}

/// Returns the committed ceiling of `gate`.
///
/// # Errors
///
/// Returns [`GateError::Ceilings`] when the file does not read and
/// [`GateError::Unknown`] when it names no such gate.
pub fn ceiling(gate: &str) -> Result<i64, GateError> {
    let read: Ceilings = serde_json::from_str(CEILINGS).map_err(GateError::Ceilings)?;
    read.ceilings
        .get(gate)
        .copied()
        .ok_or_else(|| GateError::Unknown {
            gate: gate.to_owned(),
        })
}

/// Holds `counted` to the ceiling of `gate`, saying on standard error when
/// the ceiling can come down.
///
/// # Errors
///
/// Returns [`GateError::Over`] for a count above the ceiling, and the
/// errors of [`ceiling`].
pub fn within(gate: &str, counted: i64) -> Result<(), GateError> {
    let ceiling = ceiling(gate)?;
    if counted > ceiling {
        return Err(GateError::Over {
            gate: gate.to_owned(),
            counted,
            ceiling,
        });
    }
    if counted < ceiling {
        #[expect(
            clippy::print_stderr,
            reason = "the gate tells the person running it that a ceiling can come down"
        )]
        {
            eprintln!("{gate}: counted {counted}, under its ceiling of {ceiling}; lower it");
        }
    }
    Ok(())
}

/// Forgets every count so far, loading the counter into the database of
/// `owner` first.
///
/// # Errors
///
/// Returns [`GateError::Store`] when a statement fails.
pub async fn reset(owner: &PgPool) -> Result<(), GateError> {
    sqlx::query("CREATE EXTENSION IF NOT EXISTS pg_stat_statements")
        .execute(owner)
        .await
        .map_err(GateError::Store)?;
    sqlx::query("SELECT pg_stat_statements_reset()")
        .execute(owner)
        .await
        .map_err(GateError::Store)?;
    Ok(())
}

/// Returns the statements `role` ran in the database of `owner` since the
/// last [`reset`], but for the TLS check each new pooled connection runs at
/// its start, which belongs to no operation.
///
/// # Errors
///
/// Returns [`GateError::Store`] when the read fails.
pub async fn count(owner: &PgPool, role: &str) -> Result<i64, GateError> {
    sqlx::query_scalar(
        "SELECT coalesce(sum(s.calls), 0)::bigint FROM pg_stat_statements s \
         JOIN pg_roles r ON r.oid = s.userid \
         WHERE r.rolname = $1 AND s.query NOT LIKE '%pg_stat_ssl%' \
           AND s.dbid = (SELECT oid FROM pg_database WHERE datname = current_database())",
    )
    .bind(role)
    .fetch_one(owner)
    .await
    .map_err(GateError::Store)
}
