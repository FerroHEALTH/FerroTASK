// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One execution's page: the banner of what is overdue or failed, the run
//! graph, the first events of its history and its records, collapsed
//! (`docs/architecture.md` section 12).
//!
//! The records are the plan, item, proposal and hold records with the
//! attributes section 12 keeps. A proposal and a hold are shown by the
//! record they apply to, never by their own uid.

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::state::state;
use ferrohealth_ui::view::surface::{
    Container, Crumb, Header, card, card_action, definitions, disclosure, page_heading,
    titled_panel,
};
use ferrotask_operator_api::execution::{
    Hold, ItemExecution, ItemKind, Proposal, TaskPlanExecution, WorkPlanExecution,
};

use crate::app::{Drawn, framed_page};
use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};
use crate::pages::refused;
use crate::paths::{INSTANCES, instance};
use crate::server::visit::Visit;

use super::history::history_table;
use super::{mark, optional, title_link};

/// The events of the history the page shows before its link to the whole.
const HISTORY_PREVIEW: u32 = 10;

/// `GET /instances/{uid}`: one execution with what needs attention, its
/// run graph, its first events and its records.
pub async fn execution(visit: Visit, Path(uid): Path<String>) -> Response {
    let locale = visit.locale();
    let client = visit.state().ferrotask();
    let execution = match client.execution(&visit.token, &uid).await {
        Ok(execution) => execution,
        Err(error) => return refused(&visit, &error),
    };
    let now = jiff::Timestamp::now();
    let heading = page_heading(
        locale,
        Header {
            title: execution.uid.clone().into(),
            subtitle: Some(
                tr_with(
                    locale,
                    Msg::ExecutionLead,
                    &[("definition", execution.definition.clone().into())],
                )
                .into(),
            ),
            crumbs: vec![Crumb::new(tr(locale, Msg::Instances), INSTANCES)],
            mono: true,
            badge: Some(state(
                mark(&execution.status),
                execution.status.clone(),
                None,
            )),
            ..Header::default()
        },
        ActionGroup::default(),
    );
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
            now,
        }),
    );
    let events = client
        .history(&visit.token, &execution.uid, 0, HISTORY_PREVIEW)
        .await;
    let history = titled_panel(
        tr(locale, Msg::History),
        card_action(
            crate::paths::history(&execution.uid),
            tr(locale, Msg::ShowHistory),
        ),
        match events {
            Ok(page) => history_table(locale, &page.events),
            Err(_refused) => Container::PanelBody.wrap(notice_text(
                Tone::Warn,
                Announce::Status,
                tr(locale, Msg::HistoryRefused),
            )),
        },
    );
    let content = stack_at(
        Gap::Loose,
        heading
            .then(super::attention::banner(locale, &execution, now))
            .then(graph)
            .then(history)
            .then(records(locale, &execution)),
    );
    framed_page(&visit, Drawn::new(execution.uid.clone(), content))
}

/// The execution's records under one disclosure, collapsed: its own
/// record, then its plan, item, proposal and hold records.
fn records(locale: &Locale, execution: &WorkPlanExecution) -> Html {
    disclosure(
        tr(locale, Msg::ExecutionRecords),
        stack_at(
            Gap::Loose,
            card(tr(locale, Msg::ExecutionRecord), facts(locale, execution))
                .then(plans_table(locale, &execution.plans))
                .then(items_table(locale, &execution.items))
                .then(proposals_table(locale, &execution.proposals))
                .then(holds_table(locale, &execution.holds)),
        ),
    )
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

/// `rows` as the body of a table, or the words `empty` when there are none.
fn body_of(locale: &Locale, rows: Vec<Html>, empty: Msg) -> Body {
    if rows.is_empty() {
        Body::Empty(Html::text(tr(locale, empty)))
    } else {
        Body::Rows(Html::join(rows))
    }
}

/// A wide table titled `title` over `columns` holding `body`, in a panel.
fn records_panel(title: String, columns: &[Column], body: Body) -> Html {
    let table = data_table(DataTable::new(&title, columns, body).with_shape(Shape::Wide));
    titled_panel(title, Html::empty(), table)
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
    let rows = plans
        .iter()
        .map(|plan| {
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
        })
        .collect();
    records_panel(
        tr(locale, Msg::PlanExecutions),
        &columns,
        body_of(locale, rows, Msg::NoPlanExecutions),
    )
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
    let rows = items
        .iter()
        .map(|item| item_row(locale, &columns, item))
        .collect();
    records_panel(
        tr(locale, Msg::ItemExecutions),
        &columns,
        body_of(locale, rows, Msg::NoItemExecutions),
    )
}

/// The lines of `pairs` whose value is present, each the message with its
/// value, or the muted none when there is none.
fn sub_lines(locale: &Locale, pairs: Vec<(Msg, Option<&str>)>) -> Html {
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
    let time_lines = sub_lines(
        locale,
        vec![
            (Msg::TimeAvailable, item.available_time.as_deref()),
            (Msg::TimeEarliestStart, item.earliest_start.as_deref()),
            (Msg::TimeDue, item.due_time.as_deref()),
            (Msg::TimeStarted, item.start_time.as_deref()),
            (Msg::TimeEnded, item.end_time.as_deref()),
        ],
    );
    let link_lines = sub_lines(
        locale,
        vec![
            (Msg::LinkPlanExecution, Some(item.plan_execution.as_str())),
            (Msg::LinkParent, item.parent.as_deref()),
            (Msg::LinkRetryOf, item.retry_of.as_deref()),
            (Msg::LinkStartedExecution, item.started_execution.as_deref()),
        ],
    );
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

/// The table of an execution's proposals, each by the record it applies
/// to, with its `kind`, `transition`, `state` and times.
// NOTE: PROC 2.0.0 draft, "PROPOSAL class": its `source`, `branch_id`, `priority`,
// `arguments`, `basis`, `results` and `decided_by` carry what the patient data gave.
fn proposals_table(locale: &Locale, proposals: &[Proposal]) -> Html {
    let columns = [
        Column::text("target", tr(locale, Msg::ColumnTarget)),
        Column::text("kind", tr(locale, Msg::ColumnKind)),
        Column::text("transition", tr(locale, Msg::ColumnTransition)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("times", tr(locale, Msg::ColumnTimes)),
    ];
    let [_, kind_column, transition, state_column, times] = &columns;
    let rows = proposals
        .iter()
        .map(|proposal| {
            Html::raw(format!(
                "<tr>{}{}{}{}{}</tr>",
                title_cell(None, None, Html::text(&proposal.target), None),
                cell(kind_column, Html::text(&proposal.kind)),
                cell(transition, optional(locale, proposal.transition.as_deref())),
                cell(
                    state_column,
                    state(mark(&proposal.state), proposal.state.clone(), None)
                ),
                cell(
                    times,
                    sub_lines(
                        locale,
                        vec![
                            (Msg::TimeCreated, Some(proposal.created_time.as_str())),
                            (Msg::TimeDecided, proposal.decided_time.as_deref()),
                        ],
                    )
                ),
            ))
        })
        .collect();
    records_panel(
        tr(locale, Msg::Proposals),
        &columns,
        body_of(locale, rows, Msg::NoProposals),
    )
}

/// The table of an execution's holds, each by the task execution it holds,
/// with its `cause`, `outcome`, `state` and times.
fn holds_table(locale: &Locale, holds: &[Hold]) -> Html {
    let columns = [
        Column::text("task", tr(locale, Msg::ColumnTarget)),
        Column::text("cause", tr(locale, Msg::ColumnCause)),
        Column::text("outcome", tr(locale, Msg::ColumnOutcome)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("times", tr(locale, Msg::ColumnTimes)),
    ];
    let [_, cause, outcome, state_column, times] = &columns;
    let rows = holds
        .iter()
        .map(|hold| {
            Html::raw(format!(
                "<tr>{}{}{}{}{}</tr>",
                title_cell(None, None, Html::text(&hold.task_execution), None),
                cell(cause, Html::text(&hold.cause)),
                cell(outcome, Html::text(&hold.outcome)),
                cell(
                    state_column,
                    state(mark(&hold.state), hold.state.clone(), None)
                ),
                cell(
                    times,
                    sub_lines(
                        locale,
                        vec![
                            (Msg::TimeCreated, Some(hold.created_time.as_str())),
                            (Msg::TimeHoldUntil, hold.hold_until.as_deref()),
                            (Msg::TimeEnded, hold.ended_time.as_deref()),
                        ],
                    )
                ),
            ))
        })
        .collect();
    records_panel(
        tr(locale, Msg::Holds),
        &columns,
        body_of(locale, rows, Msg::NoHolds),
    )
}
