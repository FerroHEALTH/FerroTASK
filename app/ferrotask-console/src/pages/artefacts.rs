// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The listing of the definitions area, `docs/architecture.md` section 12.
//!
//! Each artefact shows its kind, version, approval state, hash and
//! authors, read at the REST address with the person's token, whose
//! `plan-` and `module-` grant decides what is listed: an author without
//! the operator role reaches it. It reads no instance and no patient's
//! data, so no view writes an access record (section 11.5). No
//! specification governs the console's pages: our own design.

use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::query::SIZE_KEY;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::action_menu::{Act, Action, Item, Menu};
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{Header, or_none, page_heading};
use ferrotask_operator_api::artefact::{ApprovalState, Artefact};
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::DefinitionKey;

use crate::app::{Drawn, framed_page};
use crate::authoring::Authored;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::{Paged, Submitted, offset_pager, refused};
use crate::paths::ARTEFACTS;
use crate::server::visit::Visit;

/// The words of an artefact of `kind` declared as `declared_id`: a Task
/// Planning artefact by the class its identifier names.
#[must_use]
pub fn kind_name(kind: ArtefactKind, declared_id: &str) -> Msg {
    // NOTE: PROC 2.0.0 draft, "Definition identifiers": the `class` part of a `DEFINITION_ID` tells a work plan from a task definition.
    match (kind, DefinitionClass::of(declared_id)) {
        (ArtefactKind::Tp, Some(DefinitionClass::WorkPlan)) => Msg::KindPlan,
        (ArtefactKind::Tp, Some(DefinitionClass::TaskDefinition)) => Msg::KindTaskDefinition,
        (ArtefactKind::Tp, None) => Msg::ValueUnread,
        (ArtefactKind::Cds, _) => Msg::KindModule,
    }
}

/// Returns the mark and the words of an approval state.
#[must_use]
pub fn approval_state(locale: &Locale, approval: ApprovalState) -> Html {
    let (mark, words) = match approval {
        ApprovalState::Draft => (Mark::Neutral, Msg::StateDraft),
        ApprovalState::Approved => (Mark::Ok, Msg::StateApproved),
        ApprovalState::Retired => (Mark::Off, Msg::StateRetired),
    };
    state(mark, tr(locale, words), None)
}

/// `GET` and `POST /definitions`: the page of the artefacts the pager
/// names, in the order the sortable headers post.
pub async fn list(visit: Visit, Submitted(asked): Submitted<Paged>) -> Response {
    let locale = visit.locale();
    let (paging, offset) = asked.window();
    let sorted = asked.sorted::<DefinitionKey>();
    let artefacts = match visit
        .state()
        .ferrotask()
        .artefacts(&visit.token, sorted.asked, offset, paging.size, &[])
        .await
    {
        Ok(artefacts) => artefacts,
        Err(error) => return refused(&visit, &error),
    };
    let columns = [
        Column::text("definition", tr(locale, Msg::ColumnDeclaredId)).sortable(),
        Column::text("kind", tr(locale, Msg::ColumnKind)).sortable(),
        Column::text("version", tr(locale, Msg::ColumnVersionLabel)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("hash", tr(locale, Msg::ColumnContentHash)),
        Column::text("authors", tr(locale, Msg::ColumnAuthors)),
        Column::text("uploaded", tr(locale, Msg::ColumnUploaded)).sortable(),
    ];
    let caption = tr(locale, Msg::Artefacts);
    let body = if artefacts.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoArtefacts)))
    } else {
        Body::Rows(Html::join(
            artefacts
                .iter()
                .map(|artefact| artefact_row(locale, &columns, artefact)),
        ))
    };
    let pager = offset_pager(
        locale,
        (paging, artefacts.len()),
        (Msg::ArtefactsPager, Msg::NounArtefacts),
        ("artefacts", ARTEFACTS),
        &sorted.fields,
    );
    let heading = page_heading(
        locale,
        Header {
            title: caption.clone().into(),
            subtitle: Some(tr(locale, Msg::ArtefactsLead).into()),
            ..Header::default()
        },
        new_definitions(locale),
    );
    let size = [(String::from(SIZE_KEY), paging.size.to_string())];
    let table = data_table(
        DataTable::new(&caption, &columns, body)
            .with_shape(Shape::Wide)
            .with_sorting(sorted.sorting(ARTEFACTS, &size)),
    );
    let content = stack_at(Gap::Loose, heading.then(table).then(pager));
    framed_page(
        &visit,
        Drawn::new(caption, content).with_flash(crate::pages::flash(&visit.guest)),
    )
}

/// The actions that open the form of a new definition: a work plan first,
/// the other kinds in its menu.
fn new_definitions(locale: &Locale) -> ActionGroup {
    let link = |form: Authored, words: Msg, glyph: Glyph| {
        Action::new(
            Some(glyph),
            tr(locale, words),
            Act::Link(crate::paths::authoring(form.segment())),
        )
    };
    ActionGroup::primary(link(
        Authored::WorkPlan,
        Msg::AuthoringNewWorkPlan,
        Glyph::FILE_PLUS,
    ))
    .variants(Menu::new(
        "authoring-new",
        tr(locale, Msg::AuthoringNewMenu),
        vec![
            Item::new(link(
                Authored::TaskDefinition,
                Msg::AuthoringNewTaskDefinition,
                Glyph::PLUS,
            )),
            Item::new(link(
                Authored::DecisionModule,
                Msg::AuthoringNewDecisionModule,
                Glyph::PLUS,
            )),
        ],
    ))
}

/// The row of one artefact.
fn artefact_row(locale: &Locale, columns: &[Column; 7], artefact: &Artefact) -> Html {
    let [_, kind, version, approval, hash, authors, uploaded] = columns;
    Html::raw(format!(
        "<tr>{}{}{}{}{}{}{}</tr>",
        title_cell(
            None,
            Some(&crate::paths::artefact(&artefact.declared_id)),
            Html::text(&artefact.declared_id),
            None
        ),
        cell(
            kind,
            Html::text(tr(locale, kind_name(artefact.kind, &artefact.declared_id)))
        ),
        cell(version, Html::text(&artefact.version_label)),
        cell(approval, approval_state(locale, artefact.approval_state)),
        cell(hash, Html::text(&artefact.content_hash)),
        cell(authors, or_none(locale, artefact.authors.join(", "))),
        cell(uploaded, Html::text(&artefact.uploaded_at)),
    ))
}
