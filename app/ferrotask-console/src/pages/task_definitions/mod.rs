// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task definition library of the definitions area
//! (`docs/architecture.md` section 12).
//!
//! The library lists the loaded `TASK_DEFINITION`s the person's grant
//! covers, read by `list_definitions` with `class=TASK_DEFINITION`, and
//! finds among them by identifier or author. A definition's page draws its
//! role, instructions, inputs and what it records from the PROC 2.0.0
//! draft's class model, and the work plans that use it, read by
//! `list_definitions` with `dependency` (section 11.1). A loaded version
//! never changes (PROC 2.0.0 draft, "Versioning"), so the page is read-only
//! and "Edit as a new version" opens the authoring form of the next
//! development version. The pages read no instance and no patient's data,
//! so no view writes an access record (section 11.5). No specification
//! governs the pages: our own design.

pub mod library;

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::query::SIZE_KEY;
use ferrohealth_ui::table::filter::{Find, find_form};
use ferrohealth_ui::table::model::{Paging, StateSource, Window};
use ferrohealth_ui::table::pager::{Listing, PostTo, post_pager};
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::action_menu::{Act, Action, Item, Menu};
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{Crumb, Header, card, definitions, or_none, page_heading};
use ferrotask_operator_api::artefact::Artefact;
use ferrotask_operator_api::lifecycle::LifecycleState;
use http::StatusCode;

use crate::app::{Drawn, framed_page};
use crate::authoring::Authored;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::artefacts::approval_state;
use crate::pages::lifecycle::{tagged_state, words};
use crate::pages::{Submitted, not_found, refused};
use crate::paths::TASK_DEFINITIONS;
use crate::server::visit::Visit;
use library::{Facts, Read, found, read};

/// The `list_definitions` filter of the library's rows.
// NOTE: PROC 2.0.0 draft, "Definition operations", `list_definitions`: `class` narrows the
// listing to one definition class.
const TASK_DEFINITION_CLASS: [(&str, &str); 1] = [("class", "TASK_DEFINITION")];

/// The name of the find field, which the pager carries.
const FIND: &str = "q";

/// What the find field and the pager post: the words, the page and the rows
/// a page shows.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Finding {
    /// The words found by.
    q: Option<String>,
    /// The page asked for.
    page: Option<String>,
    /// The rows a page shows.
    size: Option<String>,
}

/// `GET` and `POST /task-definitions`: the page of the task definitions
/// the find keeps, in the order of their identifiers.
pub async fn list(visit: Visit, Submitted(asked): Submitted<Finding>) -> Response {
    let locale = visit.locale();
    let listed = match visit
        .state()
        .ferrotask()
        .every_artefact(&visit.token, &TASK_DEFINITION_CLASS)
        .await
    {
        Ok(listed) => listed,
        Err(error) => return refused(&visit, &error),
    };
    let words = asked.q.as_deref().unwrap_or_default().trim().to_owned();
    let kept = found(&listed, &words);
    let paging = Paging::read(asked.page.as_deref(), asked.size.as_deref());
    let window = Window::over(u32::try_from(kept.len()).unwrap_or(u32::MAX), paging);
    let columns = columns(locale);
    let caption = tr(locale, Msg::TaskDefinitions);
    let body = if kept.is_empty() {
        let empty = if words.is_empty() {
            Msg::NoTaskDefinitions
        } else {
            Msg::NoTaskDefinitionMatches
        };
        Body::Empty(Html::text(tr(locale, empty)))
    } else {
        Body::Rows(Html::join(window.slice(&kept).iter().map(|artefact| {
            row(
                locale,
                &columns,
                artefact,
                &crate::paths::task_definition(&artefact.declared_id),
            )
        })))
    };
    let heading = page_heading(
        locale,
        Header {
            title: caption.clone().into(),
            subtitle: Some(tr(locale, Msg::TaskDefinitionsLead).into()),
            ..Header::default()
        },
        ActionGroup::primary(Action::new(
            Some(Glyph::FILE_PLUS),
            tr(locale, Msg::AuthoringNewTaskDefinition),
            Act::Link(crate::paths::authoring(Authored::TaskDefinition.segment())),
        )),
    );
    let size = [(String::from(SIZE_KEY), window.size.to_string())];
    let find = find_form(
        Find {
            id: "task-definitions-find",
            name: FIND,
            label: &tr(locale, Msg::TaskDefinitionsFind),
            value: &words,
            source: StateSource::Session,
            action: Some(TASK_DEFINITIONS),
            fields: &size,
        },
        Html::empty(),
    );
    let table = data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide));
    let carried = [(String::from(FIND), words.clone())];
    // NOTE: FerroUI `design/COMPONENTS.md`, T1 List page: the pager shows only when there
    // are more rows than one page holds.
    let pager = if window.pages > 1 {
        post_pager(
            locale,
            Listing::new(tr(locale, Msg::TaskDefinitionsPager)),
            window,
            PostTo {
                id: "task-definitions",
                action: TASK_DEFINITIONS,
                fields: &carried,
            },
        )
    } else {
        Html::empty()
    };
    let content = stack_at(Gap::Loose, heading.then(find).then(table).then(pager));
    framed_page(&visit, Drawn::new(caption, content))
}

/// The columns of a listing of definitions: the identifier, the version,
/// the approval state and the authors.
fn columns(locale: &Locale) -> [Column; 4] {
    [
        Column::text("definition", tr(locale, Msg::ColumnDeclaredId)),
        Column::text("version", tr(locale, Msg::ColumnVersionLabel)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("authors", tr(locale, Msg::ColumnAuthors)),
    ]
}

/// The row of the definition `artefact`, its identifier leading to `href`.
fn row(locale: &Locale, columns: &[Column; 4], artefact: &Artefact, href: &str) -> Html {
    let [_, version, approval, authors] = columns;
    Html::raw(format!(
        "<tr>{}{}{}{}</tr>",
        title_cell(None, Some(href), Html::text(&artefact.declared_id), None),
        cell(version, Html::text(&artefact.version_label)),
        cell(approval, approval_state(locale, artefact.approval_state)),
        cell(authors, or_none(locale, artefact.authors.join(", "))),
    ))
}

/// The mark of a lifecycle state beside a definition's title.
const fn lifecycle_mark(lifecycle: LifecycleState) -> Mark {
    match lifecycle {
        LifecycleState::Published => Mark::Ok,
        LifecycleState::Development | LifecycleState::ReleaseCandidate => Mark::Neutral,
        LifecycleState::Deprecated => Mark::Off,
        LifecycleState::Rejected => Mark::Bad,
    }
}

/// `GET /task-definitions/{id}`: one task definition with its role,
/// instructions, inputs, what it records and the plans that use it.
pub async fn definition(visit: Visit, Path(id): Path<String>) -> Response {
    let locale = visit.locale();
    let client = visit.state().ferrotask();
    let tagged = match client.tagged_definition(&visit.token, &id).await {
        Ok(tagged) => tagged,
        Err(error) => return refused(&visit, &error),
    };
    let users = match client
        .every_artefact(&visit.token, &[("dependency", id.as_str())])
        .await
    {
        Ok(users) => users,
        Err(error) => return refused(&visit, &error),
    };
    let lifecycle = tagged.tag.as_deref().and_then(tagged_state);
    let (facts, status) = match read(tagged.described.definition.get()) {
        Read::Task(facts) => (Some(facts), StatusCode::OK),
        Read::OtherClass => return not_found(Ok(visit)).await,
        Read::Refused => (None, StatusCode::BAD_GATEWAY),
    };
    let title = facts
        .as_ref()
        .map_or_else(|| id.clone(), |facts| facts.name.clone());
    let heading = page_heading(
        locale,
        Header {
            title: title.clone().into(),
            subtitle: Some(id.clone().into()),
            crumbs: vec![Crumb::new(
                tr(locale, Msg::TaskDefinitions),
                TASK_DEFINITIONS,
            )],
            badge: lifecycle.map(|lifecycle| {
                state(
                    lifecycle_mark(lifecycle),
                    tr(locale, words(lifecycle)),
                    None,
                )
            }),
            ..Header::default()
        },
        ActionGroup::primary(Action::new(
            Some(Glyph::PENCIL),
            tr(locale, Msg::AuthoringEditVersion),
            Act::Link(crate::paths::artefact_edit(&id)),
        ))
        .more(Menu::new(
            "task-definition-more",
            tr(locale, Msg::TaskDefinitionMore),
            vec![Item::new(Action::new(
                Some(Glyph::SHIELD_CHECK),
                tr(locale, Msg::TaskDefinitionOpenArtefact),
                Act::Link(crate::paths::artefact(&id)),
            ))],
        )),
    );
    // NOTE: PROC 2.0.0 draft, "Versioning": a loaded definition is never changed in place,
    // so a published version says it is read-only and changes as a new version.
    let read_only = if lifecycle == Some(LifecycleState::Published) {
        notice_text(
            Tone::Info,
            Announce::Status,
            tr(locale, Msg::TaskDefinitionPublished),
        )
    } else {
        Html::empty()
    };
    let parts = facts.map_or_else(
        || {
            notice_text(
                Tone::Bad,
                Announce::Alert,
                tr(locale, Msg::TaskDefinitionUnread),
            )
        },
        |facts| parts(locale, &facts),
    );
    let content = stack_at(
        Gap::Loose,
        heading
            .then(read_only)
            .then(parts)
            .then(users_table(locale, &users)),
    );
    framed_page(&visit, Drawn::new(title, content).with_status(status))
}

/// The overview, inputs and records of a task definition.
fn parts(locale: &Locale, facts: &Facts) -> Html {
    let text = |value: &Option<String>| or_none(locale, value.clone().unwrap_or_default());
    let overview = card(
        tr(locale, Msg::TaskDefinitionOverview),
        definitions(vec![
            (
                tr(locale, Msg::TaskDefinitionKind),
                Html::text(&facts.task_kind),
            ),
            (
                tr(locale, Msg::TaskDefinitionRole),
                or_none(locale, facts.roles.join(", ")),
            ),
            (
                tr(locale, Msg::TaskDefinitionInstructions),
                text(&facts.instructions),
            ),
            (
                tr(locale, Msg::TaskDefinitionDuration),
                text(&facts.duration),
            ),
        ]),
    );
    let records = &facts.records;
    let recorded = if records.is_empty() {
        Html::text(tr(locale, Msg::TaskDefinitionRecordsNothing))
    } else {
        definitions(vec![
            (tr(locale, Msg::TaskDefinitionEntry), text(&records.entry)),
            (
                tr(locale, Msg::TaskDefinitionTransition),
                text(&records.transition),
            ),
            (
                tr(locale, Msg::TaskDefinitionCapture),
                text(&records.capture),
            ),
            (
                tr(locale, Msg::TaskDefinitionDisplay),
                text(&records.display),
            ),
        ])
    };
    overview
        .then(inputs_table(locale, facts))
        .then(card(tr(locale, Msg::TaskDefinitionRecords), recorded))
}

/// The parameters of a task definition.
fn inputs_table(locale: &Locale, facts: &Facts) -> Html {
    let columns = [
        Column::text("input", tr(locale, Msg::ColumnInput)),
        Column::text("type", tr(locale, Msg::ColumnType)),
        Column::text("required", tr(locale, Msg::ColumnRequired)),
        Column::text("description", tr(locale, Msg::ColumnDescription)),
    ];
    let [_, kind, required, description] = &columns;
    let body = if facts.inputs.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::TaskDefinitionNoInputs)))
    } else {
        Body::Rows(Html::join(facts.inputs.iter().map(|input| {
            let need = if input.required {
                Msg::InputRequired
            } else {
                Msg::InputOptional
            };
            Html::raw(format!(
                "<tr>{}{}{}{}</tr>",
                title_cell(None, None, Html::text(&input.name), None),
                cell(kind, Html::text(&input.kind)),
                cell(required, Html::text(tr(locale, need))),
                cell(
                    description,
                    or_none(locale, input.description.clone().unwrap_or_default())
                ),
            ))
        })))
    };
    let caption = tr(locale, Msg::TaskDefinitionInputs);
    let table = data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide));
    card(caption, table)
}

/// The work plans whose dependencies name the definition.
fn users_table(locale: &Locale, users: &[Artefact]) -> Html {
    let columns = columns(locale);
    let body = if users.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::TaskDefinitionNoUsers)))
    } else {
        Body::Rows(Html::join(users.iter().map(|user| {
            row(
                locale,
                &columns,
                user,
                &crate::paths::artefact(&user.declared_id),
            )
        })))
    };
    let caption = tr(locale, Msg::TaskDefinitionUsers);
    let table = data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide));
    card(caption, table)
}
