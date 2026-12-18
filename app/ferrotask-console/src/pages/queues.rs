// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The queues page: the depth of every work queue, the scheduler's
//! health, and the commit points waiting in `commit pending` or `held`
//! (`docs/architecture.md` sections 12, 25.8 and 25.10).
//!
//! Each waiting point shows the CDR's status, the typed refusal class and
//! the request id of its last attempt, never an error body (section 9.1).
//! A point in `commit pending` offers the operator's retry now (section
//! 25.8); the held points are selected and released or discarded with one
//! reason, each point its own recorded decision (section 25.10). The table
//! sits inside the decision form, its rows' checkboxes posting the
//! selection, and a retry is the same form's button posting to its own
//! route with the point in its query. The server checks each step's scope
//! and role (section 11.5). No specification governs the console's pages:
//! our own design.

use axum::extract::{Form, Query, RawForm};
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{
    Body, Column, DataTable, Role, RowCheck, Shape, cell, check_cell, data_table, title_cell,
};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::{ActionGroup, action_button};
use ferrohealth_ui::view::action_menu::{Act, Action};
use ferrohealth_ui::view::button::{Variant, link_button};
use ferrohealth_ui::view::form::Field;
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::refusal::{Issue, Severity, issue_list};
use ferrohealth_ui::view::surface::{definitions, or_none, panel_section};
use ferrohealth_ui::view::toast::Flash;
use ferrotask_operator_api::governance::{QueueReport, WaitingCommit, WaitingState};
use ferrotask_operator_api::halt::{PointDecided, PointDecision, PointOutcome};
use http::StatusCode;
use serde::Deserialize;

use crate::app::{Drawn, framed_page};
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};
use crate::pages::operations::{Operation, concern, count, operations_sheet, part, refusal_part};
use crate::pages::{Done, Paged, done, flash, offset_pager, refused, submit, text_input};
use crate::paths::{HALTS, HELD_DECISION, PENDING_RETRY, QUEUES};
use crate::server::visit::Visit;

/// The field each held point's checkbox posts its id under.
const SELECTED: &str = "commit_id";

/// The query field a retry names its point under.
const RETRIED: &str = "retry";

/// What a refused post names: the field, or the point the server refused
/// after the points before it were decided.
enum Refused {
    /// A field of the decision form.
    Field {
        /// The form's field.
        path: &'static str,
        /// Why it is refused.
        rule: Msg,
    },
    /// A point the server would not decide or retry in its state.
    Point {
        /// The point's own id.
        commit_id: String,
        /// The points decided before it.
        decided: usize,
    },
}

/// `GET` and `POST /queues`: the depth of every work queue and the
/// scheduler's health, with the page of the waiting commit points the
/// pager names.
pub async fn page(visit: Visit, Form(asked): Form<Paged>) -> Response {
    let shown = flash(&visit.guest);
    draw(&visit, &asked, None, shown).await
}

/// Draws the queues page at the page `asked` names, with the refusal of a
/// post when `refusal` names one, or with the flash `done` of the change
/// before it.
async fn draw(
    visit: &Visit,
    asked: &Paged,
    refusal: Option<Refused>,
    done: Option<Flash>,
) -> Response {
    let locale = visit.locale();
    let (paging, offset) = asked.window();
    let client = visit.state().ferrotask();
    let report = match client.queues(&visit.token).await {
        Ok(report) => report,
        Err(error) => return refused(visit, &error),
    };
    let waiting = match client
        .commit_points(&visit.token, offset, paging.size)
        .await
    {
        Ok(page) => page,
        Err(error) => return refused(visit, &error),
    };
    let lead = tr_with(
        locale,
        Msg::QueuesLead,
        &[("value", report.measured_at.clone().into())],
    );
    let pager = offset_pager(
        locale,
        (paging, waiting.commit_points.len()),
        (Msg::WaitingCommitsPager, Msg::NounWaitingCommits),
        ("waiting-commits", QUEUES),
        &[],
    );
    let refusal_view = refusal
        .as_ref()
        .map(|refusal| refusal_notice(locale, refusal));
    let content = operations_sheet(
        locale,
        Operation::Queues,
        (lead, ActionGroup::default()),
        vec![
            refusal_part(locale, refusal_view),
            queue_cards(locale, &report),
            panel_section(
                locale,
                None,
                waiting_form(locale, &waiting.commit_points).then(pager),
            ),
        ],
    );
    let drawn = Drawn::new(tr(locale, Msg::Queues), content).with_flash(done);
    let drawn = match refusal {
        Some(Refused::Field { .. }) => drawn.with_status(StatusCode::UNPROCESSABLE_ENTITY),
        Some(Refused::Point { .. }) => drawn.with_status(StatusCode::CONFLICT),
        None => drawn,
    };
    framed_page(visit, drawn)
}

/// The alert of a refused post, with the field or the point it names.
fn refusal_notice(locale: &Locale, refusal: &Refused) -> Html {
    let issue = match refusal {
        Refused::Field { path, rule } => Issue::new(Severity::Error, tr(locale, Msg::FieldRefused))
            .text(tr(locale, *rule))
            .place(*path),
        Refused::Point { commit_id, decided } => {
            Issue::new(Severity::Error, tr(locale, Msg::PointRefused))
                .text(tr_with(
                    locale,
                    Msg::PointNotInState,
                    &[("count", (*decided).into())],
                ))
                .place(commit_id.as_str())
        }
    };
    notice_text(Tone::Bad, Announce::Alert, tr(locale, Msg::QueueRefused))
        .then(issue_list(locale, &[issue]))
}

/// The waiting commit points inside the form that decides the selected
/// held ones, whose reason and buttons follow the table.
fn waiting_form(locale: &Locale, points: &[WaitingCommit]) -> Html {
    let held = points.iter().any(|point| point.state == WaitingState::Held);
    let decision = if held {
        Field::new("held-reason", tr(locale, Msg::Reason))
            .help(tr(locale, Msg::HeldDecisionHelp))
            .view(text_input("held-reason", "reason", "", false))
            .then(submit(
                Variant::Primary,
                &tr(locale, Msg::ReleaseSelected),
                Some(("outcome", "release")),
            ))
            .then(submit(
                Variant::Danger,
                &tr(locale, Msg::DiscardSelected),
                Some(("outcome", "discard")),
            ))
    } else {
        Html::empty()
    };
    let body = String::from(waiting_table(locale, points).then(decision));
    Html::raw(format!(
        "<form method=\"post\" action=\"{}\" class=\"{}\">{body}</form>",
        Html::text(HELD_DECISION),
        ferrohealth_ui::view::form::FORM
    ))
}

/// A submit button of the decision form that posts to the retry route
/// instead, whose query names the point `commit_id`.
fn retry_button(locale: &Locale, commit_id: &str) -> Html {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair(RETRIED, commit_id)
        .finish();
    action_button(
        locale,
        Action::new(
            None,
            tr(locale, Msg::RetryNow),
            Act::SubmitTo {
                action: format!("{PENDING_RETRY}?{query}"),
                form: None,
            },
        ),
        Variant::Secondary,
    )
}

/// The query of a retry: the point it retries.
#[derive(Debug, Deserialize)]
pub struct Retried {
    /// The point's own id.
    retry: String,
}

/// The cells of a commit point's last attempt under `columns`: the CDR's
/// status, the typed refusal class and the request id, and never an error
/// body (`docs/architecture.md` section 9.1).
pub(super) fn last_attempt(
    locale: &Locale,
    [status, class, request]: [&Column; 3],
    (cdr_status, refusal_class, request_id): (Option<i16>, Option<&str>, Option<&str>),
) -> Html {
    let shown = |value: Option<String>| or_none(locale, value.unwrap_or_default());
    cell(status, shown(cdr_status.map(|code| code.to_string())))
        .then(cell(class, shown(refusal_class.map(str::to_owned))))
        .then(cell(request, shown(request_id.map(str::to_owned))))
}

/// The commit points in `commit pending` or `held`, each with the CDR's
/// status, the typed refusal class and the request id of its last attempt
/// and never an error body (`docs/architecture.md` sections 9.1 and 25.8):
/// a held point with its checkbox, a pending one with its retry.
fn waiting_table(locale: &Locale, points: &[WaitingCommit]) -> Html {
    let columns = [
        Column::text("select", tr(locale, Msg::ColumnSelect)).role(Role::Check),
        Column::text("point", tr(locale, Msg::ColumnPoint)).role(Role::Title),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("template", tr(locale, Msg::ColumnTemplate)),
        Column::text("attempts", tr(locale, Msg::ColumnAttempts)),
        Column::text("status", tr(locale, Msg::ColumnCdrStatus)),
        Column::text("class", tr(locale, Msg::ColumnRefusalClass)),
        Column::text("request", tr(locale, Msg::ColumnRequestId)),
        Column::text("next", tr(locale, Msg::NextAttempt)),
        Column::text("act", tr(locale, Msg::ColumnAct)),
    ];
    let [
        select,
        _,
        state,
        template,
        attempts,
        status,
        class,
        request,
        next,
        act,
    ] = &columns;
    let rows = points.iter().enumerate().map(|(at, point)| {
        let (shown, choice, action) = match point.state {
            WaitingState::CommitPending => (
                Msg::CommitPending,
                cell(select, Html::empty()),
                retry_button(locale, &point.commit_id),
            ),
            WaitingState::Held => {
                let id = format!("select-{at}");
                let named = tr_with(
                    locale,
                    Msg::SelectPoint,
                    &[("value", point.commit_id.clone().into())],
                );
                (
                    Msg::CommitHeld,
                    check_cell(RowCheck {
                        id: &id,
                        name: SELECTED,
                        value: &point.commit_id,
                        label: &named,
                        form: None,
                        checked: false,
                    }),
                    Html::empty(),
                )
            }
        };
        Html::raw(format!(
            "<tr>{}{}{}{}{}{}{}{}</tr>",
            choice,
            title_cell(None, None, Html::text(&point.commit_id), None),
            cell(state, Html::text(tr(locale, shown))),
            cell(template, Html::text(&point.template_id)),
            cell(attempts, Html::text(point.attempts.to_string())),
            last_attempt(
                locale,
                [status, class, request],
                (
                    point.cdr_status,
                    point.refusal_class.as_deref(),
                    point.request_id.as_deref()
                )
            ),
            cell(
                next,
                or_none(locale, point.next_attempt.clone().unwrap_or_default())
            ),
            cell(act, action),
        ))
    });
    let body = if points.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoWaitingCommits)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let caption = tr(locale, Msg::WaitingCommits);
    data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide))
}

/// One part per queue and the scheduler's.
fn queue_cards(locale: &Locale, report: &QueueReport) -> Html {
    let at = |value: &Option<String>| or_none(locale, value.clone().unwrap_or_default());
    let commits = &report.commit_points;
    let scheduler = &report.scheduler;
    let halts = link_button(
        String::from(HALTS),
        Variant::Secondary,
        None,
        tr(locale, Msg::ShowHalts),
    );
    let commit_card = part(
        locale,
        tr(locale, Msg::CommitPoints),
        Some(halts),
        definitions(vec![
            (tr(locale, Msg::CommitIntent), count(commits.intent)),
            (
                tr(locale, Msg::CommitPending),
                concern(commits.commit_pending),
            ),
            (tr(locale, Msg::CommitHeld), concern(commits.held)),
            (tr(locale, Msg::NextAttempt), at(&commits.next_attempt)),
        ]),
    );
    let dispatch = &report.dispatch;
    let dispatch_card = part(
        locale,
        tr(locale, Msg::DispatchLane),
        None,
        definitions(vec![
            (tr(locale, Msg::DispatchDue), count(dispatch.due)),
            (tr(locale, Msg::DispatchHeld), count(dispatch.held)),
            (tr(locale, Msg::DispatchOpen), count(dispatch.open)),
            (
                tr(locale, Msg::CancellationsOwed),
                concern(dispatch.cancellations_owed),
            ),
        ]),
    );
    let outbound = part(
        locale,
        tr(locale, Msg::Outbound),
        None,
        definitions(vec![
            (
                tr(locale, Msg::DeliveriesFailing),
                concern(report.deliveries.failing),
            ),
            (
                tr(locale, Msg::JournalUnpublished),
                count(report.journal.unpublished),
            ),
        ]),
    );
    let scheduler_card = part(
        locale,
        tr(locale, Msg::Scheduler),
        None,
        definitions(vec![
            (tr(locale, Msg::TimersArmed), count(scheduler.armed)),
            (tr(locale, Msg::TimersOverdue), concern(scheduler.overdue)),
            (
                tr(locale, Msg::OldestOverdue),
                at(&scheduler.oldest_overdue),
            ),
            (tr(locale, Msg::TimersFiring), count(scheduler.firing)),
        ]),
    );
    commit_card
        .then(dispatch_card)
        .then(outbound)
        .then(scheduler_card)
}

/// What the decision form posts: the selected held points, the button
/// pressed and the reason.
#[derive(Debug, Default, PartialEq, Eq)]
struct Selection {
    /// The ids of the selected points, each once, in the order posted.
    points: Vec<String>,
    /// `release` or `discard`, the button pressed.
    outcome: String,
    /// Why.
    reason: String,
}

impl Selection {
    /// Reads the posted form `body`; a field it does not name is ignored.
    fn read(body: &[u8]) -> Self {
        let mut selection = Self::default();
        for (name, value) in url::form_urlencoded::parse(body) {
            match name.as_ref() {
                SELECTED if !selection.points.iter().any(|point| *point == value) => {
                    selection.points.push(value.into_owned());
                }
                "outcome" => selection.outcome = value.into_owned(),
                "reason" => value.trim().clone_into(&mut selection.reason),
                _ => {}
            }
        }
        selection
    }

    /// The outcome the pressed button names, `None` for any other value.
    fn outcome(&self) -> Option<PointOutcome> {
        match self.outcome.as_str() {
            "release" => Some(PointOutcome::Release),
            "discard" => Some(PointOutcome::Discard),
            _ => None,
        }
    }

    /// The field the form refuses before any call, if one.
    fn refusal(&self) -> Option<Refused> {
        let (path, rule) = if self.points.is_empty() {
            (SELECTED, Msg::SelectionRequired)
        } else if self.reason.is_empty() {
            ("reason", Msg::ReasonRequired)
        } else {
            return None;
        };
        Some(Refused::Field { path, rule })
    }
}

/// The flash a run of decisions ends in: the CDR's own commit when it held
/// any point, else the outcome every point took.
fn decided_flash(outcome: PointOutcome, decided: &[PointDecided]) -> Done {
    if decided.contains(&PointDecided::Committed) {
        Done::Committed
    } else {
        match outcome {
            PointOutcome::Release => Done::Released,
            PointOutcome::Discard => Done::Discarded,
        }
    }
}

/// Whether a refusal with `status` is the point's own state: no longer
/// held or waiting, or a halt that still holds its artefact.
fn refused_in_state(error: &CallError) -> bool {
    error
        .status()
        .is_some_and(|status| status == StatusCode::CONFLICT || status == StatusCode::NOT_FOUND)
}

/// `POST /queues/held`: releases or discards each selected held point with
/// the one reason, stopping at the first point the server refuses.
pub async fn decide(visit: Visit, RawForm(body): RawForm) -> Response {
    let selection = Selection::read(&body);
    let Some(outcome) = selection.outcome() else {
        return refused(
            &visit,
            &CallError::Refused {
                status: StatusCode::BAD_REQUEST,
                violations: Vec::new(),
                codes: Vec::new(),
            },
        );
    };
    if let Some(refusal) = selection.refusal() {
        return draw(&visit, &Paged::default(), Some(refusal), None).await;
    }
    let decision = PointDecision {
        outcome,
        reason: selection.reason.clone(),
    };
    let mut decided = Vec::with_capacity(selection.points.len());
    for commit_id in &selection.points {
        match visit
            .state()
            .ferrotask()
            .decide_point(&visit.token, commit_id, &decision)
            .await
        {
            Ok(answer) => decided.push(answer),
            Err(error) if refused_in_state(&error) => {
                let refusal = Refused::Point {
                    commit_id: commit_id.clone(),
                    decided: decided.len(),
                };
                return draw(&visit, &Paged::default(), Some(refusal), None).await;
            }
            Err(error) => return refused(&visit, &error),
        }
    }
    done(QUEUES, decided_flash(outcome, &decided))
}

/// `POST /queues/retry`: makes the point the pressed retry names due now.
pub async fn retry(visit: Visit, Query(retried): Query<Retried>) -> Response {
    match visit
        .state()
        .ferrotask()
        .retry_pending(&visit.token, &retried.retry)
        .await
    {
        Ok(()) => done(QUEUES, Done::Retried),
        Err(error) if refused_in_state(&error) => {
            let refusal = Refused::Point {
                commit_id: retried.retry,
                decided: 0,
            };
            draw(&visit, &Paged::default(), Some(refusal), None).await
        }
        Err(error) => refused(&visit, &error),
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::halt::{PointDecided, PointOutcome};

    use super::{Refused, SELECTED, Selection, decided_flash};
    use crate::pages::Done;

    #[test]
    fn a_selection_reads_each_point_once_and_trims_its_reason() {
        let read = Selection::read(
            b"commit_id=a&commit_id=b&commit_id=a&outcome=release&reason=+synthetic+reason+&other=x",
        );
        assert_eq!(vec!["a", "b"], read.points);
        assert_eq!(Some(PointOutcome::Release), read.outcome());
        assert_eq!("synthetic reason", read.reason);
    }

    #[test]
    fn an_outcome_no_button_names_is_none() {
        for outcome in ["", "commit", "Release"] {
            let read = Selection::read(format!("outcome={outcome}").as_bytes());
            assert_eq!(None, read.outcome(), "{outcome}");
        }
    }

    #[test]
    fn an_empty_selection_or_reason_is_refused_on_its_field() {
        let none = Selection::read(b"outcome=discard&reason=why");
        assert!(matches!(
            none.refusal(),
            Some(Refused::Field { path: SELECTED, .. })
        ));
        let unreasoned = Selection::read(b"commit_id=a&outcome=discard&reason=+++");
        assert!(matches!(
            unreasoned.refusal(),
            Some(Refused::Field { path: "reason", .. })
        ));
        assert!(
            Selection::read(b"commit_id=a&outcome=discard&reason=why")
                .refusal()
                .is_none()
        );
    }

    #[test]
    fn a_point_the_cdr_held_flashes_as_committed() {
        assert_eq!(
            Done::Committed,
            decided_flash(
                PointOutcome::Discard,
                &[PointDecided::Discarded, PointDecided::Committed]
            )
        );
        assert_eq!(
            Done::Released,
            decided_flash(PointOutcome::Release, &[PointDecided::Released])
        );
        assert_eq!(
            Done::Discarded,
            decided_flash(PointOutcome::Discard, &[PointDecided::Discarded])
        );
    }
}
