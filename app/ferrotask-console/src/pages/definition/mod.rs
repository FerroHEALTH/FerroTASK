// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The page of one artefact of the definitions area, `docs/architecture.md`
//! section 12: the Next step card, the title row with its More menu, and
//! the tabs Overview, Approvals, Automation and History.
//!
//! The page reads the artefact, its approval records and its load report
//! (sections 10.2 and 10.3) at their REST addresses with the person's
//! token, whose `plan-` and `module-` grant decides what is read: an author
//! without the operator role reaches them. It reads no instance and no
//! patient's data, and calls no operator route, so no view writes an
//! access record (section 11.5). An approval's or a grant's free-text
//! reason is not drawn: a reason is written by a person and may name
//! anything. No specification governs the console's pages: our own design.

pub mod history;
pub mod next_step;
pub mod records;

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::action_menu::{Act, Action};
use ferrohealth_ui::view::form::{ERROR, error_id};
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::refusal::{Issue, Severity, issue_list};
use ferrohealth_ui::view::surface::{
    Container, Crumb, Header, definitions, or_none, page_heading, panel_section,
};
use ferrohealth_ui::view::tabs::{Tab, binder};
use ferrotask_operator_api::artefact::{ApprovalRecord, Artefact, LoadReport};
use http::StatusCode;

use crate::app::{Drawn, framed_page};
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::artefacts::{approval_state, kind_name};
use crate::pages::lifecycle::{tagged_state, words};
use crate::pages::operations::part;
use crate::pages::{Done, done, refused};
use crate::paths::{ARTEFACTS, ArtefactTab, Page, artefact_tab};
use crate::server::visit::Visit;

/// `GET /definitions/{id}` and its tabs: the tab of the artefact's page the
/// route names.
pub async fn page(visit: Visit, Path(id): Path<String>) -> Response {
    let tab = match visit.guest.page {
        Some(Page::ArtefactApprovals) => ArtefactTab::Approvals,
        Some(Page::ArtefactAutomation) => ArtefactTab::Automation,
        Some(Page::ArtefactHistory) => ArtefactTab::History,
        _ => ArtefactTab::Overview,
    };
    draw(&visit, &id, tab, None).await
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

/// Whether `refusal` names the posted field `name`, and the error line the
/// field whose control is `id` draws under it when it does.
#[must_use]
pub fn field_error(
    locale: &Locale,
    refusal: Option<&Refusal>,
    (id, name): (&str, &str),
) -> Option<Html> {
    let refusal = refusal.filter(|refusal| refusal.field == Some(name))?;
    Some(Html::raw(format!(
        "<p id=\"{}\" class=\"{ERROR}\">{}</p>",
        Html::text(error_id(id)),
        Html::text(tr(locale, refusal.words))
    )))
}

/// Answers a change on the artefact `id` posted from its tab `tab`.
///
/// It answers its flash on that tab when it took, the stale flash when the
/// artefact moved since the page was drawn, the tab with the codes of a
/// refusal the state or the content explains and the fields `kept`, and
/// the refusal page otherwise.
pub async fn answer(
    visit: &Visit,
    (id, tab): (&str, ArtefactTab),
    result: Result<Done, CallError>,
    words: Msg,
    kept: Vec<(&'static str, String)>,
) -> Response {
    match result {
        Ok(outcome) => done(&artefact_tab(id, tab), outcome),
        Err(CallError::Refused { status, .. }) if status == StatusCode::PRECONDITION_FAILED => {
            done(&artefact_tab(id, tab), Done::Stale)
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
            draw(visit, id, tab, Some(refusal)).await
        }
        Err(error) => refused(visit, &error),
    }
}

/// What the page of one artefact is drawn from.
struct Read<'a> {
    /// The artefact `id` names.
    id: &'a str,
    /// Its listing, when its definition read.
    artefact: Option<&'a Artefact>,
    /// Its entity tag, when it carried one.
    tag: Option<&'a str>,
    /// Its approval records.
    records: &'a [ApprovalRecord],
    /// Its load report.
    report: &'a LoadReport,
}

/// Draws the tab `tab` of the artefact `id`, with `refusal` above it when a
/// change on it was refused.
pub async fn draw(visit: &Visit, id: &str, tab: ArtefactTab, refusal: Option<Refusal>) -> Response {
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
    let (described, tag) = match client.tagged_definition(&visit.token, id).await {
        Ok(tagged) => (Ok(tagged.described), tagged.tag),
        Err(error) => (Err(error), None),
    };
    let artefact = described
        .as_ref()
        .ok()
        .map(|described| described.artefact.clone());
    let graph = if tab == ArtefactTab::Overview && crate::pages::plan_graph::is_work_plan(id) {
        crate::pages::plan_graph::graph_panel(locale, described, Some(&report.moves), None)
    } else {
        Html::empty()
    };
    let read = Read {
        id,
        artefact: artefact.as_ref(),
        tag: tag.as_deref(),
        records: &records,
        report: &report,
    };
    let kept = refusal.as_ref();
    let (panel, below) = match tab {
        ArtefactTab::Overview => (overview(locale, &read), graph),
        ArtefactTab::Approvals => (records::approvals(locale, &read, kept), Html::empty()),
        ArtefactTab::Automation => (records::automation(locale, &read, kept), Html::empty()),
        ArtefactTab::History => match history::tab(visit, &read).await {
            Ok(history) => (history, Html::empty()),
            Err(error) => return refused(visit, &error),
        },
    };
    let refusal_view = refusal.as_ref().map_or_else(Html::empty, |refusal| {
        panel_section(locale, None, refusal.view(locale))
    });
    let state = read.tag.and_then(tagged_state);
    let retired = read.artefact.is_some_and(next_step::is_retired);
    let (more, dialogs) = crate::pages::lifecycle::more(locale, id, (state, read.tag), retired);
    let actions = ActionGroup::primary(edit_version(locale, id));
    let heading = page_heading(
        locale,
        Header {
            title: id.to_owned().into(),
            subtitle: Some(tr(locale, Msg::ArtefactLead).into()),
            crumbs: vec![Crumb::new(tr(locale, Msg::Artefacts), ARTEFACTS)],
            mono: true,
            badge: state.map(|state| crate::pages::lifecycle::badge(locale, state)),
            ..Header::default()
        },
        match more {
            Some(more) => actions.more(more),
            None => actions,
        },
    );
    let tabs = ArtefactTab::ALL
        .into_iter()
        .map(|each| {
            let href = artefact_tab(id, each);
            Tab::new(tab_key(each), href, tr(locale, tab_words(each)))
        })
        .collect();
    let next = next_step::card(locale, &read, kept);
    let content = stack_at(
        Gap::Loose,
        heading
            .then(next)
            .then(binder(
                locale,
                tr(locale, Msg::ArtefactTabs),
                tabs,
                tab_key(tab),
                Container::PanelSections.wrap(refusal_view.then(panel)),
            ))
            .then(below)
            .then(dialogs),
    );
    let drawn = Drawn::new(id.to_owned(), content).with_flash(crate::pages::flash(&visit.guest));
    let drawn = match refusal {
        Some(refusal) => drawn.with_status(refusal.status),
        None => drawn,
    };
    framed_page(visit, drawn)
}

/// The key a tab is matched by.
const fn tab_key(tab: ArtefactTab) -> &'static str {
    match tab.segment() {
        Some(segment) => segment,
        None => "overview",
    }
}

/// The words of a tab.
const fn tab_words(tab: ArtefactTab) -> Msg {
    match tab {
        ArtefactTab::Overview => Msg::TabOverview,
        ArtefactTab::Approvals => Msg::TabApprovals,
        ArtefactTab::Automation => Msg::TabAutomation,
        ArtefactTab::History => Msg::TabHistory,
    }
}

/// The Overview tab: the artefact's facts.
fn overview(locale: &Locale, read: &Read<'_>) -> Html {
    let Some(artefact) = read.artefact else {
        return panel_section(
            locale,
            None,
            notice_text(
                Tone::Warn,
                Announce::Status,
                tr(locale, Msg::DefinitionUnread),
            ),
        );
    };
    let state = read.tag.and_then(tagged_state).map_or_else(
        || Html::text(tr(locale, Msg::StateUnread)),
        |state| Html::text(tr(locale, words(state))),
    );
    let facts = definitions(vec![
        (
            tr(locale, Msg::ColumnKind),
            Html::text(tr(locale, kind_name(artefact.kind, &artefact.declared_id))),
        ),
        (
            tr(locale, Msg::ColumnVersionLabel),
            Html::text(&artefact.version_label),
        ),
        (tr(locale, Msg::LifecycleTitle), state),
        (
            tr(locale, Msg::ColumnState),
            approval_state(locale, artefact.approval_state),
        ),
        (tr(locale, Msg::Digest), Html::text(&artefact.content_hash)),
        (
            tr(locale, Msg::ColumnAuthors),
            or_none(locale, artefact.authors.join(", ")),
        ),
        (
            tr(locale, Msg::ColumnUploaded),
            Html::text(&artefact.uploaded_at),
        ),
    ]);
    part(locale, tr(locale, Msg::TabOverview), None, facts)
}
