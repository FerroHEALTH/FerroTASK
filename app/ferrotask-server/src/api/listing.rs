// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The one execution search and a task plan execution's read on the
//! ITS-REST binding.
//!
//! `GET /work_plan_execution` takes the members of a `POPULATION_FILTER`
//! and `ehr_id` as parameters: it answers `list_executions`, or with
//! `view=population` `query_population` (PROC 2.0.0 draft, "REST binding
//! (ITS)", resource table, rule R16). It reads only the executions the
//! caller may see: a group subject's, and an individual subject's whose EHR
//! the caller's token reads and its grant covers, so neither a list nor a
//! count reveals another (rule R14).

use std::collections::BTreeMap;

use axum::extract::{Path, RawQuery};
use axum::response::Response;
use ferrotask_engine::lifecycle;
use ferrotask_engine::perform;
use ferrotask_engine::phase;
use ferrotask_engine::worklist;
use ferrotask_operator_api::sort::{ExecutionKey, Key as _};
use ferrotask_store::execution;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::population_count::PopulationCount;
use openehr_proc::draft::proc_2_0::execution::population_filter::PopulationFilter;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::api::binding::{self, Page, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Api, Principal, Shared, not_found, uid};
use crate::smart::table::Family;
use crate::worklist::reads::ReadAnswers;
use ferrohealth_smart::openehr::smart_scopes::Permission;

/// One execution search: its filter, the EHR it is held to, whether it
/// counts, and its page.
struct Search {
    filter: PopulationFilter,
    ehr: Option<String>,
    population: bool,
    page: Page,
}

/// Reads a query string into a search: a `POPULATION_FILTER`'s members
/// `definition` (repeated), `concept`, `status` (comma-separated
/// `EXECUTION_STATUS` names), `location` (`<terminology>::<code>`),
/// `created_after` and `group_by_location`, then `ehr_id`, `view`
/// (`population` for the counts), `offset` and `fetch`. The route's guard
/// has refused every other name.
fn query_filter(query: Option<&str>) -> Result<Search, ApiError> {
    let mut filter = PopulationFilter {
        definitions: None,
        concept: None,
        statuses: None,
        location: None,
        created_after: None,
        group_by_location: None,
    };
    let (mut page, mut ehr, mut population) = (Page::default(), None, false);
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
            "location" => {
                let (terminology, code) = value.split_once("::").ok_or_else(|| refused(name))?;
                filter.location = Some(Box::new(coded(terminology, code)));
            }
            "ehr_id" => ehr = Some(value.into_owned()),
            "view" if value == "population" => population = true,
            "view" => return Err(refused(name)),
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
            "fetch" => page.fetch = value.parse().map_err(|_not_a_count| refused(name))?,
            // NOTE: no specification governs this: our own design; the route's guard
            // (`api::query::REST`) admits no name but the ones above.
            _ => {}
        }
    }
    Ok(Search {
        filter,
        ehr,
        population,
        page,
    })
}

/// The code `code_string` of `terminology`, as a filter compares it.
fn coded(terminology: &str, code_string: &str) -> DvCodedText {
    DvCodedText {
        value: code_string.to_owned(),
        hyperlink: None,
        formatting: None,
        mappings: None,
        language: None,
        encoding: None,
        defining_code: CodePhrase {
            terminology_id: TerminologyId {
                value: terminology.to_owned(),
            },
            code_string: code_string.to_owned(),
            preferred_term: None,
        },
    }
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

/// The most executions one listing statement reads.
const SLICE: usize = 200;

impl Api {
    /// The executions the caller may see that `filter` selects, with
    /// `location` checked against their open tasks, oldest first, under the
    /// EHR `ehr` when given: the rows of `page`, or every one when `page` is
    /// `None`, with the subject keys that opened them.
    ///
    /// The store is read from the start a slice at a time, each slice as
    /// large as the rows the page still needs and at most [`SLICE`], and
    /// each slice's distinct EHRs are asked of the CDR once, answers kept
    /// for the request; the read stops once the page is full, so a page
    /// costs its own rows and those the caller may not see before it.
    async fn seen(
        &self,
        principal: &Principal,
        filter: &PopulationFilter,
        ehr: Option<&str>,
        page: Option<Page>,
    ) -> Result<
        (
            Vec<WorkPlanExecution>,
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
        let after = filter.created_after.as_deref().map(instant).transpose()?;
        let (skip, wanted) = page.map_or((0, usize::MAX), |page| (page.offset, page.fetch));
        let answers = ReadAnswers::default();
        let (mut keys, mut kept, mut skipped) = (BTreeMap::new(), Vec::new(), 0_usize);
        let mut from = None;
        while kept.len() < wanted {
            let needed = skip
                .saturating_sub(skipped)
                .saturating_add(wanted - kept.len())
                .clamp(1, SLICE);
            let mut conn = self
                .store
                .pool()
                .acquire()
                .await
                .map_err(|error| ApiError::store(&error))?;
            let slice = execution::listing::listed(
                &mut conn,
                execution::listing::Selection {
                    statuses: statuses.as_deref(),
                    attention: false,
                },
                ExecutionKey::DEFAULT,
                from,
                needed,
            )
            .await
            .map_err(|error| ApiError::store(&error))?;
            drop(conn);
            let full = slice.len() == needed;
            from = slice.last().map(|row| row.place);
            let key_ids: Vec<uuid::Uuid> = slice.iter().filter_map(|row| row.key_id).collect();
            keys.extend(self.readable_keys(principal, key_ids, &answers).await?);
            for row in slice {
                let key = match row.key_id {
                    Some(key_id) => match keys.get(&key_id) {
                        Some(key) => Some(key),
                        None => continue,
                    },
                    None => None,
                };
                let record = row
                    .open(key)
                    .map_err(|error| ApiError::store(&error))?
                    .record;
                if !self
                    .selects(principal, filter, (ehr, after), &record, &keys)
                    .await?
                {
                    continue;
                }
                if skipped < skip {
                    skipped += 1;
                } else if kept.len() < wanted {
                    kept.push(record);
                }
            }
            if !full {
                break;
            }
        }
        Ok((kept, keys))
    }

    /// Whether `filter` and the caller's grant select `record`, under the
    /// EHR `ehr` and created after `after` when given, and with an open
    /// task at the filter's `location` when it names one.
    async fn selects(
        &self,
        principal: &Principal,
        filter: &PopulationFilter,
        (ehr, after): (Option<&str>, Option<jiff::Timestamp>),
        record: &WorkPlanExecution,
        keys: &BTreeMap<uuid::Uuid, ferrotask_store::seal::SubjectKey>,
    ) -> Result<bool, ApiError> {
        let own = record.ehr_id.as_ref().map(HierObjectId::value);
        let selected = ehr.is_none_or(|ehr| own == Some(ehr))
            // NOTE: PROC 2.0.0 draft, "REST binding (ITS)", Authorisation: a `patient/` grant lists only its launch EHR's records.
            && principal
                .covers(
                    Family::Execution,
                    Permission::Search,
                    &record.definition.value,
                    own,
                )
                .is_ok()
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
        let Some(wanted) = filter.location.as_deref().filter(|_| selected) else {
            return Ok(selected);
        };
        let tasks = self.open_tasks(uid(record.uid.value())?, keys).await?;
        Ok(tasks
            .iter()
            .any(|(_, _, location)| location.as_ref().is_some_and(|at| same_code(at, wanted))))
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
        let items = execution::sealed::items_opened(&mut conn, execution_id, keys)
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
}

fn same_code(a: &DvCodedText, b: &DvCodedText) -> bool {
    a.defining_code.terminology_id.value == b.defining_code.terminology_id.value
        && a.defining_code.code_string == b.defining_code.code_string
}

/// `GET /work_plan_execution`: `list_executions`, or with
/// `view=population` `query_population`, over the filter its parameters
/// name.
///
/// # Errors
///
/// [`proc::REQUEST`] for a parameter the search does not take or a value
/// that does not read, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn executions(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let search = query_filter(query.as_deref())?;
    let ehr = search.ehr.as_deref();
    if search.population {
        let rows = population(&api, &principal, &search.filter, ehr).await?;
        return Ok(binding::read(&search.page.apply(rows), None));
    }
    let (page, _) = api
        .seen(&principal, &search.filter, ehr, Some(search.page))
        .await?;
    Ok(binding::read(&page, None))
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
    ehr: Option<&str>,
) -> Result<Vec<PopulationCount>, ApiError> {
    let by_location = filter.group_by_location == Some(true);
    let (seen, keys) = api.seen(principal, filter, ehr, None).await?;
    let mut executions: BTreeMap<(String, String), PopulationCount> = BTreeMap::new();
    let mut tasks: BTreeMap<TaskRow, PopulationCount> = BTreeMap::new();
    for record in seen {
        let execution_id = uid(record.uid.value())?;
        let open = api.open_tasks(execution_id, &keys).await?;
        let definition = &record.definition;
        let row = executions
            .entry((definition.value.clone(), record.status.as_str().to_owned()))
            .or_insert_with(|| PopulationCount {
                definition: definition.clone(),
                status: Some(record.status.clone()),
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

#[cfg(test)]
mod tests {
    use super::query_filter;

    #[test]
    fn a_view_other_than_population_is_refused() {
        assert!(query_filter(Some("view=population")).unwrap().population);
        let Err(refused) = query_filter(Some("view=table")) else {
            panic!("a view other than population reads");
        };
        assert!(refused.message().contains("view"), "{}", refused.message());
    }
}
