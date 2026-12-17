// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt switches of `docs/architecture.md` section 25.10 and the
//! commit points they hold.
//!
//! A held commit point shows the CDR's status, the typed refusal class and
//! the request id of its last attempt only, never the CDR's body (sections
//! 9.1 and 12); its own id rides the release and discard forms as a hidden
//! field. Every change records its reason, and answers `303 See Other`
//! with its outcome; a form missing its reason answers its own post with
//! the failing field. The server checks each step's scope and role
//! (sections 11.5 and 25.10). No specification governs the console's
//! pages: our own design.

use axum::extract::Form;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::form::Field;
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::refusal::{Issue, Severity, issue_list};
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{Header, card, definitions, or_none, page_heading};
use ferrohealth_ui::view::toast::Flash;
use ferrotask_operator_api::halt::{
    Halts, HeldCommit, PointDecided, PointDecision, PointOutcome, SetHalt,
};
use http::StatusCode;

use crate::app::{Drawn, framed_page};
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::{Done, done, flash, form, hidden, outcome, refused, submit, text_input};
use crate::paths::{HALT_LIFT, HALT_SET, HALTS, HELD_DECISION};
use crate::server::visit::Visit;

/// The id of the global halt.
const GLOBAL: &str = "global";

/// The id of safe mode.
const SAFE_MODE: &str = "safe_mode";

/// The field a refused form names.
struct Refused<'a> {
    /// The form's field.
    path: &'a str,
    /// Why it is refused.
    rule: Msg,
}

/// `GET /halts`: the switches in force and the commit points they hold.
pub async fn page(visit: Visit) -> Response {
    draw(&visit, None, flash(&visit.guest)).await
}

/// Draws the halts page with the failing field of a refused form when
/// `refusal` names one, or with the flash `done` of the change before it.
async fn draw(visit: &Visit, refusal: Option<Refused<'_>>, done: Option<Flash>) -> Response {
    let locale = visit.locale();
    let halts = match visit.state().ferrotask().halts(&visit.token).await {
        Ok(halts) => halts,
        Err(error) => return refused(visit, &error),
    };
    let heading = page_heading(
        locale,
        Header {
            title: tr(locale, Msg::Halts).into(),
            subtitle: Some(tr(locale, Msg::HaltsLead).into()),
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let refusal_view = refusal.as_ref().map_or_else(Html::empty, |refusal| {
        notice_text(Tone::Bad, Announce::Alert, tr(locale, Msg::HaltRefused)).then(issue_list(
            locale,
            &[Issue::new(Severity::Error, tr(locale, Msg::FieldRefused))
                .text(tr(locale, refusal.rule))
                .place(refusal.path)],
        ))
    });
    let content = stack_at(
        Gap::Loose,
        heading
            .then(refusal_view)
            .then(switches(locale, &halts))
            .then(artefacts(locale, &halts))
            .then(held_table(locale, &halts.held_commits)),
    );
    let drawn = Drawn::new(tr(locale, Msg::Halts), content).with_flash(done);
    let drawn = if refusal.is_some() {
        drawn.with_status(StatusCode::UNPROCESSABLE_ENTITY)
    } else {
        drawn
    };
    framed_page(visit, drawn)
}

/// The reason field every change carries, named `id` on its form.
fn reason(locale: &Locale, id: &str) -> Html {
    Field::new(id, tr(locale, Msg::Reason)).view(text_input(id, "reason", "", true))
}

/// The global halt and safe mode, each with the form that sets or lifts it.
fn switches(locale: &Locale, halts: &Halts) -> Html {
    let global = if halts.global {
        state(Mark::Bad, tr(locale, Msg::HaltOn), None)
    } else {
        state(Mark::Ok, tr(locale, Msg::HaltOff), None)
    };
    let safe = if halts.safe_mode {
        state(Mark::Warn, tr(locale, Msg::HaltOn), None)
    } else {
        state(Mark::Ok, tr(locale, Msg::HaltOff), None)
    };
    let global_form = if halts.global {
        form(
            HALT_LIFT,
            hidden("id", GLOBAL)
                .then(reason(locale, "global-reason"))
                .then(submit(Variant::Primary, &tr(locale, Msg::LiftGlobal), None)),
        )
    } else {
        form(
            HALT_SET,
            reason(locale, "global-reason").then(submit(
                Variant::Danger,
                &tr(locale, Msg::HaltGlobal),
                None,
            )),
        )
    };
    let safe_form = if halts.safe_mode {
        form(
            HALT_LIFT,
            hidden("id", SAFE_MODE)
                .then(reason(locale, "safe-reason"))
                .then(submit(
                    Variant::Primary,
                    &tr(locale, Msg::LiftSafeMode),
                    None,
                )),
        )
    } else {
        Html::empty()
    };
    card(
        tr(locale, Msg::Switches),
        definitions(vec![
            (tr(locale, Msg::GlobalHalt), global),
            (tr(locale, Msg::SafeMode), safe),
        ])
        .then(global_form)
        .then(safe_form),
    )
}

/// The halted artefacts, each with the form that lifts its halt, and the
/// form that halts one by its declared id.
fn artefacts(locale: &Locale, halts: &Halts) -> Html {
    let columns = [
        Column::text("artefact", tr(locale, Msg::ColumnArtefact)),
        Column::text("lift", tr(locale, Msg::ColumnLift)),
    ];
    let [_, lift] = &columns;
    let rows = halts.artefacts.iter().enumerate().map(|(at, artefact)| {
        let id = format!("artefact-reason-{at}");
        Html::raw(format!(
            "<tr>{}{}</tr>",
            title_cell(None, None, Html::text(artefact), None),
            cell(
                lift,
                form(
                    HALT_LIFT,
                    hidden("id", artefact)
                        .then(reason(locale, &id))
                        .then(submit(Variant::Secondary, &tr(locale, Msg::Lift), None))
                )
            ),
        ))
    });
    let body = if halts.artefacts.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoArtefactHalts)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let caption = tr(locale, Msg::ArtefactHalts);
    let set = form(
        HALT_SET,
        Field::new("definition", tr(locale, Msg::DeclaredId))
            .view(text_input("definition", "definition", "", true))
            .then(reason(locale, "definition-reason"))
            .then(submit(
                Variant::Danger,
                &tr(locale, Msg::HaltArtefact),
                None,
            )),
    );
    data_table(DataTable::new(&caption, &columns, body))
        .then(card(tr(locale, Msg::HaltArtefact), set))
}

/// The commit points a halt holds: the CDR's status, the typed refusal
/// class and the request id, with the forms that release or discard each.
fn held_table(locale: &Locale, held: &[HeldCommit]) -> Html {
    let columns = [
        Column::text("point", tr(locale, Msg::ColumnPoint)),
        Column::text("status", tr(locale, Msg::ColumnCdrStatus)),
        Column::text("class", tr(locale, Msg::ColumnRefusalClass)),
        Column::text("request", tr(locale, Msg::ColumnRequestId)),
        Column::text("decide", tr(locale, Msg::ColumnDecide)),
    ];
    let [_, status, class, request, decide] = &columns;
    let rows = held.iter().enumerate().map(|(at, point)| {
        let id = format!("held-reason-{at}");
        let number = at.saturating_add(1).to_string();
        Html::raw(format!(
            "<tr>{}{}{}{}{}</tr>",
            title_cell(None, None, Html::text(number), None),
            cell(
                status,
                or_none(locale, point.cdr_status.map_or_default(|s| s.to_string()))
            ),
            cell(
                class,
                or_none(locale, point.refusal_class.clone().unwrap_or_default())
            ),
            cell(
                request,
                or_none(locale, point.request_id.clone().unwrap_or_default())
            ),
            cell(
                decide,
                form(
                    HELD_DECISION,
                    hidden("commit_id", &point.commit_id)
                        .then(reason(locale, &id))
                        .then(submit(
                            Variant::Primary,
                            &tr(locale, Msg::Release),
                            Some(("outcome", "release"))
                        ))
                        .then(submit(
                            Variant::Danger,
                            &tr(locale, Msg::Discard),
                            Some(("outcome", "discard"))
                        ))
                )
            ),
        ))
    });
    let body = if held.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoHeldCommits)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let caption = tr(locale, Msg::HeldCommits);
    data_table(DataTable::new(&caption, &columns, body))
}

/// Whether `reason` can be recorded: a non-empty line of printable ASCII
/// with no double quote, which the audit details header carries
/// (RFC 9110 §5.5).
fn recordable(reason: &str) -> bool {
    !reason.trim().is_empty() && reason.chars().all(|c| (' '..='~').contains(&c) && c != '"')
}

/// What the halt forms post.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Halting {
    /// The halt lifted, or the declared id of the artefact halted.
    id: String,
    /// The declared id of the artefact halted; the global halt when empty.
    definition: String,
    /// Why.
    reason: String,
}

/// `POST /halts/set`: sets the global halt, or an artefact's when the form
/// names one.
pub async fn set(visit: Visit, Form(halting): Form<Halting>) -> Response {
    if halting.reason.trim().is_empty() {
        return draw(
            &visit,
            Some(Refused {
                path: "reason",
                rule: Msg::ReasonRequired,
            }),
            None,
        )
        .await;
    }
    let definition = halting.definition.trim();
    let halt = SetHalt {
        definition: (!definition.is_empty()).then(|| definition.to_owned()),
        reason: halting.reason.trim().to_owned(),
    };
    match visit.state().ferrotask().halt(&visit.token, &halt).await {
        Ok(()) => done(HALTS, Done::Halted),
        Err(CallError::Refused { status, .. }) if status == StatusCode::NOT_FOUND => {
            draw(
                &visit,
                Some(Refused {
                    path: "definition",
                    rule: Msg::NoSuchArtefact,
                }),
                None,
            )
            .await
        }
        Err(error) => refused(&visit, &error),
    }
}

/// `POST /halts/lift`: lifts the halt the form names, recording its reason.
pub async fn lift(visit: Visit, Form(halting): Form<Halting>) -> Response {
    if !recordable(&halting.reason) {
        return draw(
            &visit,
            Some(Refused {
                path: "reason",
                rule: Msg::ReasonUnrecordable,
            }),
            None,
        )
        .await;
    }
    let result = visit
        .state()
        .ferrotask()
        .lift(&visit.token, &halting.id, halting.reason.trim())
        .await;
    outcome(&visit, HALTS, result.map(|()| Done::Lifted))
}

/// What a held point's form posts.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct DecidingPoint {
    /// The point's own id.
    commit_id: String,
    /// `release` or `discard`, the button pressed.
    outcome: String,
    /// Why.
    reason: String,
}

/// `POST /halts/held`: releases or discards a held commit point.
pub async fn decide(visit: Visit, Form(deciding): Form<DecidingPoint>) -> Response {
    let outcome = match deciding.outcome.as_str() {
        "release" => PointOutcome::Release,
        "discard" => PointOutcome::Discard,
        _ => {
            return refused(
                &visit,
                &CallError::Refused {
                    status: StatusCode::BAD_REQUEST,
                    violations: Vec::new(),
                    codes: Vec::new(),
                },
            );
        }
    };
    if deciding.reason.trim().is_empty() {
        return draw(
            &visit,
            Some(Refused {
                path: "reason",
                rule: Msg::ReasonRequired,
            }),
            None,
        )
        .await;
    }
    let decision = PointDecision {
        outcome,
        reason: deciding.reason.trim().to_owned(),
    };
    match visit
        .state()
        .ferrotask()
        .decide_point(&visit.token, &deciding.commit_id, &decision)
        .await
    {
        Ok(PointDecided::Released) => done(HALTS, Done::Released),
        Ok(PointDecided::Discarded) => done(HALTS, Done::Discarded),
        Ok(PointDecided::Committed) => done(HALTS, Done::Committed),
        Err(error) => refused(&visit, &error),
    }
}

#[cfg(test)]
mod tests {
    use super::recordable;

    #[test]
    fn a_reason_the_audit_header_cannot_carry_is_refused() {
        assert!(recordable("maintenance window"));
        assert!(!recordable(""));
        assert!(!recordable("   "));
        assert!(!recordable("a \"quoted\" reason"));
        assert!(!recordable("caf\u{e9}"));
        assert!(!recordable("two\nlines"));
    }
}
