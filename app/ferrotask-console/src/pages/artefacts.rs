// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The artefact pages of the definitions area, `docs/architecture.md`
//! section 12.
//!
//! Each artefact shows its approval state, hash and authors, and one
//! artefact its approvals, grants and load report (sections 10.2 and
//! 10.3), read at their REST addresses with the person's token, whose
//! `plan-` and `module-` grant decides what is listed: an author without
//! the operator role reaches them. They read no instance and no patient's
//! data, and call no operator route, so no view writes an access record
//! (section 11.5).
//!
//! An approval's or a grant's free-text reason is not drawn: a reason is
//! written by a person and may name anything. No specification governs the
//! console's pages: our own design.

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::query::SIZE_KEY;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::action_menu::{Act, Action, Item, Menu};
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::refusal::{Issue, Severity, issue_list};
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{Crumb, Header, card, or_none, page_heading};
use ferrotask_operator_api::artefact::{
    ApprovalRecord, ApprovalState, Artefact, Handled, Handling, LoadReport,
};
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::DefinitionKey;
use http::StatusCode;

use crate::app::{Drawn, framed_page};
use crate::authoring::Authored;
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::{Done, Paged, Submitted, done, offset_pager, refused};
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

/// Returns the action that opens the artefact `id` in its form, to write
/// its next version.
#[must_use]
pub fn edit_version(locale: &Locale, id: &str) -> Action {
    Action::new(
        Some(Glyph::PENCIL),
        tr(locale, Msg::AuthoringEditVersion),
        Act::Link(crate::paths::artefact_edit(id)),
    )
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

/// `GET /definitions/{id}`: one artefact's lifecycle, approval records,
/// load report and, for a work plan, its plan graph.
pub async fn artefact(visit: Visit, Path(id): Path<String>) -> Response {
    draw(&visit, &id, None).await
}

/// A refused change on an artefact's page.
///
/// It holds the status the page is answered with, the codes the server
/// named, the field it names when the console refused it, and what is
/// refused in the console's own words.
#[derive(Debug, Clone)]
pub struct Refusal {
    /// The status the page is answered with.
    pub status: StatusCode,
    /// The `openehr_proc` or `openehr_cds` codes the server named.
    pub codes: Vec<String>,
    /// The form field at fault, when the console refused the change.
    pub field: Option<&'static str>,
    /// What is refused.
    pub words: Msg,
    /// The posted fields the page draws again, by name.
    pub kept: Vec<(&'static str, String)>,
}

impl Refusal {
    /// A change the console refuses before it calls the server: `field`
    /// breaks `words`.
    #[must_use]
    pub const fn field(field: &'static str, words: Msg) -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            codes: Vec::new(),
            field: Some(field),
            words,
            kept: Vec::new(),
        }
    }

    /// The refusal with the posted fields `kept` drawn again.
    #[must_use]
    pub fn keeping(mut self, kept: Vec<(&'static str, String)>) -> Self {
        self.kept = kept;
        self
    }

    /// The value posted as `name`, if the page draws it again.
    #[must_use]
    pub fn kept(&self, name: &str) -> Option<&str> {
        self.kept
            .iter()
            .find(|(kept, _)| *kept == name)
            .map(|(_, value)| value.as_str())
    }

    /// The refusal drawn as a notice and the list of its codes or field.
    fn view(&self, locale: &Locale) -> Html {
        let issues: Vec<Issue> = if self.codes.is_empty() {
            let issue = Issue::new(Severity::Error, tr(locale, Msg::FieldRefused))
                .text(tr(locale, self.words));
            vec![match self.field {
                Some(field) => issue.place(field),
                None => issue,
            }]
        } else {
            self.codes
                .iter()
                .map(|code| Issue::new(Severity::Error, code).text(tr(locale, self.words)))
                .collect()
        };
        notice_text(Tone::Bad, Announce::Alert, tr(locale, Msg::ChangeRefused))
            .then(issue_list(locale, &issues))
    }
}

/// Answers a change on the artefact `id`.
///
/// It answers its flash on the artefact's page when it took, the stale flash when the artefact moved since the page
/// was drawn, the page with the codes of a refusal the state or the
/// content explains and the fields `kept`, and the refusal page otherwise.
pub async fn answer(
    visit: &Visit,
    id: &str,
    result: Result<Done, CallError>,
    words: Msg,
    kept: Vec<(&'static str, String)>,
) -> Response {
    match result {
        Ok(outcome) => done(&crate::paths::artefact(id), outcome),
        Err(CallError::Refused { status, .. }) if status == StatusCode::PRECONDITION_FAILED => {
            done(&crate::paths::artefact(id), Done::Stale)
        }
        Err(CallError::Refused { status, codes, .. })
            if [
                StatusCode::BAD_REQUEST,
                StatusCode::CONFLICT,
                StatusCode::UNPROCESSABLE_ENTITY,
            ]
            .contains(&status) =>
        {
            let refusal = Refusal {
                status,
                codes,
                field: None,
                words,
                kept,
            };
            draw(visit, id, Some(refusal)).await
        }
        Err(error) => refused(visit, &error),
    }
}

/// Draws the page of the artefact `id`, with `refusal` above it when a
/// change on it was refused.
pub async fn draw(visit: &Visit, id: &str, refusal: Option<Refusal>) -> Response {
    let locale = visit.locale();
    let client = visit.state().ferrotask();
    let records = match client.approvals(&visit.token, id).await {
        Ok(records) => records,
        Err(error) => return refused(visit, &error),
    };
    let report = match client.load_report(&visit.token, id).await {
        Ok(report) => report,
        Err(error) => return refused(visit, &error),
    };
    let (read, tag) = match client.tagged_definition(&visit.token, id).await {
        Ok(tagged) => (Ok(tagged.described), tagged.tag),
        Err(error) => (Err(error), None),
    };
    let artefact = read.as_ref().ok().map(|described| &described.artefact);
    let kept = refusal.as_ref();
    let lifecycle = crate::pages::lifecycle::card(locale, id, artefact, tag.as_deref(), kept);
    let approvals = artefact.map_or_else(Html::empty, |artefact| {
        crate::pages::approvals::cards::forms(locale, id, artefact, (&records, &report), kept)
    });
    let graph = if crate::pages::plan_graph::is_work_plan(id) {
        crate::pages::plan_graph::graph_panel(locale, read, Some(&report.moves), None)
    } else {
        Html::empty()
    };
    let heading = page_heading(
        locale,
        Header {
            title: id.to_owned().into(),
            subtitle: Some(tr(locale, Msg::ArtefactLead).into()),
            crumbs: vec![Crumb::new(tr(locale, Msg::Artefacts), ARTEFACTS)],
            ..Header::default()
        },
        ActionGroup::primary(edit_version(locale, id)),
    );
    let refusal_view = refusal
        .as_ref()
        .map_or_else(Html::empty, |refusal| refusal.view(locale));
    let content = stack_at(
        Gap::Loose,
        heading
            .then(refusal_view)
            .then(lifecycle)
            .then(graph)
            .then(records_table(locale, &records))
            .then(approvals)
            .then(report_view(locale, &report)),
    );
    let drawn = Drawn::new(id.to_owned(), content).with_flash(crate::pages::flash(&visit.guest));
    let drawn = match refusal {
        Some(refusal) => drawn.with_status(refusal.status),
        None => drawn,
    };
    framed_page(visit, drawn)
}

/// The approval, grant and withdrawal records, oldest first.
fn records_table(locale: &Locale, records: &[ApprovalRecord]) -> Html {
    let columns = [
        Column::text("record", tr(locale, Msg::ColumnRecord)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("approver", tr(locale, Msg::ColumnApprover)),
        Column::text("role", tr(locale, Msg::ColumnRole)),
        Column::text("covers", tr(locale, Msg::ColumnCovers)),
        Column::text("at", tr(locale, Msg::ColumnTime)),
    ];
    let [_, state_column, approver, role, covers, at] = &columns;
    let rows = records.iter().map(|record| {
        let (words, state_word, who, role_word, covered, when) = match record {
            ApprovalRecord::Approval(approval) => (
                Msg::RecordApproval,
                &approval.state,
                &approval.approver,
                approval.role.clone(),
                approval
                    .action_classes
                    .iter()
                    .map(|(element, class)| format!("{element}: {class}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                &approval.at,
            ),
            ApprovalRecord::Grant(grant) => (
                Msg::RecordGrant,
                &grant.state,
                &grant.approver,
                String::new(),
                grant
                    .outputs
                    .iter()
                    .chain(&grant.tasks)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                &grant.at,
            ),
            ApprovalRecord::Withdrawal(grant) => (
                Msg::RecordWithdrawal,
                &grant.state,
                &grant.approver,
                String::new(),
                grant.withdraws.clone().unwrap_or_default(),
                &grant.at,
            ),
        };
        Html::raw(format!(
            "<tr>{}{}{}{}{}{}</tr>",
            title_cell(None, None, Html::text(tr(locale, words)), None),
            cell(state_column, Html::text(state_word)),
            cell(approver, Html::text(who)),
            cell(role, or_none(locale, role_word)),
            cell(covers, or_none(locale, covered)),
            cell(at, Html::text(when)),
        ))
    });
    let body = if records.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoRecords)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let caption = tr(locale, Msg::ApprovalRecords);
    data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide))
}

/// The words of a handling (section 10.3).
fn handling_name(handling: Handling) -> Msg {
    match handling {
        Handling::Attended => Msg::HandlingAttended,
        Handling::Manual => Msg::HandlingManual,
        Handling::Logistics => Msg::HandlingLogistics,
        Handling::Proposal => Msg::HandlingProposal,
        Handling::Grantable => Msg::HandlingGrantable,
    }
}

/// The load report: every output and dispatch with its handling, the A2b
/// actions a grant may cover, or every element the policy refuses.
fn report_view(locale: &Locale, report: &LoadReport) -> Html {
    if !report.refusals.is_empty() {
        let issues: Vec<Issue> = report
            .refusals
            .iter()
            .map(|refusal| Issue::new(Severity::Error, tr(locale, Msg::FieldRefused)).text(refusal))
            .collect();
        return card(
            tr(locale, Msg::LoadReport),
            notice_text(Tone::Bad, Announce::Status, tr(locale, Msg::LoadRefused))
                .then(issue_list(locale, &issues)),
        );
    }
    let columns = [
        Column::text("path", tr(locale, Msg::ColumnPath)),
        Column::text("element", tr(locale, Msg::ColumnElement)),
        Column::text("class", tr(locale, Msg::ColumnActionClass)),
        Column::text("handling", tr(locale, Msg::ColumnHandling)),
    ];
    let [_, element, class, handling] = &columns;
    let row = |handled: &Handled| {
        Html::raw(format!(
            "<tr>{}{}{}{}</tr>",
            title_cell(None, None, Html::text(&handled.path), None),
            cell(
                element,
                or_none(
                    locale,
                    handled
                        .output
                        .clone()
                        .or_else(|| handled.operation.clone())
                        .unwrap_or_default()
                )
            ),
            cell(
                class,
                or_none(locale, handled.class.clone().unwrap_or_default())
            ),
            cell(
                handling,
                Html::text(tr(locale, handling_name(handled.handling)))
            ),
        ))
    };
    let handled: Vec<&Handled> = report.outputs.iter().chain(&report.dispatches).collect();
    let body = if handled.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoHandled)))
    } else {
        Body::Rows(Html::join(handled.into_iter().map(row)))
    };
    let caption = tr(locale, Msg::LoadReport);
    let a2b = card(
        tr(locale, Msg::GrantableActions),
        or_none(locale, report.a2b.join(", ")),
    );
    data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide)).then(a2b)
}
