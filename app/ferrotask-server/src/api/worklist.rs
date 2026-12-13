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
//! The query runs under the caller's own token: an EHR it does not read
//! changes no entry, page or order ([`crate::worklist::query`]). The result
//! carries no total, so a count never reveals an entry the caller may not
//! see. `offset` and `fetch` page it, after the Query API.

use axum::body::Bytes;
use axum::extract::RawQuery;
use axum::response::Response;
use ferrotask_engine::worklist::Viewer;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::worklist_entry::WorklistEntry;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;
use serde::Serialize;

use crate::api::binding;
use crate::api::error::{ApiError, proc};
use crate::api::{Api, DATA_CATEGORY, Principal, Shared};
use crate::worklist::{self, CdrReadable, CdrRecheck, Query, WorklistError};

/// The page a worklist answers when `fetch` is absent.
const PAGE: usize = 50;

/// One page of a worklist, the binding's `WORKLIST_RESULT`.
#[derive(Debug, Serialize)]
struct WorklistResult {
    offset: usize,
    fetch: usize,
    entries: Vec<WorklistEntry>,
}

/// Reads a query string into the worklist filter's simple members and the
/// page: `state` (comma-separated `TASK_STATE` names), `unowned`,
/// `coordination_only`, `definition`, `due_before`, `offset` and `fetch`.
fn query_filter(query: Option<&str>) -> Result<(WorklistFilter, usize, usize), ApiError> {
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
    let (mut offset, mut fetch) = (0, PAGE);
    let refused = |what: &str| ApiError::new(proc::REQUEST, format!("{what} does not read"));
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        let name = name.as_ref();
        let flag = || match value.as_ref() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(refused(name)),
        };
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
            _ => {
                return Err(ApiError::new(
                    proc::REQUEST,
                    format!("the worklist takes no parameter {name}"),
                ));
            }
        }
    }
    Ok((filter, offset, fetch))
}

/// The page `filter` selects for the caller.
async fn page(
    api: &Api,
    principal: &Principal,
    filter: &WorklistFilter,
    offset: usize,
    fetch: usize,
) -> Result<Response, ApiError> {
    let now = api
        .now()
        .await?
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|error| ApiError::store(&error))?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC);
    let readable = CdrReadable {
        pool: api.store.pool(),
        kek: &api.kek,
        cdr: &principal.cdr,
    };
    let recheck = CdrRecheck {
        pool: api.store.pool(),
        cdr: &principal.cdr,
        now: &now,
        data_category: DATA_CATEGORY,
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
        },
    )
    .await
    .map_err(|error| match error {
        WorklistError::Probe(error) => ApiError::store(&error),
        error => ApiError::store(&error),
    })?;
    Ok(binding::read(
        &WorklistResult {
            offset,
            fetch,
            entries: found.entries,
        },
        None,
    ))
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
    let (filter, offset, fetch) = query_filter(query.as_deref())?;
    page(&api, &principal, &filter, offset, fetch).await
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
    page(
        &api,
        &principal,
        &filter,
        paged.offset,
        paged.fetch.unwrap_or(PAGE),
    )
    .await
}
