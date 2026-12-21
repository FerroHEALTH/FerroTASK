// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definitions lists: All definitions, Work plans, Decision modules
//! and Task definitions (`docs/architecture.md` section 12,
//! "Definitions").
//!
//! Each list reads `GET /definition` with its kind and the lifecycle state
//! asked for, and shows no execution and no patient data.

use axum::extract::RawQuery;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::sort::{DefinitionKey, Direction, Key as _, Sort};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::ferrotask::Ferrotask;
use crate::views::definitions::{Listed, Listing, Tab};
use crate::views::executions::Order;
use crate::views::operator::Signed;
use crate::views::page_size::PageSize;
use crate::views::part::Part;

/// The last zero-based page a list's address may name, so its offset stays
/// bounded.
const MAX_PAGE: u32 = 1000;

/// What a list's address asks for.
#[derive(Debug, Default)]
struct Asked {
    lifecycle: Option<LifecycleState>,
    key: Option<String>,
    order: Option<String>,
    page: Option<u32>,
    size: Option<PageSize>,
}

/// Reads a list's query string; `None` for a name or value it does not
/// admit, or a name given twice.
fn asked(query: Option<&str>) -> Option<Asked> {
    let mut asked = Asked::default();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "lifecycle" if asked.lifecycle.is_none() => {
                asked.lifecycle = Some(LifecycleState::named(&value)?);
            }
            "sort" if asked.key.is_none() => asked.key = Some(value.into_owned()),
            "order" if asked.order.is_none() => asked.order = Some(value.into_owned()),
            "page" if asked.page.is_none() => {
                asked.page = Some(value.parse().ok().filter(|page| *page <= MAX_PAGE)?);
            }
            "size" if asked.size.is_none() => asked.size = Some(PageSize::named(&value)?),
            _ => return None,
        }
    }
    Some(asked)
}

/// `GET /definitions/{tab?}`: one page of the artefacts of a tab, every
/// artefact on `/definitions`.
///
/// # Errors
/// Answers `404` for a tab the lists do not have, and `400` for a query
/// they do not admit: an unknown name, a name given twice, a lifecycle
/// state outside the five, an unknown sort or order, a page past `MAX_PAGE`
/// or a size the table does not offer.
pub async fn index(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Params(segment): Params<Option<String>>,
    RawQuery(query): RawQuery,
) -> laravel::Result<Page> {
    let tab = match segment.as_deref() {
        None => Tab::All,
        Some(segment) => Tab::named(segment).or_abort(404)?,
    };
    let asked = asked(query.as_deref()).or_abort(400)?;
    let sort = Sort::<DefinitionKey>::read(asked.key.as_deref(), asked.order.as_deref())
        .ok()
        .or_abort(400)?;
    let page = asked.page.unwrap_or_default();
    let size = asked.size.unwrap_or_default();
    let rows = u32::from(size.rows());
    let offset = page * rows;
    let read = ferrotask
        .definitions(
            &token,
            tab.filter(asked.lifecycle),
            sort,
            (offset, rows + 1),
        )
        .await;
    let listing = Listing {
        tab,
        lifecycle: asked.lifecycle,
        order: Order {
            key: sort.key.as_str(),
            descending: sort.direction == Direction::Descending,
        },
        page,
        size,
        listed: Part::of("definitions", read, |read| {
            Listed::of(read, usize::from(size.rows()))
        }),
    };
    Ok(inertia::render(
        "Definitions/Index",
        props! { listing => listing },
    ))
}
