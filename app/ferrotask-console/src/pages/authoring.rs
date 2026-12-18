// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The authoring pages of the definitions area (`docs/architecture.md`
//! section 12): a new work plan, task definition or decision module, or a
//! new version of a loaded one, written in FerroUI's tree form.
//!
//! The form posts the whole tree on every press. Add, Remove and the moves
//! change the tree and draw it again with no call. Check sends the
//! definition to the dry run (`POST /definition?dry_run=true`, section
//! 11.1) and draws each refusal on the field or node its JSON Pointer
//! names, else at the top, with its code and the console's words. Save
//! runs the same check and, when it refuses nothing, loads the definition
//! (`POST /definition`) and opens its page. No page draws the server's
//! prose. The forms read no patient's data and call no operator route, so
//! no view writes an access record (section 11.5).

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::surface::{Crumb, Header, page_heading};
use ferrohealth_ui::view::tree_form::pointer::Pointer;
use ferrohealth_ui::view::tree_form::posted::{PostedNode, Submitted};
use ferrohealth_ui::view::tree_form::{Focus, TreeFinding, TreeForm, tree_form};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;

use crate::app::{Drawn, framed_page};
use crate::authoring::authorship::{Authorship, next_version};
use crate::authoring::{Authored, definition, dry_run, iso_639_1, spec, wire};
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::{Done, done, refused, submit};
use crate::paths::ARTEFACTS;
use crate::server::visit::Visit;

/// The name of the hidden field that names the artefact a new version
/// continues.
const SOURCE: &str = "source";

/// The name the console's own buttons post under.
const INTENT: &str = "intent";

/// What one drawing of an authoring form holds.
struct Sheet<'a> {
    /// The form.
    form: Authored,
    /// The tree drawn.
    root: &'a PostedNode,
    /// The artefact a new version continues.
    source: Option<&'a str>,
    /// The findings drawn on their places.
    findings: Vec<TreeFinding>,
    /// The notice above the form.
    notice: Option<(Tone, Msg)>,
    /// The control that takes the focus.
    focus: Option<Focus>,
    /// The status the page is answered with.
    status: StatusCode,
}

impl<'a> Sheet<'a> {
    /// The form `form` drawing `root`, continuing `source`, answered `200`
    /// with nothing else.
    const fn new(form: Authored, root: &'a PostedNode, source: Option<&'a str>) -> Self {
        Self {
            form,
            root,
            source,
            findings: Vec::new(),
            notice: None,
            focus: None,
            status: StatusCode::OK,
        }
    }

    /// This drawing with `notice` above the form, answered with `status`.
    fn noting(self, tone: Tone, notice: Msg, status: StatusCode) -> Self {
        Self {
            notice: Some((tone, notice)),
            status,
            ..self
        }
    }
}

/// Draws the authoring page of `sheet`.
fn page(visit: &Visit, sheet: Sheet<'_>) -> Response {
    let locale = visit.locale();
    let title = tr(
        locale,
        if sheet.source.is_some() {
            Msg::AuthoringTitleVersion
        } else {
            sheet.form.title()
        },
    );
    let heading = page_heading(
        locale,
        Header {
            title: title.clone().into(),
            subtitle: Some(tr(locale, Msg::AuthoringLead).into()),
            crumbs: vec![Crumb::new(tr(locale, Msg::Artefacts), ARTEFACTS)],
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let notice = sheet.notice.map_or_else(Html::empty, |(tone, words)| {
        let announce = if tone == Tone::Bad {
            Announce::Alert
        } else {
            Announce::Status
        };
        notice_text(tone, announce, tr(locale, words))
    });
    let actions = submit(
        Variant::Secondary,
        &tr(locale, Msg::AuthoringCheck),
        Some((INTENT, "check")),
    )
    .then(submit(
        Variant::Primary,
        &tr(locale, Msg::AuthoringSave),
        Some((INTENT, "save")),
    ));
    let Ok(root) = spec::draw(locale, sheet.form.specs(), sheet.root, &Pointer::root()) else {
        return unreadable(visit, Msg::AuthoringPostUnread, StatusCode::BAD_REQUEST);
    };
    let form = tree_form(
        locale,
        &TreeForm {
            id: String::from("authoring"),
            action: crate::paths::authoring(sheet.form.segment()),
            label: title.clone(),
            heading_level: 2,
            hidden: sheet
                .source
                .map(|source| (String::from(SOURCE), source.to_owned()))
                .into_iter()
                .collect(),
            root,
            findings: sheet.findings,
            focus: sheet.focus,
            actions,
        },
    );
    let content = stack_at(Gap::Loose, heading.then(notice).then(form));
    framed_page(visit, Drawn::new(title, content).with_status(sheet.status))
}

/// Answers a form segment no form has: the not-found page.
async fn no_such_form(visit: Visit) -> Response {
    crate::pages::not_found(Ok(visit)).await
}

/// The form the segment `segment` names, with its blank tree in the
/// language of `visit`; `None` for a segment no form has.
fn named_form(visit: &Visit, segment: &str) -> Option<(Authored, PostedNode)> {
    Authored::named(segment)
        .and_then(|form| Some((form, form.blank(&iso_639_1(&visit.locale().tag()))?)))
}

/// `GET /authoring/{form}`: the form of a new definition of one kind.
pub async fn blank(visit: Visit, Path(segment): Path<String>) -> Response {
    let Some((form, root)) = named_form(&visit, &segment) else {
        return no_such_form(visit).await;
    };
    page(&visit, Sheet::new(form, &root, None))
}

/// The root class a definition names in its `_type`.
#[derive(Debug, serde::Deserialize)]
struct Typed {
    /// The class.
    #[serde(rename = "_type")]
    class: String,
}

/// `GET /definitions/{id}/edit`: the artefact loaded under `id` in its
/// form, as a new version under the next identifier of its state.
pub async fn edit(visit: Visit, Path(id): Path<String>) -> Response {
    let read = match visit
        .state()
        .ferrotask()
        .definition(&visit.token, &id)
        .await
    {
        Ok(read) => read,
        Err(error) => return refused(&visit, &error),
    };
    let json = read.definition.get();
    let form = match read.artefact.kind {
        ArtefactKind::Cds => Some(Authored::DecisionModule),
        ArtefactKind::Tp => serde_json::from_str::<Typed>(json)
            .ok()
            .and_then(|typed| Authored::of_class(&typed.class)),
    };
    let next = next_version(&read.artefact.declared_id);
    let opened = form.map(|form| (form, definition::open(form, json, Some(&next))));
    match opened {
        Some((form, Ok(root))) => page(&visit, Sheet::new(form, &root, Some(&id))),
        Some((_, Err(_))) | None => {
            unreadable(&visit, Msg::AuthoringUnreadable, StatusCode::BAD_GATEWAY)
        }
    }
}

/// The page that says, in `words`, why no form is drawn, answered with
/// `status`.
fn unreadable(visit: &Visit, words: Msg, status: StatusCode) -> Response {
    let locale = visit.locale();
    let title = tr(locale, Msg::AuthoringTitleVersion);
    let heading = page_heading(
        locale,
        Header {
            title: title.clone().into(),
            crumbs: vec![Crumb::new(tr(locale, Msg::Artefacts), ARTEFACTS)],
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let notice = notice_text(Tone::Bad, Announce::Alert, tr(locale, words));
    let drawn = Drawn::new(title, stack_at(Gap::Loose, heading.then(notice))).with_status(status);
    framed_page(visit, drawn)
}

/// `POST /authoring/{form}`: a press of the form's buttons on the whole
/// posted tree.
pub async fn post(visit: Visit, Path(segment): Path<String>, body: String) -> Response {
    let Some((form, blank)) = named_form(&visit, &segment) else {
        return no_such_form(visit).await;
    };
    let unread = || {
        page(
            &visit,
            Sheet::new(form, &blank, None).noting(
                Tone::Bad,
                Msg::AuthoringPostUnread,
                StatusCode::BAD_REQUEST,
            ),
        )
    };
    let Ok(submitted) = Submitted::read(&body) else {
        return unread();
    };
    let other = |name: &str| {
        submitted
            .other
            .iter()
            .find(|(each, _)| each == name)
            .map(|(_, value)| value.as_str())
    };
    let source = other(SOURCE).filter(|source| !source.is_empty());
    let mut root = submitted.root.clone();
    let specs = form.specs();
    let shaped =
        |root: &PostedNode| root.kind.as_str() == form.class() && spec::drawn_by(specs, root);
    if !shaped(&root) {
        return unread();
    }
    if let Some(action) = &submitted.action {
        if root.apply(action).is_err() {
            return unread();
        }
        spec::fill(specs, &mut root);
        if !shaped(&root) {
            return unread();
        }
        let mut sheet = Sheet::new(form, &root, source);
        sheet.focus = Some(action.focus_after(&root));
        return page(&visit, sheet);
    }
    let save = match other(INTENT) {
        Some("check") => false,
        Some("save") => true,
        _ => return unread(),
    };
    checked(&visit, (form, source), &root, save).await
}

/// Checks the posted `root` of `form`, continuing `source`, by the dry run
/// and, for a `save` it refuses nothing of, loads it.
async fn checked(
    visit: &Visit,
    (form, source): (Authored, Option<&str>),
    root: &PostedNode,
    save: bool,
) -> Response {
    let locale = visit.locale();
    let Some(person) = visit
        .operator
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    else {
        let sheet = Sheet::new(form, root, source).noting(
            Tone::Bad,
            Msg::AuthoringNoAuthor,
            StatusCode::UNPROCESSABLE_ENTITY,
        );
        return page(visit, sheet);
    };
    let client = visit.state().ferrotask();
    let authorship = match source {
        None => Authorship::new(person),
        Some(source_id) => match client.definition(&visit.token, source_id).await {
            Ok(read) => match Authorship::of(form, read.definition.get()) {
                Some(original) => Authorship::continued(original, person),
                None => {
                    return unreadable(visit, Msg::AuthoringUnreadable, StatusCode::BAD_GATEWAY);
                }
            },
            Err(error) => return refused(visit, &error),
        },
    };
    let refusing = |findings: Vec<TreeFinding>, drawn: &PostedNode| {
        let mut sheet = Sheet::new(form, drawn, source).noting(
            Tone::Bad,
            Msg::AuthoringRefused,
            StatusCode::UNPROCESSABLE_ENTITY,
        );
        sheet.findings = findings;
        page(visit, sheet)
    };
    let body = match definition::compose(form, root, &authorship) {
        Ok(body) => body,
        Err(unplaced) => {
            let findings = unplaced
                .into_iter()
                .map(|place| {
                    dry_run::finding(
                        wire::form_pointer(root, &place.pointer.to_string()),
                        "",
                        tr(locale, place.words),
                    )
                })
                .collect();
            return refusing(findings, root);
        }
    };
    // NOTE: no specification governs this: our own design; the form is drawn again from the canonical JSON sent, so each pointer the server answers names the place it names in the form.
    let canonical = definition::open(form, body.get(), None).unwrap_or_else(|_| root.clone());
    let report = match client.validate(&visit.token, &body).await {
        Ok(report) => report,
        Err(error) => return refused(visit, &error),
    };
    let findings: Vec<TreeFinding> = dry_run::findings(&report)
        .into_iter()
        .map(|(pointer, code, words)| {
            dry_run::finding(
                wire::form_pointer(&canonical, &pointer),
                &code,
                tr(locale, words),
            )
        })
        .collect();
    if !findings.is_empty() {
        return refusing(findings, &canonical);
    }
    if !save {
        let sheet = Sheet::new(form, &canonical, source).noting(
            Tone::Ok,
            Msg::AuthoringClean,
            StatusCode::OK,
        );
        return page(visit, sheet);
    }
    match client.load(&visit.token, &body).await {
        Ok(loaded) => done(&crate::paths::artefact(&loaded), Done::Loaded),
        Err(CallError::Refused { status, codes, .. })
            if [
                StatusCode::BAD_REQUEST,
                StatusCode::CONFLICT,
                StatusCode::UNPROCESSABLE_ENTITY,
            ]
            .contains(&status) =>
        {
            let findings = codes
                .iter()
                .map(|code| {
                    dry_run::finding(String::new(), code, tr(locale, Msg::AuthoringFindingLoad))
                })
                .collect();
            refusing(findings, &canonical)
        }
        Err(error) => refused(visit, &error),
    }
}
