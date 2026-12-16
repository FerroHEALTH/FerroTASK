// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The database clock, the one clock every recorded instant takes
//! (`docs/architecture.md` section 25.4). No specification governs this:
//! our own design.

use jiff::Timestamp;
use sqlx::PgExecutor;

/// The SQL expression of the database clock's instant in microseconds
/// since the epoch.
macro_rules! now_micros {
    () => {
        "(extract(epoch FROM clock_timestamp()) * 1000000)::bigint"
    };
}

/// The database clock's instant in microseconds since the epoch, as an SQL
/// expression, for a statement that reads it beside other values.
pub(crate) const NOW_MICROS: &str = now_micros!();

/// Returns the database clock's instant, read on `executor`.
///
/// # Errors
///
/// Returns the store's refusal of the read, or a [`sqlx::Error::Decode`]
/// carrying the range error when the clock reads an instant outside the
/// range a [`Timestamp`] holds.
pub async fn now<'e>(executor: impl PgExecutor<'e>) -> Result<Timestamp, sqlx::Error> {
    let micros: i64 = sqlx::query_scalar(concat!("SELECT ", now_micros!()))
        .fetch_one(executor)
        .await?;
    instant(micros)
}

/// Returns the instant `micros`, the [`NOW_MICROS`] a statement read.
///
/// # Errors
///
/// Returns a [`sqlx::Error::Decode`] carrying the range error when `micros`
/// lies outside the range a [`Timestamp`] holds.
pub(crate) fn instant(micros: i64) -> Result<Timestamp, sqlx::Error> {
    Timestamp::from_microsecond(micros).map_err(|range| sqlx::Error::Decode(Box::new(range)))
}
