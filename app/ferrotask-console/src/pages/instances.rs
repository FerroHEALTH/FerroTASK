// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The running executions, one execution with its records, and its history
//! (`docs/architecture.md` section 12).
//!
//! An execution is named by its own uid alone. Its records show the
//! attributes section 12 keeps, which are all the operator API serves:
//! never the subject, an EHR id, a performer or a value. The listing posts
//! its page, its size, its status filter and the continuations the
//! operator API gave for the pages before, so no position reaches a URL
//! (FerroUI `.claude/rules/console-ui.md` §0). Every read is the operator's
//! own, under `admin-operator.r` and the operator role, which the server
//! checks. No specification governs the console's pages: our own design.

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::query::SIZE_KEY;
use ferrohealth_ui::table::model::{Noun, OpenWindow, Paging};
use ferrohealth_ui::table::pager::{Listing, PostTo, post_open_pager};
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::button::{Variant, link_button};
use ferrohealth_ui::view::form::{Field, SELECT};
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{Crumb, Header, card, definitions, or_none, page_heading};
use ferrotask_operator_api::execution::STATUSES;
use ferrotask_operator_api::execution::{
    ExecutionSummary, ItemExecution, ItemKind, TaskPlanExecution, WorkPlanExecution,
};
use ferrotask_operator_api::history::{EventClass, HistoryEvent};
use ferrotask_operator_api::sort::{ExecutionKey, Sort};

use crate::app::{Drawn, framed_page};
use crate::locale::messages::Msg;
use crate::locale::{catalog, tr, tr_with};
use crate::pages::{Paged, Sorted, Submitted, form, hidden, offset_pager, refused, submit};
use crate::paths::{INSTANCES, instance};
use crate::server::visit::Visit;

/// The separator of the continuations the listing carries.
const TRAIL: char = ' ';

/// What the listing's forms post: the page, the size, the sort, the status
/// filter and the continuations of the pages before.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Listed {
    /// The page asked for.
    page: Option<String>,
    /// The rows a page shows.
    size: Option<String>,
    /// The key sorted by.
    sort: Option<String>,
    /// The direction of the sort.
    order: Option<String>,
    /// The status filtered by, empty for every status.
    status: String,
    /// The continuation of each page after the first, in order.
    trail: String,
}

/// The mark of an execution or a record in `status`.
pub(crate) fn mark(status: &str) -> Mark {
    match status {
        "active" | "available" | "underway" | "completed" => Mark::Ok,
        "suspended" => Mark::Warn,
        "failed" => Mark::Bad,
        "cancelled" | "abandoned" | "entered_in_error" => Mark::Off,
        _ => Mark::Neutral,
    }
}

/// The value `value` as text, or the muted none.
fn optional(locale: &Locale, value: Option<&str>) -> Html {
    or_none(locale, value.unwrap_or_default().to_owned())
}

/// The continuation of the page `paging` asks for, from the continuations
/// `trail` names for the pages after the first; `None` with no trail for
/// the first page, and `None` past the pages the trail reaches.
fn continuation_of(paging: Paging, trail: &str) -> (Option<String>, Vec<String>) {
    if paging.page <= 1 {
        return (None, Vec::new());
    }
    let trail: Vec<String> = trail
        .split(TRAIL)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect();
    let index = usize::try_from(paging.page.saturating_sub(2)).unwrap_or(usize::MAX);
    (trail.get(index).cloned(), trail)
}

/// Reads the page `paging` asks for of the executions in `status` in the
/// order `sort` names, with the trail that carries its continuation to the
/// next page; a page past the trail is empty.
async fn fetch(
    visit: &Visit,
    (paging, sort): (Paging, Sort<ExecutionKey>),
    status: Option<&str>,
    trail: &str,
) -> Result<(Vec<ExecutionSummary>, Vec<String>), crate::client::CallError> {
    let (continuation, mut trail) = continuation_of(paging, trail);
    if paging.page > 1 && continuation.is_none() {
        return Ok((Vec::new(), trail));
    }
    let statuses: Vec<&str> = status.into_iter().collect();
    let page = visit
        .state()
        .ferrotask()
        .executions(
            &visit.token,
            &statuses,
            sort,
            paging.size,
            continuation.as_deref(),
        )
        .await?;
    let kept = usize::try_from(paging.page.saturating_sub(1)).unwrap_or(usize::MAX);
    trail.truncate(kept);
    trail.extend(page.continuation);
    Ok((page.executions, trail))
}

/// `GET /` and `POST /`: the page, the size, the sort and the status filter
/// the pager, a sortable header or the filter form names, the first page of
/// every execution oldest first when none.
pub async fn list(visit: Visit, Submitted(listed): Submitted<Listed>) -> Response {
    let visit = &visit;
    let locale = visit.locale();
    let paging = Paging::read(listed.page.as_deref(), listed.size.as_deref());
    let sorted = Sorted::<ExecutionKey>::posted(listed.sort.as_deref(), listed.order.as_deref());
    let status = STATUSES
        .iter()
        .find(|status| **status == listed.status)
        .copied();
    let (page, trail) = match fetch(visit, (paging, sorted.asked), status, &listed.trail).await {
        Ok(fetched) => fetched,
        Err(error) => return refused(visit, &error),
    };
    let held = u32::try_from(page.len()).unwrap_or(u32::MAX);
    let window = OpenWindow::of(paging, held);
    let filtered = [
        (
            String::from("status"),
            String::from(status.unwrap_or_default()),
        ),
        (String::from(SIZE_KEY), paging.size.to_string()),
    ];
    let mut fields = filtered.to_vec();
    fields.extend(sorted.fields.iter().cloned());
    fields.push((String::from("trail"), trail.join(&TRAIL.to_string())));
    let columns = [
        Column::text("uid", tr(locale, Msg::ColumnExecution)),
        Column::text("definition", tr(locale, Msg::ColumnDefinition)),
        Column::text("status", tr(locale, Msg::ColumnStatus)).sortable(),
        Column::text("created", tr(locale, Msg::ColumnCreated)).sortable(),
    ];
    let caption = tr(locale, Msg::Instances);
    let body = if page.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoExecutions)))
    } else {
        Body::Rows(Html::join(
            page.iter().map(|row| summary_row(&columns, row)),
        ))
    };
    let noun = Noun::new(ferrohealth_ui::i18n::Message::new(
        catalog(),
        Msg::NounExecutions.id(),
    ));
    let pager = post_open_pager(
        locale,
        Listing::new(tr(locale, Msg::InstancesPager)).noun(noun),
        window,
        PostTo {
            id: "instances",
            action: INSTANCES,
            fields: &fields,
        },
    );
    let heading = page_heading(
        locale,
        Header {
            title: tr(locale, Msg::Instances).into(),
            subtitle: Some(tr(locale, Msg::InstancesLead).into()),
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let content = stack_at(
        Gap::Loose,
        heading
            .then(filter(locale, status, &sorted))
            .then(data_table(
                DataTable::new(&caption, &columns, body)
                    .with_sorting(sorted.sorting(INSTANCES, &filtered)),
            ))
            .then(pager),
    );
    framed_page(
        visit,
        Drawn::new(caption.clone(), content).with_flash(crate::pages::flash(&visit.guest)),
    )
}

/// The status filter, a form that posts the first page of the status it
/// names in the order `sorted` names.
fn filter(locale: &Locale, status: Option<&str>, sorted: &Sorted<ExecutionKey>) -> Html {
    let options = std::iter::once(("", tr(locale, Msg::EveryStatus)))
        .chain(
            STATUSES
                .iter()
                .map(|status| (*status, (*status).to_owned())),
        )
        .map(|(value, words)| {
            let chosen = if Some(value) == status || (value.is_empty() && status.is_none()) {
                " selected"
            } else {
                ""
            };
            format!(
                "<option value=\"{}\"{chosen}>{}</option>",
                Html::text(value),
                Html::text(words)
            )
        })
        .collect::<Vec<String>>()
        .concat();
    let select = Html::raw(format!(
        "<select id=\"status\" name=\"status\" class=\"{SELECT}\">{options}</select>"
    ));
    form(
        INSTANCES,
        Html::join(
            sorted
                .fields
                .iter()
                .map(|(name, value)| hidden(name, value)),
        )
        .then(Field::new("status", tr(locale, Msg::FilterStatus)).view(select))
        .then(submit(
            Variant::Secondary,
            &tr(locale, Msg::FilterApply),
            None,
        )),
    )
}

/// The row of one execution of the listing.
fn summary_row(columns: &[Column; 4], row: &ExecutionSummary) -> Html {
    let [_, definition, status, created] = columns;
    Html::raw(format!(
        "<tr>{}{}{}{}</tr>",
        title_cell(None, Some(&instance(&row.uid)), Html::text(&row.uid), None),
        cell(definition, Html::text(&row.definition)),
        cell(status, state(mark(&row.status), row.status.clone(), None)),
        cell(created, Html::text(&row.created_time)),
    ))
}

/// `GET /instances/{uid}`: one execution with its plan and item records and
/// its states over the plan graph.
pub async fn execution(visit: Visit, Path(uid): Path<String>) -> Response {
    let locale = visit.locale();
    let execution = match visit
        .state()
        .ferrotask()
        .execution(&visit.token, &uid)
        .await
    {
        Ok(execution) => execution,
        Err(error) => return refused(&visit, &error),
    };
    let heading = page_heading(
        locale,
        Header {
            title: execution.uid.clone().into(),
            subtitle: Some(tr(locale, Msg::ExecutionLead).into()),
            crumbs: vec![Crumb::new(tr(locale, Msg::Instances), INSTANCES)],
            mono: true,
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let client = visit.state().ferrotask();
    let read = client.definition(&visit.token, &execution.definition).await;
    let report = client
        .load_report(&visit.token, &execution.definition)
        .await;
    let graph = crate::pages::plan_graph::graph_panel(
        locale,
        read,
        report.as_ref().ok().map(|report| report.moves.as_slice()),
        Some(crate::pages::plan_graph::Run {
            execution: &execution,
            now: jiff::Timestamp::now(),
        }),
    );
    let history = link_button(
        crate::paths::history(&execution.uid),
        Variant::Secondary,
        None,
        tr(locale, Msg::ShowHistory),
    );
    let content = stack_at(
        Gap::Loose,
        heading
            .then(card(
                tr(locale, Msg::ExecutionRecord),
                facts(locale, &execution),
            ))
            .then(history)
            .then(graph)
            .then(plans_table(locale, &execution.plans))
            .then(items_table(locale, &execution.items)),
    );
    framed_page(&visit, Drawn::new(execution.uid.clone(), content))
}

/// The facts of a work plan execution's own record.
fn facts(locale: &Locale, execution: &WorkPlanExecution) -> Html {
    let link = |uid: Option<&String>| {
        uid.map_or_else(
            || optional(locale, None),
            |uid| title_link(&instance(uid), uid),
        )
    };
    definitions(vec![
        (
            tr(locale, Msg::ColumnDefinition),
            Html::text(&execution.definition),
        ),
        (
            tr(locale, Msg::ColumnStatus),
            state(mark(&execution.status), execution.status.clone(), None),
        ),
        (
            tr(locale, Msg::ColumnCreated),
            Html::text(&execution.created_time),
        ),
        (
            tr(locale, Msg::ActivationTime),
            optional(locale, execution.activation_time.as_deref()),
        ),
        (
            tr(locale, Msg::TimelineOrigin),
            optional(locale, execution.timeline_origin.as_deref()),
        ),
        (
            tr(locale, Msg::TerminationTime),
            optional(locale, execution.termination_time.as_deref()),
        ),
        (tr(locale, Msg::Replaces), link(execution.replaces.as_ref())),
        (
            tr(locale, Msg::ReplacedBy),
            link(execution.replaced_by.as_ref()),
        ),
    ])
}

/// A link to `href` showing `words`.
fn title_link(href: &str, words: &str) -> Html {
    Html::raw(format!(
        "<a href=\"{}\">{}</a>",
        Html::text(href),
        Html::text(words)
    ))
}

/// The table of an execution's task plan executions.
fn plans_table(locale: &Locale, plans: &[TaskPlanExecution]) -> Html {
    let columns = [
        Column::text("plan", tr(locale, Msg::ColumnPlan)),
        Column::text("number", tr(locale, Msg::ColumnExecutionNumber)),
        Column::text("status", tr(locale, Msg::ColumnStatus)),
        Column::text("started-by", tr(locale, Msg::ColumnStartedBy)),
        Column::text("start", tr(locale, Msg::ColumnStart)),
        Column::text("end", tr(locale, Msg::ColumnEnd)),
    ];
    let [_, number, status, started_by, start, end] = &columns;
    let caption = tr(locale, Msg::PlanExecutions);
    let rows = plans.iter().map(|plan| {
        Html::raw(format!(
            "<tr>{}{}{}{}{}{}</tr>",
            title_cell(
                None,
                None,
                Html::text(&plan.plan_id),
                Some(Html::text(&plan.uid))
            ),
            cell(number, Html::text(plan.execution_number.to_string())),
            cell(status, state(mark(&plan.status), plan.status.clone(), None)),
            cell(started_by, optional(locale, plan.started_by.as_deref())),
            cell(start, optional(locale, plan.start_time.as_deref())),
            cell(end, optional(locale, plan.end_time.as_deref())),
        ))
    });
    let body = if plans.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoPlanExecutions)))
    } else {
        Body::Rows(Html::join(rows))
    };
    data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide))
}

/// The word of an item's kind.
fn kind(locale: &Locale, kind: ItemKind) -> String {
    tr(
        locale,
        match kind {
            ItemKind::TaskExecution => Msg::KindTask,
            ItemKind::GroupExecution => Msg::KindGroup,
        },
    )
}

/// The table of an execution's item executions.
fn items_table(locale: &Locale, items: &[ItemExecution]) -> Html {
    let columns = [
        Column::text("item", tr(locale, Msg::ColumnItem)),
        Column::text("kind", tr(locale, Msg::ColumnKind)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("number", tr(locale, Msg::ColumnExecutionNumber)),
        Column::text("iteration", tr(locale, Msg::ColumnIteration)),
        Column::text("priority", tr(locale, Msg::ColumnPriority)),
        Column::text("branch", tr(locale, Msg::ColumnChosenBranch)),
        Column::text("added", tr(locale, Msg::ColumnAddedItems)),
        Column::text("times", tr(locale, Msg::ColumnTimes)),
        Column::text("links", tr(locale, Msg::ColumnLinks)),
    ];
    let caption = tr(locale, Msg::ItemExecutions);
    let rows = items.iter().map(|item| item_row(locale, &columns, item));
    let body = if items.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoItemExecutions)))
    } else {
        Body::Rows(Html::join(rows))
    };
    data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide))
}

/// The row of one item execution.
fn item_row(locale: &Locale, columns: &[Column; 10], item: &ItemExecution) -> Html {
    let [
        _,
        kind_column,
        state_column,
        number,
        iteration,
        priority,
        branch,
        added,
        time_column,
        link_column,
    ] = columns;
    let sub_lines = |pairs: Vec<(Msg, Option<&str>)>| {
        let words: Vec<String> = pairs
            .into_iter()
            .filter_map(|(msg, value)| {
                value.map(|value| tr_with(locale, msg, &[("value", value.to_owned().into())]))
            })
            .collect();
        if words.is_empty() {
            optional(locale, None)
        } else {
            Html::join(words.iter().map(|line| {
                Html::raw(format!(
                    "<span class=\"fui-row-sub\">{}</span>",
                    Html::text(line)
                ))
            }))
        }
    };
    let time_lines = sub_lines(vec![
        (Msg::TimeAvailable, item.available_time.as_deref()),
        (Msg::TimeEarliestStart, item.earliest_start.as_deref()),
        (Msg::TimeDue, item.due_time.as_deref()),
        (Msg::TimeStarted, item.start_time.as_deref()),
        (Msg::TimeEnded, item.end_time.as_deref()),
    ]);
    let link_lines = sub_lines(vec![
        (Msg::LinkPlanExecution, Some(item.plan_execution.as_str())),
        (Msg::LinkParent, item.parent.as_deref()),
        (Msg::LinkRetryOf, item.retry_of.as_deref()),
        (Msg::LinkStartedExecution, item.started_execution.as_deref()),
    ]);
    let priority_words = item
        .priority
        .as_ref()
        .map(|code| format!("{}::{}", code.terminology, code.code));
    let added_words = (!item.added_items.is_empty()).then(|| item.added_items.join(", "));
    Html::raw(format!(
        "<tr>{}{}{}{}{}{}{}{}{}{}</tr>",
        title_cell(
            None,
            None,
            Html::text(&item.item_id),
            Some(Html::text(&item.uid))
        ),
        cell(kind_column, Html::text(kind(locale, item.kind))),
        cell(
            state_column,
            state(mark(&item.state), item.state.clone(), None)
        ),
        cell(number, Html::text(item.execution_number.to_string())),
        cell(
            iteration,
            optional(locale, item.iteration.map(|n| n.to_string()).as_deref())
        ),
        cell(priority, optional(locale, priority_words.as_deref())),
        cell(branch, optional(locale, item.chosen_branch.as_deref())),
        cell(added, optional(locale, added_words.as_deref())),
        cell(time_column, time_lines),
        cell(link_column, link_lines),
    ))
}

/// `GET` and `POST /instances/{uid}/history`: the page and the size the
/// pager names, the first page of the execution's events when none.
pub async fn history(
    visit: Visit,
    Path(uid): Path<String>,
    Submitted(asked): Submitted<Paged>,
) -> Response {
    let (visit, uid) = (&visit, uid.as_str());
    let locale = visit.locale();
    let (paging, offset) = asked.window();
    let events = match visit
        .state()
        .ferrotask()
        .history(&visit.token, uid, offset, paging.size)
        .await
    {
        Ok(page) => page.events,
        Err(error) => return refused(visit, &error),
    };
    let columns = [
        Column::text("sequence", tr(locale, Msg::ColumnSequence)),
        Column::text("class", tr(locale, Msg::ColumnClass)),
        Column::text("verb", tr(locale, Msg::ColumnVerb)),
        Column::text("time", tr(locale, Msg::ColumnTime)),
        Column::text("target", tr(locale, Msg::ColumnTarget)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("source", tr(locale, Msg::ColumnSource)),
    ];
    let caption = tr(locale, Msg::History);
    let body = if events.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoEvents)))
    } else {
        Body::Rows(Html::join(
            events
                .iter()
                .map(|event| event_row(locale, &columns, event)),
        ))
    };
    let pager = offset_pager(
        locale,
        (paging, events.len()),
        (Msg::HistoryPager, Msg::NounEvents),
        ("history", &crate::paths::history(uid)),
        &[],
    );
    let heading = page_heading(
        locale,
        Header {
            title: caption.clone().into(),
            subtitle: Some(uid.to_owned().into()),
            crumbs: vec![
                Crumb::new(tr(locale, Msg::Instances), INSTANCES),
                Crumb::new(uid, instance(uid)),
            ],
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let content = stack_at(
        Gap::Loose,
        heading
            .then(data_table(
                DataTable::new(&caption, &columns, body).with_shape(Shape::Wide),
            ))
            .then(pager),
    );
    framed_page(visit, Drawn::new(caption, content))
}

/// The word of an event's class, the draft's class name.
const fn class_name(class: EventClass) -> &'static str {
    match class {
        EventClass::RecordEvent => "RECORD_EVENT",
        EventClass::TaskTransitionEvent => "TASK_TRANSITION_EVENT",
        EventClass::AllocationEvent => "ALLOCATION_EVENT",
        EventClass::DispatchEvent => "DISPATCH_EVENT",
        EventClass::DecisionEvent => "DECISION_EVENT",
        EventClass::OccurrenceEvent => "OCCURRENCE_EVENT",
    }
}

/// The row of one history event; an erased subject's event shows its
/// sequence and class and says it was erased.
fn event_row(locale: &Locale, columns: &[Column; 7], event: &HistoryEvent) -> Html {
    let [_, class, verb, time, target, state_column, source] = columns;
    let verb_words = if event.erased {
        Html::text(tr(locale, Msg::EventErased))
    } else {
        optional(locale, event.verb.as_deref())
    };
    Html::raw(format!(
        "<tr>{}{}{}{}{}{}{}</tr>",
        title_cell(None, None, Html::text(event.sequence.to_string()), None),
        cell(class, Html::text(class_name(event.class))),
        cell(verb, verb_words),
        cell(time, optional(locale, event.time.as_deref())),
        cell(target, optional(locale, event.target.as_deref())),
        cell(state_column, optional(locale, event.state.as_deref())),
        cell(source, optional(locale, event.source.as_deref())),
    ))
}
