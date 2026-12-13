// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `query_worklist` on the ITS-REST binding.
//!
//! `GET /worklist` takes the filter's simple members as query parameters
//! and `POST /worklist` a whole `WORKLIST_FILTER`, each answering a
//! `WORKLIST_RESULT` page (PROC 2.0.0 draft, "REST binding (ITS)",
//! "Worklist operations"; rule W1; `docs/architecture.md` sections 7.7 and
//! 11.3).
//!
//! The query runs under the caller's own access: a token confined to one
//! EHR's compartment sees only that EHR's tasks, and a task of an EHR the
//! caller's token does not read in the CDR is never shown
//! ([`crate::worklist::query`]). `fetch` sizes the page; `offset` is a
//! position among the tasks the caller may be offered before the CDR is
//! asked, and the [`NEXT_OFFSET`] header names the one the next page starts
//! at, since a page skips the tasks the caller does not read. The page
//! carries no total; `count=true` asks for one in the [`TOTAL`] header, an
//! upper bound that no CDR restriction lowers.

use axum::body::Bytes;
use axum::extract::RawQuery;
use axum::http::HeaderValue;
use axum::response::Response;
use ferrotask_engine::worklist::Viewer;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::binding::worklist_result::WorklistResult;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;

use crate::api::binding;
use crate::api::error::{ApiError, proc};
use crate::api::grant::Reach;
use crate::api::{Api, DATA_CATEGORY, Principal, Shared};
use crate::worklist::reads::CdrReadable;
use crate::worklist::{self, CdrRecheck, Compartment, Query};

/// The header that names the total of a `count=true` query: the tasks the
/// caller may be offered by role, ownership and compartment, an upper bound
/// that no CDR restriction lowers.
pub const TOTAL: &str = "openehr-total-count";

/// The header that names the `offset` the next page starts at, absent once
/// no task follows.
pub const NEXT_OFFSET: &str = "openehr-next-offset";

/// What a worklist query string asks beside the filter: the page and
/// whether to count.
#[derive(Debug, Clone, Copy)]
struct Asked {
    offset: usize,
    fetch: usize,
    count: bool,
}

/// Reads `value` of the parameter `name` as a flag.
fn flag(name: &str, value: &str) -> Result<bool, ApiError> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ApiError::new(
            proc::REQUEST,
            format!("{name} does not read"),
        )),
    }
}

/// Reads a query string into the worklist filter's simple members, the
/// page and the count: `state` (comma-separated `TASK_STATE` names),
/// `unowned`, `coordination_only`, `definition`, `due_before`, `offset`,
/// `fetch` and `count`.
fn query_filter(query: Option<&str>) -> Result<(WorklistFilter, Asked), ApiError> {
    let mut filter = WorklistFilter {
        states: None,
        roles: None,
        location: None,
        owner: None,
        unowned: None,
        subjects: None,
        definitions: None,
        priorities: None,
        due_before: None,
        coordination_only: None,
    };
    let (mut offset, mut fetch, mut count) = (0, binding::DEFAULT_FETCH, false);
    let refused = |what: &str| ApiError::new(proc::REQUEST, format!("{what} does not read"));
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        let name = name.as_ref();
        let flag = || flag(name, value.as_ref());
        match name {
            "state" => {
                let states = value
                    .split(',')
                    .map(|state| {
                        serde_json::from_str::<TaskState>(&format!("\"{state}\""))
                            .map_err(|_unread| refused(name))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                filter.states = Some(states);
            }
            "unowned" => filter.unowned = Some(flag()?),
            "coordination_only" => filter.coordination_only = Some(flag()?),
            "definition" => {
                filter
                    .definitions
                    .get_or_insert_with(Vec::new)
                    .push(DefinitionId {
                        value: value.into_owned(),
                    });
            }
            "due_before" => {
                filter.due_before = Some(Box::new(Iso8601DateTime {
                    value: value.into_owned(),
                }));
            }
            "offset" => offset = value.parse().map_err(|_not_a_count| refused(name))?,
            "fetch" => fetch = value.parse().map_err(|_not_a_count| refused(name))?,
            "count" => count = flag()?,
            _ => {
                return Err(ApiError::new(
                    proc::REQUEST,
                    format!("the worklist takes no parameter {name}"),
                ));
            }
        }
    }
    Ok((
        filter,
        Asked {
            offset,
            fetch,
            count,
        },
    ))
}

/// Whether a `POST` query string asks for the count.
fn counted(query: Option<&str>) -> Result<bool, ApiError> {
    let mut count = false;
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        if name == "count" {
            count = flag(&name, &value)?;
        }
    }
    Ok(count)
}

/// The page `filter` selects for the caller.
async fn page(
    api: &Api,
    principal: &Principal,
    filter: &WorklistFilter,
    Asked {
        offset,
        fetch,
        count,
    }: Asked,
) -> Result<Response, ApiError> {
    let now = api
        .now()
        .await?
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|error| ApiError::store(&error))?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC);
    let recheck = CdrRecheck {
        pool: api.store.pool(),
        cdr: &principal.cdr,
        now: &now,
        data_category: DATA_CATEGORY,
    };
    let indexes = match principal.grant.reach() {
        Reach::Every => None,
        Reach::Ehr(ehr) => Some(ehr.map(|ehr| api.lookup.indexes(ehr))),
    };
    let compartment = indexes.as_ref().map_or(Compartment::Every, |indexes| {
        Compartment::Ehr(indexes.as_deref())
    });
    let readable = CdrReadable {
        cdr: &principal.cdr,
        answers: &api.reads,
        subject: principal.person.subject(),
    };
    let found = worklist::query(
        api.store.pool(),
        &readable,
        &recheck,
        Query {
            filter,
            viewer: Viewer {
                party: &principal.actor,
                roles: &principal.roles,
            },
            offset,
            limit: fetch,
            subject: principal.person.subject(),
            kek: &api.kek,
            compartment,
            count,
        },
    )
    .await
    .map_err(|error| ApiError::store(&error))?;
    let number = |value: usize| {
        i32::try_from(value)
            .map_err(|_too_large| ApiError::new(proc::REQUEST, "offset and fetch are too large"))
    };
    let mut response = binding::read(
        &WorklistResult {
            offset: number(offset)?,
            fetch: number(fetch)?,
            entries: Some(found.entries),
        },
        None,
    );
    if let Some(total) = found.total {
        response
            .headers_mut()
            .insert(TOTAL, HeaderValue::from(total));
    }
    if let Some(next) = found.next_offset {
        response
            .headers_mut()
            .insert(NEXT_OFFSET, HeaderValue::from(next));
    }
    Ok(response)
}

/// `GET /worklist`: `query_worklist` with the filter's simple members as
/// query parameters.
///
/// # Errors
///
/// [`proc::REQUEST`] for a parameter the worklist does not take or a value
/// that does not read, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let (filter, asked) = query_filter(query.as_deref())?;
    page(&api, &principal, &filter, asked).await
}

/// `POST /worklist`: `query_worklist` with the body's `WORKLIST_FILTER`,
/// paged by `offset` and `fetch`.
///
/// # Errors
///
/// [`proc::REQUEST`] for a filter or a page that does not read,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn post(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Result<Response, ApiError> {
    let filter: WorklistFilter = binding::json(&body)?;
    let paged = binding::Page::of(query.as_deref())?;
    let asked = Asked {
        offset: paged.offset,
        fetch: paged.fetch,
        count: counted(query.as_deref())?,
    };
    page(&api, &principal, &filter, asked).await
}
