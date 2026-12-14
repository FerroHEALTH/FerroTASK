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
//! ([`crate::worklist::query`]). `fetch` sizes the page, and the
//! [`CONTINUATION`] header names an opaque token for the place after the
//! last task the page considered, which the next request passes as
//! `continuation`; the worklist takes no `offset`, since a page skips the
//! tasks the caller does not read. The page carries no total; `count=true` asks for one in the [`TOTAL`] header, an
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
use crate::worklist::{self, CdrRecheck, Compartment, Continuation, Query};

/// The header that names the total of a `count=true` query: the tasks the
/// caller may be offered by role, ownership and compartment, an upper bound
/// that no CDR restriction lowers.
pub const TOTAL: &str = "openehr-total-count";

/// The header that names the continuation of the next page, absent once
/// no task follows.
pub const CONTINUATION: &str = "openehr-continuation";

/// What a worklist query string asks beside the filter: the page and
/// whether to count.
#[derive(Debug, Clone, Copy)]
struct Asked {
    from: Option<Continuation>,
    fetch: usize,
    count: bool,
}

impl Default for Asked {
    fn default() -> Self {
        Self {
            from: None,
            fetch: binding::DEFAULT_FETCH,
            count: false,
        }
    }
}

impl Asked {
    /// Reads the paging parameter `name` with `value`; `false` for a
    /// parameter that is none of `fetch`, `count` and `continuation`.
    fn read(&mut self, name: &str, value: &str) -> Result<bool, ApiError> {
        match name {
            "fetch" => {
                self.fetch = value
                    .parse()
                    .map_err(|_not_a_count| ApiError::new(proc::REQUEST, "fetch does not read"))?;
            }
            "count" => self.count = flag(name, value)?,
            "continuation" => self.from = Some(continuation(value)?),
            "offset" => {
                return Err(ApiError::new(
                    proc::REQUEST,
                    "the worklist pages by continuation and takes no offset",
                ));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// The opaque token of `next` (FerroTASK's own design): its JSON form in
/// hexadecimal, which no client is meant to read.
///
/// # Errors
///
/// [`proc::UNAVAILABLE`] when the continuation does not serialise.
fn token(next: &Continuation) -> Result<String, ApiError> {
    serde_json::to_vec(next)
        .map(hex::encode)
        .map_err(|error| ApiError::store(&error))
}

/// Reads the token `text` back into its continuation.
///
/// # Errors
///
/// [`proc::REQUEST`] for a token this server did not make.
fn continuation(text: &str) -> Result<Continuation, ApiError> {
    hex::decode(text)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| ApiError::new(proc::REQUEST, "continuation does not read"))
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
/// `unowned`, `coordination_only`, `definition`, `due_before`, `fetch`,
/// `count` and `continuation`.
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
    let mut asked = Asked::default();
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
            _ if asked.read(name, &value)? => {}
            _ => {
                return Err(ApiError::new(
                    proc::REQUEST,
                    format!("the worklist takes no parameter {name}"),
                ));
            }
        }
    }
    Ok((filter, asked))
}

/// The page a `POST` query string asks for.
///
/// # Errors
///
/// [`proc::REQUEST`] for a parameter that is no paging parameter or a
/// value that does not read.
fn posted(query: Option<&str>) -> Result<Asked, ApiError> {
    let mut asked = Asked::default();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        if !asked.read(&name, &value)? {
            return Err(ApiError::new(
                proc::REQUEST,
                format!("the worklist takes no parameter {name}"),
            ));
        }
    }
    Ok(asked)
}

/// The page `filter` selects for the caller.
async fn page(
    api: &Api,
    principal: &Principal,
    filter: &WorklistFilter,
    Asked { from, fetch, count }: Asked,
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
            from,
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
            .map_err(|_too_large| ApiError::new(proc::REQUEST, "the page is too large"))
    };
    let mut response = binding::read(
        &WorklistResult {
            offset: number(found.offset)?,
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
    if let Some(next) = &found.next {
        let next = HeaderValue::from_str(&token(next)?).map_err(|error| ApiError::store(&error))?;
        response.headers_mut().insert(CONTINUATION, next);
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
/// paged by `fetch` and `continuation`.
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
    page(&api, &principal, &filter, posted(query.as_deref())?).await
}

#[cfg(test)]
mod tests {
    use ferrotask_store::worklist::Place;
    use uuid::Uuid;

    use super::{Continuation, continuation, posted, query_filter, token};

    #[test]
    fn a_continuation_reads_back_as_the_token_it_made_and_another_is_refused() {
        let next = Continuation {
            after: Place {
                rank: 2_147_483_647,
                due: (9_223_372_036_854_775_807, 0),
                available: (1_765_000_000, 250_000_000),
                id: Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_0081),
            },
            considered: 180,
        };
        assert_eq!(next, continuation(&token(&next).unwrap()).unwrap());
        let short = token(&next).unwrap().chars().skip(2).collect::<String>();
        for forged in ["", "zz", short.as_str()] {
            assert!(continuation(forged).is_err(), "{forged:?}");
        }
    }

    // NOTE: PROC 2.0.0 draft, "REST binding (ITS)": a worklist request with `offset` is refused.
    #[test]
    fn the_worklist_refuses_offset_by_get_and_by_post() {
        assert!(query_filter(Some("offset=20")).is_err());
        assert!(posted(Some("offset=20")).is_err());
        let next = token(&Continuation {
            after: Place {
                rank: 1,
                due: (0, 0),
                available: (0, 0),
                id: Uuid::nil(),
            },
            considered: 1,
        })
        .unwrap();
        let (_, asked) = query_filter(Some(&format!("continuation={next}&fetch=5"))).unwrap();
        assert_eq!(
            (Some(1), 5),
            (asked.from.map(|from| from.considered), asked.fetch)
        );
        assert_eq!(5, posted(Some("fetch=5")).unwrap().fetch);
    }
}
