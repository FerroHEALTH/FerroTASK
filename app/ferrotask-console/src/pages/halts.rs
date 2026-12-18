// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt switches of `docs/architecture.md` section 25.10 and the
//! commit points they hold.
//!
//! A halt is set in the halt dialog the page's primary action opens: the
//! global halt or one artefact's, with its reason. A halt in force is
//! lifted beside its switch or its artefact. A held commit point shows the
//! CDR's status, the typed refusal class and the request id of its last
//! attempt only, never the CDR's body (sections 9.1 and 12); it is
//! released or discarded on the queues page ([`crate::pages::queues`]).
//! Every change records its reason and answers `303 See Other` with its
//! outcome; a refused halt answers its own post with the dialog open, the
//! posted fields and the failing field, and a refused lift with the page
//! and its field. The server checks each step's scope and role (sections
//! 11.5 and 25.10). No specification governs the console's pages: our own
//! design.

use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::table::view::{Body, Column, DataTable, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::{ActionGroup, action_button};
use ferrohealth_ui::view::action_menu::{Act, Action};
use ferrohealth_ui::view::button::{Variant, link_button};
use ferrohealth_ui::view::dialog::{Modal, Stakes, Width, modal_dialog};
use ferrohealth_ui::view::form::{FORM, Field};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::refusal::{Issue, Severity, issue_list};
use ferrohealth_ui::view::segmented::choice_reveal;
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::definitions;
use ferrohealth_ui::view::toast::Flash;
use ferrotask_operator_api::halt::{Halts, HeldCommit, SetHalt};
use http::StatusCode;

use crate::app::{Drawn, framed_page};
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::operations::{Operation, operations_sheet, part, refusal_part};
use crate::pages::queues::last_attempt;
use crate::pages::{
    Done, Submitted, done, flash, form, hidden, outcome, refused, submit, text_input,
};
use crate::paths::{HALT_LIFT, HALT_SET, HALTS, QUEUES};
use crate::server::visit::Visit;

/// The id of the global halt.
const GLOBAL: &str = "global";

/// The id of safe mode.
const SAFE_MODE: &str = "safe_mode";

/// The id of the halt dialog.
const HALT_DIALOG: &str = "halt-dialog";

/// The id of the halt dialog's form, which its confirm submits.
const HALT_FORM: &str = "halt-form";

/// The scope value of one artefact's halt.
const ARTEFACT: &str = "artefact";

/// The field a refused form names, and the form it belongs to.
struct Refused<'a> {
    /// The form's field.
    path: &'a str,
    /// Why it is refused.
    rule: Msg,
    /// The halt the dialog posted, drawn again in the open dialog; `None`
    /// for a refused lift.
    posted: Option<&'a Halting>,
}

/// `GET /halts`: the switches in force, the halted artefacts and the
/// commit points they hold, with the halt dialog.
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
    let set_halt = ActionGroup::primary(Action::new(
        Some(Glyph::SHIELD_OFF),
        tr(locale, Msg::SetHalt),
        Act::Dialog(String::from(HALT_DIALOG)),
    ));
    let (dialog, page_refusal) = match &refusal {
        Some(Refused {
            path,
            rule,
            posted: Some(posted),
        }) => (
            halt_dialog(locale, posted, Some(issues(locale, path, *rule))),
            None,
        ),
        Some(Refused {
            path,
            rule,
            posted: None,
        }) => (
            halt_dialog(locale, &Halting::default(), None),
            Some(
                notice_text(Tone::Bad, Announce::Alert, tr(locale, Msg::HaltRefused))
                    .then(issues(locale, path, *rule)),
            ),
        ),
        None => (halt_dialog(locale, &Halting::default(), None), None),
    };
    let content = operations_sheet(
        locale,
        Operation::Halts,
        (tr(locale, Msg::HaltsLead), set_halt),
        vec![
            refusal_part(locale, page_refusal),
            switches(locale, &halts),
            artefacts(locale, &halts),
            held_table(locale, &halts.held_commits),
        ],
    )
    .then(dialog);
    let drawn = Drawn::new(tr(locale, Msg::Halts), content).with_flash(done);
    let drawn = if refusal.is_some() {
        drawn.with_status(StatusCode::UNPROCESSABLE_ENTITY)
    } else {
        drawn
    };
    framed_page(visit, drawn)
}

/// The issue list naming the field `path` refused by `rule`.
fn issues(locale: &Locale, path: &str, rule: Msg) -> Html {
    issue_list(
        locale,
        &[Issue::new(Severity::Error, tr(locale, Msg::FieldRefused))
            .text(tr(locale, rule))
            .place(path)],
    )
}

/// The reason field every change carries, named `id` on its form, holding
/// `value`.
fn reason(locale: &Locale, id: &str, value: &str) -> Html {
    Field::new(id, tr(locale, Msg::Reason)).view(text_input(id, "reason", value, (true, false)))
}

/// The halt dialog: the global halt or one artefact's by its declared id,
/// and the reason, holding `posted`; drawn open with `refusal` when a post
/// was refused.
fn halt_dialog(locale: &Locale, posted: &Halting, refusal: Option<Html>) -> Html {
    let scope = if posted.scope == ARTEFACT {
        ARTEFACT
    } else {
        GLOBAL
    };
    let definition = Field::new("halt-definition", tr(locale, Msg::DeclaredId))
        .help(tr(locale, Msg::HaltDefinitionHelp))
        .view(text_input(
            "halt-definition",
            "definition",
            &posted.definition,
            (false, false),
        ));
    let fields = choice_reveal(
        "scope",
        tr(locale, Msg::HaltScope),
        &[
            (GLOBAL, tr(locale, Msg::HaltScopeGlobal)),
            (ARTEFACT, tr(locale, Msg::HaltScopeArtefact)),
        ],
        scope,
        vec![Html::empty(), definition],
    )
    .then(reason(locale, "halt-reason", &posted.reason));
    let open = refusal.is_some();
    let body = Html::text(tr(locale, Msg::HaltDialogMessage))
        .then(refusal.unwrap_or_else(Html::empty))
        .then(Html::raw(format!(
            "<form id=\"{HALT_FORM}\" method=\"post\" action=\"{}\" class=\"{FORM}\">{fields}</form>",
            Html::text(HALT_SET)
        )));
    modal_dialog(
        locale,
        Modal {
            id: HALT_DIALOG.into(),
            title: tr(locale, Msg::SetHalt).into(),
            stakes: Stakes::Danger,
            width: Width::Narrow,
            body,
            actions: action_button(
                locale,
                Action::new(
                    Some(Glyph::SHIELD_OFF),
                    tr(locale, Msg::HaltConfirm),
                    Act::Submit(String::from(HALT_FORM)),
                ),
                Variant::Destructive,
            ),
            open,
            cancel: None,
        },
    )
}

/// The global halt and safe mode, each with the form that lifts it while
/// it is on.
fn switches(locale: &Locale, halts: &Halts) -> Html {
    let shown = |on: bool, mark: Mark| {
        if on {
            state(mark, tr(locale, Msg::HaltOn), None)
        } else {
            state(Mark::Ok, tr(locale, Msg::HaltOff), None)
        }
    };
    let lift_form = |on: bool, id: &str, field: &str, words: Msg| {
        if on {
            form(
                HALT_LIFT,
                hidden("id", id)
                    .then(reason(locale, field, ""))
                    .then(submit(Variant::Primary, &tr(locale, words), None)),
            )
        } else {
            Html::empty()
        }
    };
    part(
        locale,
        tr(locale, Msg::Switches),
        None,
        definitions(vec![
            (tr(locale, Msg::GlobalHalt), shown(halts.global, Mark::Bad)),
            (
                tr(locale, Msg::SafeMode),
                shown(halts.safe_mode, Mark::Warn),
            ),
        ])
        .then(lift_form(
            halts.global,
            GLOBAL,
            "global-reason",
            Msg::LiftGlobal,
        ))
        .then(lift_form(
            halts.safe_mode,
            SAFE_MODE,
            "safe-reason",
            Msg::LiftSafeMode,
        )),
    )
}

/// The halted artefacts, each with the form that lifts its halt.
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
                        .then(reason(locale, &id, ""))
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
    part(
        locale,
        caption.clone(),
        None,
        data_table(DataTable::new(&caption, &columns, body)),
    )
}

/// The commit points a halt holds: the CDR's status, the typed refusal
/// class and the request id, with the way to the queues page, where the
/// selected points are released or discarded once their halt is lifted.
fn held_table(locale: &Locale, held: &[HeldCommit]) -> Html {
    let columns = [
        Column::text("point", tr(locale, Msg::ColumnPoint)),
        Column::text("status", tr(locale, Msg::ColumnCdrStatus)),
        Column::text("class", tr(locale, Msg::ColumnRefusalClass)),
        Column::text("request", tr(locale, Msg::ColumnRequestId)),
    ];
    let [_, status, class, request] = &columns;
    let rows = held.iter().enumerate().map(|(at, point)| {
        let number = at.saturating_add(1).to_string();
        Html::raw(format!(
            "<tr>{}{}</tr>",
            title_cell(None, None, Html::text(number), None),
            last_attempt(
                locale,
                [status, class, request],
                (
                    point.cdr_status,
                    point.refusal_class.as_deref(),
                    point.request_id.as_deref()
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
    let decide = link_button(
        String::from(QUEUES),
        Variant::Secondary,
        None,
        tr(locale, Msg::DecideHeld),
    );
    part(
        locale,
        caption.clone(),
        Some(decide),
        data_table(DataTable::new(&caption, &columns, body)),
    )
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
    /// The halt lifted.
    id: String,
    /// What the dialog halts: `global` or `artefact`.
    scope: String,
    /// The declared id of the artefact halted.
    definition: String,
    /// Why.
    reason: String,
}

impl Halting {
    /// The halt the dialog asks for, or the field and the rule it breaks.
    fn halt(&self) -> Result<SetHalt, (&'static str, Msg)> {
        let reason = self.reason.trim();
        if reason.is_empty() {
            return Err(("reason", Msg::ReasonRequired));
        }
        let definition = match self.scope.as_str() {
            GLOBAL => None,
            ARTEFACT => match self.definition.trim() {
                "" => return Err(("definition", Msg::DeclaredIdRequired)),
                named => Some(named.to_owned()),
            },
            _ => return Err(("scope", Msg::HaltScopeRequired)),
        };
        Ok(SetHalt {
            definition,
            reason: reason.to_owned(),
        })
    }
}

/// `POST /halts/set`: sets the global halt, or the halt of the artefact
/// the dialog names.
pub async fn set(visit: Visit, Submitted(halting): Submitted<Halting>) -> Response {
    let halt = match halting.halt() {
        Ok(halt) => halt,
        Err((path, rule)) => {
            let refusal = Refused {
                path,
                rule,
                posted: Some(&halting),
            };
            return draw(&visit, Some(refusal), None).await;
        }
    };
    match visit.state().ferrotask().halt(&visit.token, &halt).await {
        Ok(()) => done(HALTS, Done::Halted),
        Err(CallError::Refused { status, .. }) if status == StatusCode::NOT_FOUND => {
            let refusal = Refused {
                path: "definition",
                rule: Msg::NoSuchArtefact,
                posted: Some(&halting),
            };
            draw(&visit, Some(refusal), None).await
        }
        Err(error) => refused(&visit, &error),
    }
}

/// `POST /halts/lift`: lifts the halt the form names, recording its reason.
pub async fn lift(visit: Visit, Submitted(halting): Submitted<Halting>) -> Response {
    if !recordable(&halting.reason) {
        let refusal = Refused {
            path: "reason",
            rule: Msg::ReasonUnrecordable,
            posted: None,
        };
        return draw(&visit, Some(refusal), None).await;
    }
    let result = visit
        .state()
        .ferrotask()
        .lift(&visit.token, &halting.id, halting.reason.trim())
        .await;
    outcome(&visit, HALTS, result.map(|()| Done::Lifted))
}

#[cfg(test)]
mod tests {
    use super::{Halting, recordable};
    use crate::locale::messages::Msg;

    #[test]
    fn a_reason_the_audit_header_cannot_carry_is_refused() {
        assert!(recordable("maintenance window"));
        assert!(!recordable(""));
        assert!(!recordable("   "));
        assert!(!recordable("a \"quoted\" reason"));
        assert!(!recordable("caf\u{e9}"));
        assert!(!recordable("two\nlines"));
    }

    fn posted(scope: &str, definition: &str, reason: &str) -> Halting {
        Halting {
            id: String::new(),
            scope: scope.to_owned(),
            definition: definition.to_owned(),
            reason: reason.to_owned(),
        }
    }

    #[test]
    fn the_global_halt_names_no_artefact_whatever_was_typed() {
        let halt = posted("global", "synthetic.work_plan.v1", " why ")
            .halt()
            .expect("a global halt with a reason is asked for");
        assert_eq!(None, halt.definition);
        assert_eq!("why", halt.reason);
    }

    #[test]
    fn an_artefact_halt_names_its_trimmed_declared_id() {
        let halt = posted("artefact", " synthetic.work_plan.v1 ", "why")
            .halt()
            .expect("an artefact halt with an id is asked for");
        assert_eq!(
            Some(String::from("synthetic.work_plan.v1")),
            halt.definition
        );
    }

    #[test]
    fn each_missing_field_is_refused_on_its_own_path() {
        let refusal = |halting: Halting| halting.halt().err();
        assert_eq!(
            Some(("reason", Msg::ReasonRequired)),
            refusal(posted("global", "", "  "))
        );
        assert_eq!(
            Some(("definition", Msg::DeclaredIdRequired)),
            refusal(posted("artefact", "  ", "why"))
        );
        for scope in ["", "everything", "Global"] {
            assert_eq!(
                Some(("scope", Msg::HaltScopeRequired)),
                refusal(posted(scope, "", "why")),
                "{scope}"
            );
        }
    }
}
