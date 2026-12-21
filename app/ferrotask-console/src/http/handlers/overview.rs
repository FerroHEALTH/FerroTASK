// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `GET /`: the Overview. Its reads run at once and each stands alone.

use ferrotask_operator_api::sort::{Direction, ExecutionKey, RateKey, Sort};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::ferrotask::Ferrotask;
use crate::ferrotask::operations::ExecutionFilter;
use crate::views::operator::Signed;
use crate::views::overview::{self, Counts, Overview, Queues};
use crate::views::part::Part;

/// The executions needing attention the Overview lists, oldest first.
const OLDEST: u32 = 5;

/// The Overview page.
pub async fn show(ferrotask: Inject<Ferrotask>, Signed(token): Signed) -> Page {
    let oldest = Sort {
        key: ExecutionKey::Created,
        direction: Direction::Ascending,
    };
    let attention = ExecutionFilter {
        statuses: &[],
        attention: true,
    };
    let rates = Sort {
        key: RateKey::Cards,
        direction: Direction::Descending,
    };
    let (counts, executions, queues, cards) = tokio::join!(
        ferrotask.execution_counts(&token),
        ferrotask.executions(&token, attention, oldest, OLDEST),
        ferrotask.queues(&token),
        ferrotask.rates(&token, rates),
    );
    let overview = Overview {
        counts: Part::of("execution counts", counts, Counts::from),
        attention: Part::of("executions", executions, overview::executions),
        queues: Part::of("queues", queues, Queues::from),
        cards: Part::of("acceptance rates", cards, overview::cards),
    };
    inertia::render("Overview", props! { overview => overview })
}
