// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executions list, an execution's page, its history and its records
//! (`docs/architecture.md` section 12, "Executions").
//!
//! An execution is named by its own uid, never by a patient identifier.
//! The list carries its place as the continuations the operator API gave
//! for the pages before, so no listing position needs a store of its own.
//! Every read of an instance writes the server's access record.

use axum::extract::RawQuery;
use ferrotask_operator_api::execution::{STATUSES, TERMINAL};
use ferrotask_operator_api::sort::{Direction, ExecutionKey, Key as _, Sort};
use http::StatusCode;
use jiff::Timestamp;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use uuid::Uuid;

use crate::ferrotask::operations::ExecutionFilter;
use crate::ferrotask::{CallError, Ferrotask};
use crate::views::execution::{self, Events, Execution, RecordsTab};
use crate::views::executions::{Listed, Listing, Order, Tab};
use crate::views::operator::Signed;
use crate::views::overview::Counts;
use crate::views::page_size::PageSize;
use crate::views::part::Part;

/// The pages the list follows at most, so its address stays short.
const MAX_TRAIL: usize = 100;

/// The events an execution's page shows.
const FIRST_EVENTS: u32 = 10;

/// What the list's address asks for.
#[derive(Debug, Default)]
struct Asked {
    tab: Option<Tab>,
    statuses: Vec<String>,
    key: Option<String>,
    order: Option<String>,
    trail: Vec<String>,
    size: Option<PageSize>,
}

/// Reads the list's query string; `None` for a name or value it does not
/// admit.
fn asked(query: Option<&str>) -> Option<Asked> {
    let mut asked = Asked::default();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "tab" if asked.tab.is_none() => asked.tab = Some(Tab::named(&value)?),
            "status" if STATUSES.contains(&value.as_ref()) => {
                asked.statuses.push(value.into_owned());
            }
            "sort" if asked.key.is_none() => asked.key = Some(value.into_owned()),
            "order" if asked.order.is_none() => asked.order = Some(value.into_owned()),
            "trail" if !value.is_empty() => asked.trail.push(value.into_owned()),
            "size" if asked.size.is_none() => asked.size = Some(PageSize::named(&value)?),
            _ => return None,
        }
    }
    let tab = asked.tab.unwrap_or_default();
    (asked.trail.len() <= MAX_TRAIL && (asked.statuses.is_empty() || tab == Tab::All))
        .then_some(asked)
}

/// `GET /executions`: one page of a tab of the executions, with the counts
/// of the tabs.
///
/// # Errors
/// Answers `400` for a query the list does not admit: an unknown name or
/// tab, a status filter outside the All tab, an unknown status, sort or
/// order, a size the table does not offer, or more than `MAX_TRAIL` pages.
pub async fn index(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    RawQuery(query): RawQuery,
) -> laravel::Result<Page> {
    let asked = asked(query.as_deref()).or_abort(400)?;
    let sort = Sort::<ExecutionKey>::read(asked.key.as_deref(), asked.order.as_deref())
        .ok()
        .or_abort(400)?;
    let tab = asked.tab.unwrap_or_default();
    let chosen: Vec<&str> = asked.statuses.iter().map(String::as_str).collect();
    let filter = match tab {
        Tab::Attention => ExecutionFilter {
            statuses: &[],
            attention: true,
        },
        Tab::Active => ExecutionFilter {
            statuses: &["active"],
            attention: false,
        },
        Tab::Ended => ExecutionFilter {
            statuses: &TERMINAL,
            attention: false,
        },
        Tab::All => ExecutionFilter {
            statuses: &chosen,
            attention: false,
        },
    };
    let after = asked.trail.last().map(String::as_str);
    let size = asked.size.unwrap_or_default();
    let (counts, page) = tokio::join!(
        ferrotask.execution_counts(&token),
        ferrotask.executions(&token, filter, sort, (u32::from(size.rows()), after)),
    );
    let listing = Listing {
        tab,
        counts: Part::of("execution counts", counts, Counts::from),
        page: Part::of("executions", page, Listed::from),
        trail: asked.trail,
        order: Order {
            key: sort.key.as_str(),
            descending: sort.direction == Direction::Descending,
        },
        statuses: asked.statuses,
        size,
    };
    Ok(inertia::render(
        "Executions/Index",
        props! { listing => listing },
    ))
}

/// The execution a read brought back, or the `404` of one the server does
/// not know.
fn found(result: Result<Execution, CallError>) -> laravel::Result<Part<Execution>> {
    if let Err(error) = &result
        && error.status() == Some(StatusCode::NOT_FOUND)
    {
        laravel::abort!(404);
    }
    Ok(Part::of("execution", result, |execution| execution))
}

/// `GET /executions/{uid}`: the execution with its banner and its first
/// events.
///
/// # Errors
/// Answers `404` for a uid the server does not know.
pub async fn show(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Params(uid): Params<Uuid>,
) -> laravel::Result<Page> {
    let (read, history) = tokio::join!(
        ferrotask.execution(&token, uid),
        ferrotask.history(&token, uid, (0, FIRST_EVENTS + 1)),
    );
    let names = read.as_ref().map_or_default(execution::names);
    let execution = found(read.map(|read| Execution::at(read, Timestamp::now())))?;
    let history = Part::of("history", history, |read| {
        Events::of(read.events, &names, (0, FIRST_EVENTS))
    });
    let page = execution::Page { execution, history };
    Ok(inertia::render("Executions/Show", props! { page => page }))
}

/// The page of the history an address asks for.
#[laravel::query]
#[derive(Debug)]
pub struct HistoryQuery {
    /// The zero-based page.
    page: Option<u32>,
    /// The rows of a page.
    size: Option<u16>,
}

/// `GET /executions/{uid}/history`: one page of the execution's events in
/// sequence order.
///
/// # Errors
/// Answers `404` for a uid the server does not know and `400` for a page
/// that is no number or lies past the history's reach, and for a size the
/// table does not offer.
pub async fn history(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Params(uid): Params<Uuid>,
    Query(query): Query<HistoryQuery>,
) -> laravel::Result<Page> {
    let page = query.page.unwrap_or_default();
    let size = match query.size {
        Some(size) => PageSize::named(&size.to_string()).or_abort(400)?,
        None => PageSize::default(),
    };
    let rows = u32::from(size.rows());
    let offset = page.checked_mul(rows).or_abort(400)?;
    let (read, history) = tokio::join!(
        ferrotask.execution(&token, uid),
        ferrotask.history(&token, uid, (offset, rows + 1)),
    );
    let names = read.as_ref().map_or_default(execution::names);
    let execution = found(read.map(|read| Execution::at(read, Timestamp::now())))?;
    let history = Part::of("history", history, |read| {
        Events::of(read.events, &names, (page, rows))
    });
    let page = execution::Page { execution, history };
    Ok(inertia::render(
        "Executions/History",
        props! { page => page },
    ))
}

/// `GET /executions/{uid}/records/{tab?}`: the execution's records on one
/// tab, the item executions when it names none.
///
/// # Errors
/// Answers `404` for a uid the server does not know or a tab that is none
/// of `items`, `plans`, `proposals` and `holds`.
pub async fn records(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Params((uid, tab)): Params<(Uuid, Option<RecordsTab>)>,
) -> laravel::Result<Page> {
    let read = ferrotask.execution(&token, uid).await;
    let execution = found(read.map(|read| Execution::at(read, Timestamp::now())))?;
    let tab = tab.unwrap_or(RecordsTab::Items);
    Ok(inertia::render(
        "Executions/Records",
        props! { execution => execution, tab => tab },
    ))
}

#[cfg(test)]
mod tests {
    use super::{MAX_TRAIL, asked};
    use crate::views::executions::Tab;

    #[test]
    fn the_list_reads_its_tab_statuses_and_trail() {
        let read = asked(Some("tab=all&status=failed&status=active&trail=a&trail=b"))
            .expect("the query reads");
        assert_eq!(Some(Tab::All), read.tab);
        assert_eq!(vec!["failed", "active"], read.statuses);
        assert_eq!(vec!["a", "b"], read.trail);
    }

    #[test]
    fn the_list_refuses_what_it_does_not_admit() {
        for query in [
            "tab=later",
            "tab=active&tab=ended",
            "status=active",
            "tab=all&status=resting",
            "fetch=5",
        ] {
            assert!(asked(Some(query)).is_none(), "{query}");
        }
        let long = vec!["trail=x"; MAX_TRAIL + 1].join("&");
        assert!(asked(Some(&long)).is_none());
    }
}
