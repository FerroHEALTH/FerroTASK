// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `GET /`: the Overview. Its reads run at once and each stands alone.

use axum::extract::RawQuery;
use ferrotask_operator_api::sort::{Direction, ExecutionKey, Sort};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::ferrotask::Ferrotask;
use crate::ferrotask::operations::ExecutionFilter;
use crate::views::executions;
use crate::views::operator::Signed;
use crate::views::overview::{self, Counts, Overview, Queues};
use crate::views::part::Part;

/// The executions needing attention the Overview lists, oldest first.
const OLDEST: u32 = 5;

/// The periods the chart offers, in days; the first without `days`.
const PERIODS: [u16; 3] = [30, 7, 90];

/// The Overview page, its chart over the period `days` names.
///
/// # Errors
/// Answers `400` for a `days` that is no period the chart offers (7, 30 or
/// 90).
pub async fn show(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    RawQuery(query): RawQuery,
) -> laravel::Result<Page> {
    let period = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "days")
        .map_or(Some(PERIODS[0]), |(_, value)| {
            value
                .parse::<u16>()
                .ok()
                .filter(|days| PERIODS.contains(days))
        })
        .or_abort(400)?;
    let oldest = Sort {
        key: ExecutionKey::Created,
        direction: Direction::Ascending,
    };
    let attention = ExecutionFilter {
        statuses: &[],
        attention: true,
    };
    let (counts, executions, queues, days) = tokio::join!(
        ferrotask.execution_counts(&token),
        ferrotask.executions(&token, attention, oldest, (OLDEST, None)),
        ferrotask.queues(&token),
        ferrotask.daily_counts(&token, period),
    );
    let overview = Overview {
        counts: Part::of("execution counts", counts, Counts::from),
        attention: Part::of("executions", executions, executions::executions),
        queues: Part::of("queues", queues, Queues::from),
        days: Part::of("daily counts", days, overview::days),
        period,
    };
    Ok(inertia::render("Overview", props! { overview => overview }))
}
