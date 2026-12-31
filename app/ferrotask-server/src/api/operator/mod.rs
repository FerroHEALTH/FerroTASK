// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator API under [`BASE`] (`docs/architecture.md` section 12),
//! outside the drafts' binding (section 11.1).
//!
//! It reads the running instances as the documents of
//! [`ferrotask_operator_api`], each instance opened with the keys the
//! server holds and projected onto the attributes section 12 keeps. Every
//! route needs `admin-operator.r` and the operator role (section 11.5),
//! and every view of an instance writes its access record before it
//! answers; [`governance`] holds the reads that show no instance. The
//! settings, halts, held commit points, change requests and artefacts keep
//! their one address in the REST API. `openapi-operator.json` beside the
//! crate describes the routes, and the `api` tests hold the two equal.

pub mod attention;
pub mod governance;
pub mod project;
pub mod record;

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path, RawQuery};
use axum::response::Response;
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_operator_api::execution::ExecutionPage;
use ferrotask_operator_api::execution::STATUSES;
use ferrotask_operator_api::history::HistoryPage;
use ferrotask_operator_api::sort::{self, ExecutionKey, Sort};
use ferrotask_store::execution;
use ferrotask_store::execution::listing::ListPlace;
use ferrotask_store::history::{self, Slice};
use ferrotask_store::moves;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use uuid::Uuid;

use crate::api::binding::{self, Page};
use crate::api::error::{ApiError, proc};
use crate::api::query::Admits;
use crate::api::{Api, Routes, Shared, not_found, uid};
use crate::audit::AccessLog;
use crate::smart::guard::Acting;
use record::{View, Viewed};

/// The base path every operator route is mounted under.
pub const BASE: &str = ferrotask_operator_api::paths::OPERATOR;

/// The most executions one listing page names.
pub const MAX_FETCH: usize = 200;

/// The query parameters `list_executions` admits.
pub const LIST_EXECUTIONS: Admits = Admits {
    operation: "list_executions",
    once: &[
        "fetch",
        "continuation",
        sort::SORT,
        sort::ORDER,
        "attention",
    ],
    repeated: &["status"],
};

/// The query parameters `get_execution` admits: none.
pub const GET_EXECUTION: Admits = Admits {
    operation: "get_execution",
    once: &[],
    repeated: &[],
};

/// The query parameters `read_history` admits.
pub const READ_HISTORY: Admits = Admits {
    operation: "read_history",
    once: &["offset", "fetch"],
    repeated: &[],
};

/// What every operator route admits, one entry per route.
pub const QUERIES: [Admits; 10] = [
    LIST_EXECUTIONS,
    governance::COUNT_EXECUTIONS,
    governance::COUNT_DAYS,
    GET_EXECUTION,
    READ_HISTORY,
    governance::LIST_DEPLOYMENTS,
    governance::READ_QUEUES,
    governance::LIST_COMMIT_POINTS,
    governance::READ_RATES,
    governance::LIST_OPERATOR_ACTIONS,
];

/// What a view's access record is written through and names.
#[derive(Debug, Clone)]
pub struct Viewing {
    /// The access record lane.
    pub log: AccessLog,
    /// `[auth] public_url`, FerroTASK as the record's origin; without it no
    /// view is answered.
    pub origin: Option<String>,
}

/// The routes of the operator API.
#[must_use]
pub fn routes() -> Routes {
    Routes::new(&QUERIES)
        .route(
            &http::Method::GET,
            "/work_plan_execution",
            "list_executions",
            list,
        )
        .route(
            &http::Method::GET,
            "/work_plan_execution/{uid}",
            "get_execution",
            get,
        )
        .route(
            &http::Method::GET,
            "/work_plan_execution/{uid}/history",
            "read_history",
            read_history,
        )
        .route(
            &http::Method::GET,
            "/execution_count",
            "count_executions",
            governance::count_executions,
        )
        .route(
            &http::Method::GET,
            "/daily_count",
            "count_days",
            governance::count_days,
        )
        .route(
            &http::Method::GET,
            "/deployment",
            "list_deployments",
            governance::list_deployments,
        )
        .route(
            &http::Method::GET,
            "/queue",
            "read_queues",
            governance::read_queues,
        )
        .route(
            &http::Method::GET,
            "/commit_point",
            "list_commit_points",
            governance::list_commit_points,
        )
        .route(
            &http::Method::GET,
            "/acceptance_rate",
            "read_rates",
            governance::read_rates,
        )
        .route(
            &http::Method::GET,
            "/operator_action",
            "list_operator_actions",
            governance::list_operator_actions,
        )
}

impl Api {
    /// Returns the access record lane and the view of `operation` on
    /// `resource` by the person `acting`.
    fn view<'a>(
        &'a self,
        acting: &'a Acting,
        operation: &'static str,
        resource: Option<&'a str>,
    ) -> Result<(&'a AccessLog, View<'a>), ApiError> {
        let viewing = &self.operations()?.viewing;
        let origin = viewing.origin.as_deref().ok_or_else(|| {
            ApiError::new(
                proc::UNAVAILABLE,
                "auth.public_url is not set, so no access record can name FerroTASK as its origin",
            )
        })?;
        Ok((
            &viewing.log,
            View {
                operator: acting.person(),
                operation,
                resource,
                origin,
                cdr: self
                    .cache
                    .current()
                    .ok()
                    .and_then(|snapshot| crate::cdr::base_url(&snapshot))
                    .map(String::from),
            },
        ))
    }

    /// Opens every subject key of `key_ids` an erasure left, by key id, and
    /// returns them with the EHR each belongs to.
    async fn held_keys(&self, key_ids: &[Uuid]) -> Result<Held, ApiError> {
        let mut held = Held::default();
        for (key, ehr) in subject::with_ehrs(self.store.pool(), key_ids, &self.kek)
            .await
            .map_err(|error| ApiError::store(&error))?
        {
            held.ehrs.insert(key.key_id(), ehr);
            held.keys.insert(key.key_id(), key);
        }
        Ok(held)
    }
}

/// The subject keys the server holds for a view, and the EHR of each, by
/// key id.
#[derive(Debug, Default)]
struct Held {
    keys: BTreeMap<Uuid, SubjectKey>,
    ehrs: BTreeMap<Uuid, String>,
}

impl Held {
    /// Returns the key `key_id` names, noting its EHR in `ehrs`; `None` for a
    /// key an erasure destroyed.
    fn open(&self, key_id: Uuid, ehrs: &mut BTreeSet<String>) -> Option<&SubjectKey> {
        let key = self.keys.get(&key_id)?;
        if let Some(ehr) = self.ehrs.get(&key_id) {
            ehrs.insert(ehr.clone());
        }
        Some(key)
    }
}

/// What a listing asks for.
#[derive(Debug)]
struct Listing {
    /// The statuses listed, every status when `None`.
    statuses: Option<Vec<String>>,
    /// Only the executions that need attention.
    attention: bool,
    /// The most executions.
    fetch: usize,
    /// The order of the page.
    sort: Sort<ExecutionKey>,
    /// The place the page starts after.
    after: Option<ListPlace>,
}

/// Reads the listing parameters of `query`.
fn listing(query: Option<&str>) -> Result<Listing, ApiError> {
    let (mut statuses, mut fetch, mut after, mut attention) =
        (None::<Vec<String>>, binding::DEFAULT_FETCH, None, false);
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "status" => {
                let status = ExecutionStatus::try_from(value.as_ref()).map_err(|_unknown| {
                    ApiError::new(proc::REQUEST, "status names no EXECUTION_STATUS")
                })?;
                statuses
                    .get_or_insert_default()
                    .push(status.as_str().to_owned());
            }
            "fetch" => {
                fetch = value
                    .parse::<usize>()
                    .ok()
                    .filter(|fetch| (1..=MAX_FETCH).contains(fetch))
                    .ok_or_else(|| {
                        ApiError::new(proc::REQUEST, "fetch is an integer from 1 to 200")
                    })?;
            }
            "continuation" => after = Some(continuation(&value)?),
            // NOTE: no specification governs the filter: our own design, with one form, so any value but `true` is refused.
            "attention" if value == "true" => attention = true,
            "attention" => {
                return Err(ApiError::new(
                    proc::REQUEST,
                    "attention takes the value true",
                ));
            }
            // `sorted` reads `sort` and `order`; the route's guard refused every other name.
            _ => {}
        }
    }
    Ok(Listing {
        statuses,
        attention,
        fetch,
        sort: binding::sorted(query)?,
        after,
    })
}

/// Reads the continuation `text`, `{status}_{micros}_{uuid}`, the place
/// of the execution the page before ended at.
fn continuation(text: &str) -> Result<ListPlace, ApiError> {
    let refused = || ApiError::new(proc::REQUEST, "the continuation is none this API gave");
    let (rest, id) = text.rsplit_once('_').ok_or_else(refused)?;
    let (status, micros) = rest.rsplit_once('_').ok_or_else(refused)?;
    Ok(ListPlace {
        status: STATUSES
            .iter()
            .find(|known| **known == status)
            .copied()
            .ok_or_else(refused)?,
        created_at_micros: micros.parse().map_err(|_not_a_number| refused())?,
        execution_id: Uuid::try_parse(id).map_err(|_not_uuid| refused())?,
    })
}

/// `list_executions`: one page of the work plan executions.
///
/// The page holds at most `fetch` executions after `continuation`, in the
/// order `sort` and `order` name, of the statuses `status` names, and only
/// those that need attention with `attention=true`.
///
/// An execution whose subject was erased is left out.
///
/// # Errors
///
/// [`proc::REQUEST`] for a parameter it does not admit or one that does not
/// read, and
/// [`proc::UNAVAILABLE`] when the store or the access record fails.
pub async fn list(
    api: Shared,
    acting: Acting,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let Listing {
        statuses,
        attention,
        fetch,
        sort,
        after,
    } = listing(query.as_deref())?;
    let (log, view) = api.view(&acting, "list_executions", None)?;
    let page = record::viewed(log, view, async {
        let mut conn = api
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let rows = execution::listing::listed(
            &mut conn,
            execution::listing::Selection {
                statuses: statuses.as_deref(),
                attention,
            },
            sort,
            after,
            fetch,
        )
        .await
        .map_err(|error| ApiError::store(&error))?;
        let ids: Vec<Uuid> = rows.iter().map(|row| row.place.execution_id).collect();
        let mut attended = attention::read(&mut conn, &ids).await?;
        drop(conn);
        let key_ids: Vec<Uuid> = rows.iter().filter_map(|row| row.key_id).collect();
        let keys = api.held_keys(&key_ids).await?;
        let full = rows.len() == fetch;
        let next = rows.last().map(|row| row.place);
        let (mut executions, mut ehrs) = (Vec::with_capacity(rows.len()), BTreeSet::new());
        for row in rows {
            let execution_id = row.place.execution_id;
            let key = match row.key_id {
                // NOTE: docs/architecture.md section 8.5: an erased subject's instance has no key, so it reads as absent.
                Some(key_id) => match keys.open(key_id, &mut ehrs) {
                    Some(key) => Some(key),
                    None => continue,
                },
                None => None,
            };
            let record = row
                .open(key)
                .map_err(|error| ApiError::store(&error))?
                .record;
            if let Some(ehr) = &record.ehr_id {
                ehrs.insert(ehr.value().to_owned());
            }
            executions.push(project::summary(&record, attended.remove(&execution_id)));
        }
        let delivered = executions.len();
        Ok(Viewed {
            document: ExecutionPage {
                executions,
                continuation: next.filter(|_| full).map(|place| {
                    format!(
                        "{}_{}_{}",
                        place.status, place.created_at_micros, place.execution_id
                    )
                }),
            },
            ehrs,
            delivered,
        })
    })
    .await?;
    Ok(binding::read(&page, None))
}

/// `get_execution`: the work plan execution with its task plan and item
/// executions, proposals and holds.
///
/// # Errors
///
/// [`proc::REQUEST`] for any query parameter, [`proc::NOT_FOUND`] for no
/// such execution or one whose subject was erased, and [`proc::UNAVAILABLE`] when the store or the access record
/// fails.
pub async fn get(
    api: Shared,
    acting: Acting,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let execution_id = uid(&text)?;
    let (log, view) = api.view(&acting, "get_execution", Some(&text))?;
    let document = record::viewed(log, view, async {
        let mut conn = api
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let (own, items) = execution::sealed::sealing_keys(&mut conn, execution_id)
            .await
            .map_err(|error| match error {
                execution::ExecutionError::Unknown => not_found(),
                error => ApiError::store(&error),
            })?;
        let key_ids: Vec<Uuid> = own.into_iter().chain(items).collect();
        let held = api.held_keys(&key_ids).await?;
        let mut ehrs = BTreeSet::new();
        let key = match own {
            Some(key_id) => Some(held.open(key_id, &mut ehrs).ok_or_else(not_found)?),
            None => None,
        };
        let stored = execution::work_plan(&mut conn, execution_id, key)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let plans = execution::plans(&mut conn, execution_id)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let items = execution::sealed::items_opened(&mut conn, execution_id, &held.keys)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let proposals = moves::of_execution::<Proposal>(&mut conn, execution_id)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let holds = moves::of_execution::<Hold>(&mut conn, execution_id)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let waiting = ferrotask_store::commit::waiting::keys(&mut conn, execution_id)
            .await
            .map_err(|error| ApiError::store(&error))?
            .iter()
            .map(|key| CommitKey::parse(key))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| ApiError::store(&error))?;
        ehrs.extend(held.ehrs.into_values());
        if let Some(ehr) = &stored.record.ehr_id {
            ehrs.insert(ehr.value().to_owned());
        }
        Ok(Viewed {
            document: project::execution(
                &stored.record,
                plans.iter().map(|plan| &plan.record),
                items.iter().map(|item| &item.record),
                proposals.iter().map(|proposal| &proposal.record),
                holds.iter().map(|hold| &hold.record),
                &waiting,
            ),
            ehrs,
            delivered: 1 + plans.len() + items.len() + proposals.len() + holds.len(),
        })
    })
    .await?;
    Ok(binding::read(&document, None))
}

/// `read_history`: the execution's events in sequence order, paged by
/// `offset` and `fetch`, an erased subject's event as its placeholder.
///
/// # Errors
///
/// [`proc::REQUEST`] for a parameter it does not admit or paging that does
/// not read, [`proc::NOT_FOUND`] for no such execution, and [`proc::UNAVAILABLE`] when the store or the
/// access record fails.
pub async fn read_history(
    api: Shared,
    acting: Acting,
    Path(text): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let execution_id = uid(&text)?;
    let page = Page::of(query.as_deref())?;
    let (log, view) = api.view(&acting, "read_history", Some(&text))?;
    let document = record::viewed(log, view, async {
        let mut conn = api
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        execution::sealed::sealing_keys(&mut conn, execution_id)
            .await
            .map_err(|error| match error {
                execution::ExecutionError::Unknown => not_found(),
                error => ApiError::store(&error),
            })?;
        drop(conn);
        let key_ids = history::key_ids(api.store.pool(), execution_id)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let held = api.held_keys(&key_ids).await?;
        let rows = history::slice(
            api.store.pool(),
            &Slice::page(
                execution_id,
                (i64::MIN, i64::MAX),
                &key_ids,
                (page.offset, Some(page.fetch)),
            ),
        )
        .await
        .map_err(|error| ApiError::store(&error))?;
        let (mut events, mut ehrs) = (Vec::with_capacity(rows.len()), BTreeSet::new());
        for row in rows {
            let class = project::class(&row.event_kind).ok_or_else(|| {
                ApiError::new(proc::UNAVAILABLE, "a history row is no execution event")
            })?;
            let body = match (row.key_id, &row.seal_algorithm) {
                (Some(key_id), Some(algorithm)) => {
                    let Some(key) = held.open(key_id, &mut ehrs) else {
                        events.push(project::erased(class, row.seq));
                        continue;
                    };
                    key.open(history::BODY_COLUMN, algorithm, &row.body)
                        .map_err(|error| ApiError::store(&error))?
                }
                (Some(_), None) => {
                    return Err(ApiError::new(
                        proc::UNAVAILABLE,
                        "a sealed history row names no seal algorithm",
                    ));
                }
                (None, _) => zeroize::Zeroizing::new(row.body),
            };
            let event = history::decode(&row.event_kind, &body)
                .map_err(|error| ApiError::store(&error))?
                .ok_or_else(|| {
                    ApiError::new(proc::UNAVAILABLE, "a history row is no execution event")
                })?;
            events.push(project::event(&event, row.seq));
        }
        let delivered = events.len();
        Ok(Viewed {
            document: HistoryPage { events },
            ehrs,
            delivered,
        })
    })
    .await?;
    Ok(binding::read(&document, None))
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::sort::{ActionKey, Direction, ExecutionKey, Key as _, Sort};
    use http::StatusCode;

    use super::{GET_EXECUTION, LIST_EXECUTIONS, READ_HISTORY, continuation, governance, listing};
    use crate::api::binding::sorted;
    use crate::api::query::Admits;

    /// Asserts that `route` admits each of its parameters once, and refuses
    /// an unknown one and each named-once one given twice, by name.
    fn refuses_unknown_and_repeated(route: Admits) {
        let every: Vec<String> = route.names().map(|name| format!("{name}=1")).collect();
        assert!(route.check(Some(&every.join("&"))).is_ok(), "{route:?}");
        let unknown = route.check(Some("page_size=1")).unwrap_err();
        assert_eq!(StatusCode::BAD_REQUEST, unknown.status());
        assert!(
            unknown.message().contains("page_size"),
            "{}",
            unknown.message()
        );
        for name in route.once {
            let repeated = route
                .check(Some(&format!("{name}=1&{name}=2")))
                .unwrap_err();
            assert_eq!(StatusCode::BAD_REQUEST, repeated.status(), "{name}");
            assert!(repeated.message().contains(name), "{}", repeated.message());
        }
        for name in route.repeated {
            assert!(route.check(Some(&format!("{name}=1&{name}=2"))).is_ok());
        }
    }

    #[test]
    fn list_executions_refuses_an_unknown_or_repeated_parameter() {
        refuses_unknown_and_repeated(LIST_EXECUTIONS);
        assert!(
            LIST_EXECUTIONS
                .check(Some("sort=created&page_size=3"))
                .is_err()
        );
        assert!(LIST_EXECUTIONS.check(Some("fetch=2&fetch=3")).is_err());
    }

    #[test]
    fn the_attention_filter_takes_true_and_refuses_any_other_value() {
        assert!(
            listing(Some("attention=true&status=active"))
                .unwrap()
                .attention
        );
        assert!(!listing(None).unwrap().attention);
        for refused in ["attention=false", "attention=1", "attention="] {
            assert_eq!(
                StatusCode::BAD_REQUEST,
                listing(Some(refused)).unwrap_err().status(),
                "{refused}"
            );
        }
    }

    #[test]
    fn count_executions_refuses_an_unknown_or_repeated_parameter() {
        refuses_unknown_and_repeated(governance::COUNT_EXECUTIONS);
        assert!(
            governance::COUNT_EXECUTIONS
                .check(Some("status=active"))
                .is_err()
        );
    }

    #[test]
    fn get_execution_refuses_any_parameter() {
        refuses_unknown_and_repeated(GET_EXECUTION);
        assert!(GET_EXECUTION.check(Some("fetch=1")).is_err());
    }

    #[test]
    fn read_history_refuses_an_unknown_or_repeated_parameter() {
        refuses_unknown_and_repeated(READ_HISTORY);
    }

    #[test]
    fn list_deployments_refuses_an_unknown_or_repeated_parameter() {
        refuses_unknown_and_repeated(governance::LIST_DEPLOYMENTS);
    }

    #[test]
    fn read_queues_refuses_any_parameter() {
        refuses_unknown_and_repeated(governance::READ_QUEUES);
        assert!(governance::READ_QUEUES.check(Some("sort=created")).is_err());
    }

    #[test]
    fn read_rates_refuses_an_unknown_or_repeated_parameter() {
        refuses_unknown_and_repeated(governance::READ_RATES);
        assert!(governance::READ_RATES.check(Some("offset=1")).is_err());
    }

    #[test]
    fn list_operator_actions_refuses_an_unknown_or_repeated_parameter() {
        refuses_unknown_and_repeated(governance::LIST_OPERATOR_ACTIONS);
    }

    #[test]
    fn list_commit_points_refuses_an_unknown_or_repeated_parameter() {
        refuses_unknown_and_repeated(governance::LIST_COMMIT_POINTS);
        assert!(
            governance::LIST_COMMIT_POINTS
                .check(Some("sort=state"))
                .is_err()
        );
    }

    #[test]
    fn a_list_takes_its_default_sort_when_none_is_named() {
        assert_eq!(
            ActionKey::DEFAULT,
            sorted::<ActionKey>(Some("offset=2")).unwrap()
        );
        assert_eq!(ActionKey::DEFAULT, sorted::<ActionKey>(None).unwrap());
    }

    #[test]
    fn a_named_key_and_order_are_the_sort() {
        assert_eq!(
            Sort {
                key: ExecutionKey::Status,
                direction: Direction::Descending
            },
            listing(Some("status=active&sort=status&order=desc"))
                .unwrap()
                .sort
        );
    }

    #[test]
    fn an_unknown_key_or_order_or_a_repeat_is_refused() {
        for query in [
            "sort=subject",
            "sort=created&order=up",
            "sort=created&sort=status",
            "order=asc&order=asc",
        ] {
            let refused = sorted::<ExecutionKey>(Some(query)).unwrap_err();
            assert_eq!(StatusCode::BAD_REQUEST, refused.status(), "{query}");
        }
    }

    #[test]
    fn a_continuation_names_the_status_time_and_execution_of_its_place() {
        let place =
            continuation("entered_in_error_1765324800000000_5b0e1c7a-0000-4000-8000-00000000a001")
                .unwrap();
        assert_eq!(
            ("entered_in_error", 1_765_324_800_000_000),
            (place.status, place.created_at_micros)
        );
        for refused in [
            "1765324800000000_5b0e1c7a-0000-4000-8000-00000000a001",
            "paused_1765324800000000_5b0e1c7a-0000-4000-8000-00000000a001",
        ] {
            assert_eq!(
                StatusCode::BAD_REQUEST,
                continuation(refused).unwrap_err().status(),
                "{refused}"
            );
        }
    }
}
