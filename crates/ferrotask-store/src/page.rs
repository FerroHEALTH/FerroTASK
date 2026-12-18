// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The rows of a listing a read returns, applied in SQL as `OFFSET` and
//! `LIMIT`, so a listing reads no row past its page, and the SQL of a
//! sort's direction. No specification governs the read: our own design.

use ferrotask_operator_api::sort::Direction;
use sqlx::postgres::{PgArguments, Postgres};
use sqlx::query::QueryAs;

/// The rows of a listing a read returns: `offset` rows skipped, then at
/// most `limit`, or every remaining row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    offset: i64,
    limit: Option<i64>,
}

impl Window {
    /// Every row.
    pub const ALL: Self = Self {
        offset: 0,
        limit: None,
    };

    /// Skips `offset` rows and returns at most `limit`.
    #[must_use]
    pub fn new(offset: usize, limit: usize) -> Self {
        Self {
            offset: saturated(offset),
            limit: Some(saturated(limit)),
        }
    }

    /// The rows skipped, the statement's `OFFSET`.
    #[must_use]
    pub fn offset(self) -> i64 {
        self.offset
    }

    /// The most rows returned, the statement's `LIMIT`; `None` binds
    /// `LIMIT NULL`, every remaining row.
    #[must_use]
    pub fn limit(self) -> Option<i64> {
        self.limit
    }
}

impl Window {
    /// Binds the window as the next two parameters of `query`, its
    /// `OFFSET` and its `LIMIT`.
    pub fn bind<O>(
        self,
        query: QueryAs<'_, Postgres, O, PgArguments>,
    ) -> QueryAs<'_, Postgres, O, PgArguments> {
        query.bind(self.offset).bind(self.limit)
    }

    /// Returns the rows of `rows` the window selects, for a listing whose
    /// rows are decided on after the statement reads them.
    pub fn over<T>(self, rows: Vec<T>) -> impl Iterator<Item = T> {
        // NOTE: no specification governs this: our own design; both counts come from `usize` through `saturated`, so each converts back whole.
        let offset = usize::try_from(self.offset).unwrap_or(usize::MAX);
        let limit = self
            .limit
            .map_or(usize::MAX, |limit| usize::try_from(limit).unwrap_or(0));
        rows.into_iter().skip(offset).take(limit)
    }
}

/// The `ORDER BY` keyword of `direction`.
#[must_use]
pub const fn keyword(direction: Direction) -> &'static str {
    match direction {
        Direction::Ascending => "ASC",
        Direction::Descending => "DESC",
    }
}

/// The row comparison that holds of a row a listing in `direction` reaches
/// after a place, for a keyset continuation.
#[must_use]
pub const fn beyond(direction: Direction) -> &'static str {
    match direction {
        Direction::Ascending => ">",
        Direction::Descending => "<",
    }
}

/// `count` as a row count; a count past `i64::MAX` reads as `i64::MAX`.
fn saturated(count: usize) -> i64 {
    // NOTE: a page that starts or ends past i64::MAX rows reads as one past the last row.
    i64::try_from(count).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::Window;

    #[test]
    fn a_window_past_the_largest_row_count_saturates() {
        let window = Window::new(usize::MAX, 20);
        assert_eq!((i64::MAX, Some(20)), (window.offset(), window.limit()));
        assert_eq!((0, None), (Window::ALL.offset(), Window::ALL.limit()));
    }

    #[test]
    fn a_window_over_rows_skips_its_offset_and_takes_its_limit() {
        let rows = || vec![1, 2, 3, 4, 5];
        assert_eq!(
            vec![3, 4],
            Window::new(2, 2).over(rows()).collect::<Vec<_>>()
        );
        assert_eq!(vec![5], Window::new(4, 2).over(rows()).collect::<Vec<_>>());
        assert!(Window::new(5, 2).over(rows()).next().is_none());
        assert!(Window::new(usize::MAX, 2).over(rows()).next().is_none());
        assert_eq!(rows(), Window::ALL.over(rows()).collect::<Vec<_>>());
    }
}
