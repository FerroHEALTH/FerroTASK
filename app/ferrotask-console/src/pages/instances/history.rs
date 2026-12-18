// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An execution's history.
//!
//! Each event shows its sequence, class, verb, time, target, the state it
//! moved its record to and its `source` kind, never the actor or a payload (`docs/architecture.md` section 12; PROC 2.0.0
//! draft, "History model").

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::surface::{Crumb, Header, page_heading};
use ferrotask_operator_api::history::{EventClass, HistoryEvent};

use crate::app::{Drawn, framed_page};
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::{Paged, Submitted, offset_pager, refused};
use crate::paths::{INSTANCES, instance};
use crate::server::visit::Visit;

use super::optional;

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
    let caption = tr(locale, Msg::History);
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
        heading.then(history_table(locale, &events)).then(pager),
    );
    framed_page(visit, Drawn::new(caption, content))
}

/// The table of the history events `events`, in the order given.
pub(super) fn history_table(locale: &Locale, events: &[HistoryEvent]) -> Html {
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
    data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide))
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
