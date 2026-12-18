// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The running executions, one execution with what needs attention, its
//! run graph, its history and its records, and the whole history
//! (`docs/architecture.md` section 12).
//!
//! An execution is named by its own uid alone. Its records show the
//! attributes section 12 keeps, which are all the operator API serves:
//! never the subject, an EHR id, an owner, a performer, an entry, a
//! decision result or a context value. The listing opens on the executions
//! that need attention, with a tab each for those, the active ones, the
//! ended ones and every one, each counted by the operator API's counts,
//! which name no execution. It posts its page, its size, its sort and the
//! continuations the operator API gave for the pages before, so no position
//! reaches a URL (FerroUI `.claude/rules/console-ui.md` §0). Every read is
//! the operator's own, under `admin-operator.r` and the operator role,
//! which the server checks, and the server writes the access record of
//! section 11.5 for every read of an execution. No specification governs
//! the console's pages: our own design.

mod attention;
pub mod execution;
pub mod history;

use axum::extract::Form;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::query::SIZE_KEY;
use ferrohealth_ui::table::model::{Noun, OpenWindow, Paging};
use ferrohealth_ui::table::pager::{Listing, PostTo, post_open_pager};
use ferrohealth_ui::table::view::{Body, Column, DataTable, cell, data_table, title_cell};
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::form::Field;
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{Container, Header, or_none, page_heading, panel_section};
use ferrohealth_ui::view::tabs::{Tab, binder};
use ferrotask_operator_api::execution::{ExecutionCounts, ExecutionSummary, STATUSES, TERMINAL};
use ferrotask_operator_api::sort::{ExecutionKey, Sort};

use crate::app::{Drawn, framed_page};
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::{catalog, tr, tr_with};
use crate::pages::{Sorted, form, hidden, refused, select_input, submit};
use crate::paths::{INSTANCES, instance};
use crate::server::visit::Visit;

/// A field a listing form posts: its name and its value.
type Posted = (String, String);

/// The separator of the continuations the listing carries.
const TRAIL: char = ' ';

/// What the listing's forms post: the view, the page, the size, the sort,
/// the status filter and the continuations of the pages before.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Listed {
    /// The view shown, by its key.
    view: String,
    /// The page asked for.
    page: Option<String>,
    /// The rows a page shows.
    size: Option<String>,
    /// The key sorted by.
    sort: Option<String>,
    /// The direction of the sort.
    order: Option<String>,
    /// The status filtered by in the view of every execution, empty for
    /// every status.
    status: String,
    /// The continuation of each page after the first, in order.
    trail: String,
}

/// The views of the listing, each a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// The executions that need attention, which the listing opens on.
    Attention,
    /// The executions in `active`.
    Active,
    /// The executions in a terminal status.
    Ended,
    /// Every execution, filtered by one status when one is chosen.
    Every,
}

impl View {
    /// The views in the order of their tabs.
    const ALL: [Self; 4] = [Self::Attention, Self::Active, Self::Ended, Self::Every];

    /// The key that names the view in a link and a post.
    const fn key(self) -> &'static str {
        match self {
            Self::Attention => "attention",
            Self::Active => "active",
            Self::Ended => "ended",
            Self::Every => "all",
        }
    }

    /// The view the key `key` names; with no known key, the view of every
    /// execution when a status is chosen, since only that view filters by
    /// one, and otherwise the executions that need attention.
    fn read(key: &str, status: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|view| view.key() == key)
            .unwrap_or(if status.is_some() {
                Self::Every
            } else {
                Self::Attention
            })
    }

    /// The statuses the view asks the operator API for and whether it asks
    /// only for those that need attention, the view of every execution
    /// taking the chosen `status`.
    // NOTE: PROC 2.0.0 draft, "EXECUTION_STATUS enumeration": an ended execution is one in a
    // terminal status.
    fn filter(self, status: Option<&'static str>) -> (Vec<&'static str>, bool) {
        match self {
            Self::Attention => (Vec::new(), true),
            Self::Active => (vec!["active"], false),
            Self::Ended => (TERMINAL.to_vec(), false),
            Self::Every => (status.into_iter().collect(), false),
        }
    }

    /// The words of the view's tab.
    const fn label(self) -> Msg {
        match self {
            Self::Attention => Msg::ViewAttention,
            Self::Active => Msg::ViewActive,
            Self::Ended => Msg::ViewEnded,
            Self::Every => Msg::ViewEvery,
        }
    }

    /// What the view says when it holds no execution.
    const fn empty(self) -> Msg {
        match self {
            Self::Attention => Msg::NoAttention,
            Self::Active => Msg::NoActive,
            Self::Ended => Msg::NoEnded,
            Self::Every => Msg::NoExecutions,
        }
    }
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

/// Reads the page `paging` asks for of the executions `filter` names in
/// the order `sort` names, with the trail that carries its continuation to
/// the next page; a page past the trail is empty.
async fn fetch(
    visit: &Visit,
    (paging, sort): (Paging, Sort<ExecutionKey>),
    filter: (&[&str], bool),
    trail: &str,
) -> Result<(Vec<ExecutionSummary>, Vec<String>), CallError> {
    let (continuation, mut trail) = continuation_of(paging, trail);
    if paging.page > 1 && continuation.is_none() {
        return Ok((Vec::new(), trail));
    }
    let page = visit
        .state()
        .ferrotask()
        .executions(
            &visit.token,
            filter,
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

/// `GET /` and `POST /`: the listing's view, page, size, sort and status.
///
/// A tab, the pager, a sortable header or the filter form names them; with
/// none it is the first page of the executions that need attention, oldest
/// first.
pub async fn list(visit: Visit, Form(listed): Form<Listed>) -> Response {
    let visit = &visit;
    let locale = visit.locale();
    let paging = Paging::read(listed.page.as_deref(), listed.size.as_deref());
    let sorted = Sorted::<ExecutionKey>::posted(listed.sort.as_deref(), listed.order.as_deref());
    let status = STATUSES
        .iter()
        .find(|status| **status == listed.status)
        .copied();
    let view = View::read(&listed.view, status);
    let status = status.filter(|_| view == View::Every);
    let counts = match visit
        .state()
        .ferrotask()
        .execution_counts(&visit.token)
        .await
    {
        Ok(counts) => counts,
        Err(error) => return refused(visit, &error),
    };
    let tabs = match tabs(locale, &counts) {
        Ok(tabs) => tabs,
        Err(error) => return refused(visit, &error),
    };
    let (statuses, attention) = view.filter(status);
    let (page, trail) = match fetch(
        visit,
        (paging, sorted.asked),
        (&statuses, attention),
        &listed.trail,
    )
    .await
    {
        Ok(fetched) => fetched,
        Err(error) => return refused(visit, &error),
    };
    let filtered = [
        (String::from("view"), String::from(view.key())),
        (
            String::from("status"),
            String::from(status.unwrap_or_default()),
        ),
        (String::from(SIZE_KEY), paging.size.to_string()),
    ];
    let mut fields = filtered.to_vec();
    fields.extend(sorted.fields.iter().cloned());
    fields.push((String::from("trail"), trail.join(&TRAIL.to_string())));
    let drawn = table(locale, view, (&page, paging), (&filtered, &fields), &sorted);
    let heading = page_heading(
        locale,
        Header {
            title: tr(locale, Msg::Instances).into(),
            subtitle: Some(tr(locale, Msg::InstancesLead).into()),
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let lead = lead(locale, view, status, (&sorted, &counts));
    let panel = Container::PanelSections.wrap(
        lead.map_or_else(Html::empty, |lead| panel_section(locale, None, lead))
            .then(panel_section(locale, None, drawn)),
    );
    let content = stack_at(
        Gap::Loose,
        heading.then(binder(
            locale,
            tr(locale, Msg::InstancesViews),
            tabs,
            view.key(),
            panel,
        )),
    );
    framed_page(
        visit,
        Drawn::new(tr(locale, Msg::Instances), content)
            .with_flash(crate::pages::flash(&visit.guest)),
    )
}

/// The table of the executions `page` of `view` with its pager, its
/// sortable headers carrying `filtered` and its pager `fields`.
fn table(
    locale: &Locale,
    view: View,
    (page, paging): (&[ExecutionSummary], Paging),
    (filtered, fields): (&[Posted], &[Posted]),
    sorted: &Sorted<ExecutionKey>,
) -> Html {
    let columns = [
        Column::text("uid", tr(locale, Msg::ColumnExecution)),
        Column::text("definition", tr(locale, Msg::ColumnDefinition)),
        Column::text("status", tr(locale, Msg::ColumnStatus)).sortable(),
        Column::text("created", tr(locale, Msg::ColumnCreated)).sortable(),
    ];
    let caption = tr(locale, view.label());
    let body = if page.is_empty() {
        Body::Empty(Html::text(tr(locale, view.empty())))
    } else {
        Body::Rows(Html::join(
            page.iter().map(|row| summary_row(&columns, row)),
        ))
    };
    let noun = Noun::new(ferrohealth_ui::i18n::Message::new(
        catalog(),
        Msg::NounExecutions.id(),
    ));
    let held = u32::try_from(page.len()).unwrap_or(u32::MAX);
    let pager = post_open_pager(
        locale,
        Listing::new(tr(locale, Msg::InstancesPager)).noun(noun),
        OpenWindow::of(paging, held),
        PostTo {
            id: "instances",
            action: INSTANCES,
            fields,
        },
    );
    data_table(
        DataTable::new(&caption, &columns, body).with_sorting(sorted.sorting(INSTANCES, filtered)),
    )
    .then(pager)
}

/// The part above the table of `view`: the status filter of the view of
/// every execution, and what the ended view counts.
fn lead(
    locale: &Locale,
    view: View,
    status: Option<&str>,
    (sorted, counts): (&Sorted<ExecutionKey>, &ExecutionCounts),
) -> Option<Html> {
    match view {
        View::Every => Some(filter(locale, status, sorted)),
        View::Ended => Some(Container::PanelBody.wrap(Html::text(tr_with(
            locale,
            Msg::EndedCountSince,
            &[("since", counts.ended_since.clone().into())],
        )))),
        View::Attention | View::Active => None,
    }
}

/// The tabs of the views, each but the view of every execution with its
/// count from `counts`.
///
/// # Errors
///
/// [`CallError::Unreadable`] for a count below zero.
fn tabs(locale: &Locale, counts: &ExecutionCounts) -> Result<Vec<Tab>, CallError> {
    let counted = |number: i64, words: Msg| -> Result<(u64, String), CallError> {
        let number = u64::try_from(number).map_err(|_negative| CallError::Unreadable)?;
        let words = tr_with(
            locale,
            words,
            &[
                ("count", number.into()),
                ("since", counts.ended_since.clone().into()),
            ],
        );
        Ok((number, words))
    };
    View::ALL
        .into_iter()
        .map(|view| {
            let tab = Tab::new(
                view.key(),
                format!("{INSTANCES}?view={}", view.key()),
                tr(locale, view.label()),
            );
            let count = match view {
                View::Attention => Some(counted(counts.attention, Msg::CountAttention)?),
                View::Active => Some(counted(counts.active, Msg::CountActive)?),
                View::Ended => Some(counted(counts.ended, Msg::CountEnded)?),
                View::Every => None,
            };
            Ok(match count {
                Some((number, words)) => tab.count(number, words),
                None => tab,
            })
        })
        .collect()
}

/// The status filter of the view of every execution, a form that posts
/// the first page of the status it names in the order `sorted` names.
fn filter(locale: &Locale, status: Option<&str>, sorted: &Sorted<ExecutionKey>) -> Html {
    let options: Vec<(&str, String)> = std::iter::once(("", tr(locale, Msg::EveryStatus)))
        .chain(
            STATUSES
                .iter()
                .map(|status| (*status, (*status).to_owned())),
        )
        .collect();
    let select = select_input("status", "status", &options, status.unwrap_or_default());
    Container::PanelBody.wrap(form(
        INSTANCES,
        Html::join(
            sorted
                .fields
                .iter()
                .map(|(name, value)| hidden(name, value)),
        )
        .then(hidden("view", View::Every.key()))
        .then(Field::new("status", tr(locale, Msg::FilterStatus)).view(select))
        .then(submit(
            Variant::Secondary,
            &tr(locale, Msg::FilterApply),
            None,
        )),
    ))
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

/// A link to `href` showing `words`.
fn title_link(href: &str, words: &str) -> Html {
    Html::raw(format!(
        "<a href=\"{}\">{}</a>",
        Html::text(href),
        Html::text(words)
    ))
}

#[cfg(test)]
mod tests {
    use super::View;
    use ferrotask_operator_api::execution::TERMINAL;

    #[test]
    fn a_known_key_names_its_view() {
        for view in View::ALL {
            assert_eq!(view, View::read(view.key(), None));
            assert_eq!(view, View::read(view.key(), Some("failed")));
        }
    }

    #[test]
    fn with_no_key_the_listing_opens_on_what_needs_attention() {
        assert_eq!(View::Attention, View::read("", None));
        assert_eq!(View::Attention, View::read("synthetic-view", None));
    }

    #[test]
    fn a_status_with_no_key_names_the_view_of_every_execution() {
        assert_eq!(View::Every, View::read("", Some("failed")));
    }

    #[test]
    fn each_view_asks_for_its_own_executions() {
        assert_eq!((Vec::new(), true), View::Attention.filter(Some("failed")));
        assert_eq!((vec!["active"], false), View::Active.filter(None));
        assert_eq!((TERMINAL.to_vec(), false), View::Ended.filter(None));
        assert_eq!((vec!["failed"], false), View::Every.filter(Some("failed")));
        assert_eq!((Vec::new(), false), View::Every.filter(None));
    }
}
