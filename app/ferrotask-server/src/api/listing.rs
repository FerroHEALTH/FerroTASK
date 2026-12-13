// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `list_executions`, `query_population`, a task plan execution's read and
//! one history segment's read on the ITS-REST binding.
//!
//! `list_executions` is `GET /work_plan_execution`, `GET
//! {ehr}/work_plan_execution` and `POST /work_plan_execution/query` with a
//! `POPULATION_FILTER`; `query_population` is `GET` and `POST
//! /population` (PROC 2.0.0 draft, "REST binding (ITS)", resource table,
//! rule R16). Each reads only the executions the caller may see: a group
//! subject's, and an individual subject's whose EHR the caller's token
//! reads, so neither a list nor a count reveals another (rule R14).

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::response::Response;
use ferrotask_engine::lifecycle;
use ferrotask_engine::perform;
use ferrotask_engine::phase;
use ferrotask_engine::worklist;
use ferrotask_store::execution::{self, Listed};
use ferrotask_store::history;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::population_count::PopulationCount;
use openehr_proc::draft::proc_2_0::execution::population_filter::PopulationFilter;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::api::binding::{self, Page, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Api, Principal, Shared, not_found, uid};

/// The page a list answers when `fetch` is absent.
const PAGE: usize = 50;

/// Reads a query string into a `POPULATION_FILTER`'s simple members and the
/// page: `definition` (repeated), `concept`, `status` (comma-separated
/// `EXECUTION_STATUS` names), `created_after`, `group_by_location`,
/// `offset` and `fetch`.
fn query_filter(query: Option<&str>) -> Result<(PopulationFilter, Page), ApiError> {
    let mut filter = PopulationFilter {
        definitions: None,
        concept: None,
        statuses: None,
        location: None,
        created_after: None,
        group_by_location: None,
    };
    let mut page = Page::default();
    let refused = |name: &str| ApiError::new(proc::REQUEST, format!("{name} does not read"));
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        let name = name.as_ref();
        match name {
            "definition" => filter
                .definitions
                .get_or_insert_with(Vec::new)
                .push(DefinitionId {
                    value: value.into_owned(),
                }),
            "concept" => filter.concept = Some(value.into_owned()),
            "status" => {
                let statuses = value
                    .split(',')
                    .map(|status| {
                        serde_json::from_str::<ExecutionStatus>(&format!("\"{status}\""))
                            .map_err(|_unread| refused(name))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                filter.statuses = Some(statuses);
            }
            "created_after" => {
                filter.created_after = Some(Box::new(Iso8601DateTime {
                    value: value.into_owned(),
                }));
            }
            "group_by_location" => {
                filter.group_by_location = Some(match value.as_ref() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(refused(name)),
                });
            }
            "offset" => page.offset = value.parse().map_err(|_not_a_count| refused(name))?,
            "fetch" => page.fetch = Some(value.parse().map_err(|_not_a_count| refused(name))?),
            _ => {
                return Err(ApiError::new(
                    proc::REQUEST,
                    format!("the search takes no parameter {name}"),
                ));
            }
        }
    }
    Ok((filter, page))
}

/// An instant of the filter as a timestamp.
fn instant(value: &Iso8601DateTime) -> Result<jiff::Timestamp, ApiError> {
    value
        .value
        .parse()
        .map_err(|_unread| ApiError::new(proc::REQUEST, "an instant does not read"))
}

/// Whether `definition` is of the concept `namespace::concept_id`.
fn of_concept(definition: &DefinitionId, concept: &str) -> bool {
    ferrotask_tp::id::definition_id(&definition.value)
        .is_ok_and(|id| format!("{}::{}", id.namespace, id.concept) == concept)
}

/// One execution the caller may see that the filter's own members select.
struct Seen {
    record: WorkPlanExecution,
}

impl Api {
    /// The executions the caller may see that `filter` selects by
    /// definition, concept, status and creation, oldest first, under the EHR
    /// `ehr` when given.
    async fn seen(
        &self,
        principal: &Principal,
        filter: &PopulationFilter,
        ehr: Option<&str>,
    ) -> Result<
        (
            Vec<Seen>,
            BTreeMap<uuid::Uuid, ferrotask_store::seal::SubjectKey>,
        ),
        ApiError,
    > {
        let statuses: Option<Vec<String>> = filter.statuses.as_ref().map(|statuses| {
            statuses
                .iter()
                .map(|status| status.as_str().to_owned())
                .collect()
        });
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let listed = execution::listed(&mut conn, statuses.as_deref())
            .await
            .map_err(|error| ApiError::store(&error))?;
        drop(conn);
        let key_ids: Vec<uuid::Uuid> = listed.iter().filter_map(|row| row.key_id).collect();
        let keys = self.readable_keys(principal, key_ids).await?;
        let after = filter.created_after.as_deref().map(instant).transpose()?;
        let mut seen = Vec::new();
        for Listed {
            execution_id,
            key_id,
        } in listed
        {
            let key = match key_id {
                Some(key_id) => match keys.get(&key_id) {
                    Some(key) => Some(key),
                    None => continue,
                },
                None => None,
            };
            let record = self.work_plan_of(execution_id, key).await?.record;
            let selected = ehr
                .is_none_or(|ehr| record.ehr_id.as_ref().map(HierObjectId::value) == Some(ehr))
                && filter
                    .definitions
                    .as_ref()
                    .is_none_or(|definitions| definitions.contains(&record.definition))
                && filter
                    .concept
                    .as_deref()
                    .is_none_or(|concept| of_concept(&record.definition, concept))
                && match after {
                    Some(after) => instant(&record.created_time)? > after,
                    None => true,
                };
            if selected {
                seen.push(Seen { record });
            }
        }
        Ok((seen, keys))
    }

    /// The open tasks of `execution_id` the caller may see, each with the
    /// location of its `PERFORMER_SPEC`.
    async fn open_tasks(
        &self,
        execution_id: uuid::Uuid,
        keys: &BTreeMap<uuid::Uuid, ferrotask_store::seal::SubjectKey>,
    ) -> Result<Vec<(String, TaskState, Option<DvCodedText>)>, ApiError> {
        let running = self.running(execution_id, None).await?;
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let items = execution::items_opened(&mut conn, execution_id, keys)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let mut open = Vec::new();
        for stored in items {
            let ItemExecution::TaskExecution(task) = stored.record else {
                continue;
            };
            if lifecycle::outcome(&task.state).is_ok_and(lifecycle::Outcome::is_terminal) {
                continue;
            }
            let location = phase::plan_item(&running.plan, &task.item_id).and_then(|item| {
                worklist::performer(item, perform::refined(item, &running.refined))
                    .and_then(|performer| performer.location.as_deref().cloned())
            });
            open.push((task.item_id, task.state, location));
        }
        Ok(open)
    }

    /// The executions `filter` selects, with `location` checked against
    /// their open tasks.
    async fn selected(
        &self,
        principal: &Principal,
        filter: &PopulationFilter,
        ehr: Option<&str>,
    ) -> Result<Vec<WorkPlanExecution>, ApiError> {
        let (seen, keys) = self.seen(principal, filter, ehr).await?;
        let Some(wanted) = filter.location.as_deref() else {
            return Ok(seen.into_iter().map(|seen| seen.record).collect());
        };
        let mut kept = Vec::new();
        for seen in seen {
            let execution_id = uid(seen.record.uid.value())?;
            let tasks = self.open_tasks(execution_id, &keys).await?;
            if tasks
                .iter()
                .any(|(_, _, location)| location.as_ref().is_some_and(|at| same_code(at, wanted)))
            {
                kept.push(seen.record);
            }
        }
        Ok(kept)
    }
}

fn same_code(a: &DvCodedText, b: &DvCodedText) -> bool {
    a.defining_code.terminology_id.value == b.defining_code.terminology_id.value
        && a.defining_code.code_string == b.defining_code.code_string
}

/// The page `filter` selects, paged as `page` asks.
async fn list(
    api: &Api,
    principal: &Principal,
    filter: &PopulationFilter,
    ehr: Option<&str>,
    page: Page,
) -> Result<Response, ApiError> {
    let page = Page {
        fetch: page.fetch.or(Some(PAGE)),
        ..page
    };
    let selected = api.selected(principal, filter, ehr).await?;
    Ok(binding::read(&page.apply(selected), None))
}

/// `GET /work_plan_execution`: `list_executions` with the filter's simple
/// members as query parameters.
///
/// # Errors
///
/// [`proc::REQUEST`] for a parameter the list does not take or a value
/// that does not read, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn executions(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let (filter, page) = query_filter(query.as_deref())?;
    list(&api, &principal, &filter, None, page).await
}

/// `GET {ehr}/work_plan_execution`: `list_executions` of the EHR the path
/// names.
///
/// # Errors
///
/// As [`executions`].
pub async fn executions_in_ehr(
    api: Shared,
    principal: Principal,
    Path(ehr_id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let (filter, page) = query_filter(query.as_deref())?;
    list(&api, &principal, &filter, Some(&ehr_id), page).await
}

/// `POST /work_plan_execution/query`: `list_executions` with a whole
/// `POPULATION_FILTER`, paged by `offset` and `fetch`.
///
/// # Errors
///
/// As [`executions`].
pub async fn executions_by_filter(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Result<Response, ApiError> {
    let filter: PopulationFilter = binding::json(&body)?;
    let page = Page::of(query.as_deref())?;
    list(&api, &principal, &filter, None, page).await
}

/// The definition, item, task state and location code of a task row.
type TaskRow = (String, String, String, Option<(String, String)>);

/// The `POPULATION_COUNT` rows of the executions `filter` selects: one per
/// definition and status, and one per definition, open task item and
/// state, each per location as well when `group_by_location` is true.
async fn population(
    api: &Api,
    principal: &Principal,
    filter: &PopulationFilter,
) -> Result<Vec<PopulationCount>, ApiError> {
    let by_location = filter.group_by_location == Some(true);
    let (seen, keys) = api.seen(principal, filter, None).await?;
    let mut executions: BTreeMap<(String, String), PopulationCount> = BTreeMap::new();
    let mut tasks: BTreeMap<TaskRow, PopulationCount> = BTreeMap::new();
    for seen in seen {
        let execution_id = uid(seen.record.uid.value())?;
        let open = api.open_tasks(execution_id, &keys).await?;
        if let Some(wanted) = filter.location.as_deref()
            && !open
                .iter()
                .any(|(_, _, location)| location.as_ref().is_some_and(|at| same_code(at, wanted)))
        {
            continue;
        }
        let definition = &seen.record.definition;
        let row = executions
            .entry((
                definition.value.clone(),
                seen.record.status.as_str().to_owned(),
            ))
            .or_insert_with(|| PopulationCount {
                definition: definition.clone(),
                status: Some(seen.record.status.clone()),
                item_id: None,
                task_state: None,
                location: None,
                count: 0,
            });
        row.count = row.count.saturating_add(1);
        for (item_id, state, location) in open {
            let location = location.filter(|_| by_location);
            let place = location.as_ref().map(|at| {
                (
                    at.defining_code.terminology_id.value.clone(),
                    at.defining_code.code_string.clone(),
                )
            });
            let row = tasks
                .entry((
                    definition.value.clone(),
                    item_id.clone(),
                    state.as_str().to_owned(),
                    place,
                ))
                .or_insert_with(|| PopulationCount {
                    definition: definition.clone(),
                    status: None,
                    item_id: Some(item_id),
                    task_state: Some(state),
                    location: location.map(Box::new),
                    count: 0,
                });
            row.count = row.count.saturating_add(1);
        }
    }
    let rows = executions
        .into_values()
        .chain(tasks.into_values())
        .collect();
    Ok(rows)
}

/// `GET /population`: `query_population` with the filter's simple members
/// as query parameters.
///
/// # Errors
///
/// [`proc::REQUEST`] for a parameter the search does not take or a value
/// that does not read, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get_population(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let (filter, page) = query_filter(query.as_deref())?;
    let rows = population(&api, &principal, &filter).await?;
    Ok(binding::read(&page.apply(rows), None))
}

/// `POST /population`: `query_population` with a whole
/// `POPULATION_FILTER`, paged by `offset` and `fetch`.
///
/// # Errors
///
/// As [`get_population`].
pub async fn post_population(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Result<Response, ApiError> {
    let filter: PopulationFilter = binding::json(&body)?;
    let page = Page::of(query.as_deref())?;
    let rows = population(&api, &principal, &filter).await?;
    Ok(binding::read(&page.apply(rows), None))
}

/// `GET /task_plan_execution/{uid}`: the task plan execution with its
/// entity tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such plan or one of an execution the caller
/// may not read, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get_plan(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let plan_id = uid(&text)?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let plan = execution::plan(&mut conn, plan_id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(not_found)?;
    drop(conn);
    let key = api.execution_key(&principal, plan.execution_id).await?;
    api.authorise_execution(&principal, plan.execution_id, key.as_ref())
        .await?;
    let tag = Tag::new(plan_id, plan.row_version);
    Ok(binding::read(&plan.record, Some(&tag)))
}

/// `GET /history_segment/{uid}`: one `HISTORY_SEGMENT` with the events of
/// its range the caller may see.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such segment or one of an execution the
/// caller may not read, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get_segment(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let segment_id = uid(&text)?;
    let mut segment = history::segment_of(api.store.pool(), segment_id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(not_found)?;
    let execution_id = uid(segment.work_plan_execution.value())?;
    let events = crate::api::executions::events(&api, &principal, execution_id).await?;
    let (first, last) = (segment.first_sequence, segment.last_sequence);
    segment.events = Some(
        events
            .into_iter()
            .filter_map(|entry| match entry {
                crate::api::executions::Entry::Event(event) => Some(event),
                crate::api::executions::Entry::Erased(_) => None,
            })
            .filter(|event| {
                let sequence = history::sequence(event);
                sequence >= first && last.is_none_or(|last| sequence <= last)
            })
            .collect(),
    );
    Ok(binding::read(&segment, None))
}
