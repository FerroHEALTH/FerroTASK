// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The pages over the operator API's reads that show no instance.
//!
//! They draw (`docs/architecture.md` section 12) the deployments with the
//! automation policy in force, the work queues with the scheduler's
//! health and the commit points waiting in `commit pending` or `held`,
//! the acceptance and override rates per artefact (section 10.5), and the
//! audit of operator actions.
//!
//! Each needs `admin-operator.r` and the operator role, which the server
//! checks on the operator's own token. No specification governs the
//! console's pages: our own design.

use axum::extract::Form;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::query::SIZE_KEY;
use ferrohealth_ui::table::model::Paging;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::button::{Variant, link_button};
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{Header, card, definitions, or_none, page_heading};
use ferrotask_operator_api::governance::{
    ArtefactRate, DeploymentSummary, OperatorAction, QueueReport, WaitingCommit, WaitingState,
};
use ferrotask_operator_api::settings::{Group, GroupValue, typed};
use ferrotask_operator_api::sort::{ActionKey, DeploymentKey, RateKey};
use http::StatusCode;

use crate::app::{Drawn, framed_page};
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::artefacts::kind_name;
use crate::pages::{Paged, offset_pager, refused};
use crate::paths::{AUDIT, DEPLOYMENTS, HALTS, QUEUES, RATES};
use crate::server::visit::Visit;

/// The page heading titled `title` with the line `lead` under it.
fn heading(locale: &Locale, title: Msg, lead: String) -> Html {
    page_heading(
        locale,
        Header {
            title: tr(locale, title).into(),
            subtitle: Some(lead.into()),
            ..Header::default()
        },
        ActionGroup::default(),
    )
}

/// The posted field that keeps the page size `paging` names when a
/// sortable header posts a new order.
fn size(paging: Paging) -> [(String, String); 1] {
    [(String::from(SIZE_KEY), paging.size.to_string())]
}

/// A count as text.
fn count(value: i64) -> Html {
    Html::text(value.to_string())
}

/// A count that is a concern above zero, marked so.
fn concern(value: i64) -> Html {
    let mark = if value > 0 { Mark::Warn } else { Mark::Ok };
    state(mark, value.to_string(), None)
}

/// `GET` and `POST /deployments`: the page of the deployments the pager
/// names in the order the sortable headers post, with the automation
/// policy in force.
pub async fn deployments(visit: Visit, Form(asked): Form<Paged>) -> Response {
    let locale = visit.locale();
    let (paging, offset) = asked.window();
    let sorted = asked.sorted::<DeploymentKey>();
    let client = visit.state().ferrotask();
    let page = match client
        .deployments(&visit.token, sorted.asked, offset, paging.size)
        .await
    {
        Ok(page) => page,
        Err(error) => return refused(&visit, &error),
    };
    // NOTE: docs/architecture.md section 11.5: the policy is the `automation` setting, whose
    // own scope an operator may lack; that refusal leaves the deployments readable.
    let policy = match client.settings(&visit.token).await {
        Ok(groups) => policy(locale, &groups),
        Err(CallError::Refused { status, .. }) if status == StatusCode::FORBIDDEN => notice_text(
            Tone::Neutral,
            Announce::Status,
            tr(locale, Msg::PolicyForbidden),
        ),
        Err(error) => return refused(&visit, &error),
    };
    let columns = [
        Column::text("deployment", tr(locale, Msg::ColumnDeployment)).sortable(),
        Column::text("version", tr(locale, Msg::ColumnVersion)),
        Column::text("definition", tr(locale, Msg::ColumnDefinition)).sortable(),
        Column::text("kind", tr(locale, Msg::ColumnKind)),
        Column::text("ceiling", tr(locale, Msg::ColumnCeiling)),
        Column::text("category", tr(locale, Msg::ColumnDataCategory)),
        Column::text("by", tr(locale, Msg::ColumnDeployedBy)),
        Column::text("time", tr(locale, Msg::ColumnTime)).sortable(),
    ];
    let caption = tr(locale, Msg::Deployments);
    let rows = page
        .deployments
        .iter()
        .map(|deployment| deployment_row(locale, &columns, deployment));
    let body = if page.deployments.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoDeployments)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let pager = offset_pager(
        locale,
        (paging, page.deployments.len()),
        (Msg::DeploymentsPager, Msg::NounDeployments),
        ("deployments", DEPLOYMENTS),
        &sorted.fields,
    );
    let content = stack_at(
        Gap::Loose,
        heading(locale, Msg::Deployments, tr(locale, Msg::DeploymentsLead))
            .then(card(tr(locale, Msg::AutomationPolicy), policy))
            .then(data_table(
                DataTable::new(&caption, &columns, body)
                    .with_shape(Shape::Wide)
                    .with_sorting(sorted.sorting(DEPLOYMENTS, &size(paging))),
            ))
            .then(pager),
    );
    framed_page(&visit, Drawn::new(caption, content))
}

/// The automation policy in force: the deployment switch of the
/// `automation` group, with the way to its settings page.
fn policy(locale: &Locale, groups: &[ferrotask_operator_api::settings::change::Current]) -> Html {
    let switch = groups
        .iter()
        .find(|current| current.group == Group::Automation.name())
        .map(|current| typed(Group::Automation, current.value.get()));
    let shown = match switch {
        Some(Ok(GroupValue::Automation(automation))) if automation.unattended_clinical => {
            state(Mark::Warn, tr(locale, Msg::SwitchOn), None)
        }
        Some(Ok(GroupValue::Automation(_))) => state(Mark::Off, tr(locale, Msg::SwitchOff), None),
        _ => state(Mark::Bad, tr(locale, Msg::ValueUnread), None),
    };
    definitions(vec![(tr(locale, Msg::UnattendedClinical), shown)]).then(link_button(
        crate::paths::setting(Group::Automation.name()),
        Variant::Secondary,
        None,
        tr(locale, Msg::ShowSetting),
    ))
}

/// The row of one deployment.
fn deployment_row(locale: &Locale, columns: &[Column; 8], deployment: &DeploymentSummary) -> Html {
    let [_, version, definition, kind, ceiling, category, by, time] = columns;
    Html::raw(format!(
        "<tr>{}{}{}{}{}{}{}{}</tr>",
        title_cell(None, None, Html::text(&deployment.uid), None),
        cell(version, Html::text(deployment.version.to_string())),
        cell(definition, Html::text(&deployment.definition)),
        cell(kind, Html::text(tr(locale, kind_name(deployment.kind)))),
        cell(
            ceiling,
            or_none(
                locale,
                deployment.automation_ceiling.clone().unwrap_or_default()
            )
        ),
        cell(category, Html::text(&deployment.data_category)),
        cell(by, Html::text(&deployment.deployed_by)),
        cell(time, Html::text(&deployment.deployed_time)),
    ))
}

/// `GET` and `POST /queues`: the depth of every work queue and the
/// scheduler's health, with the page of the waiting commit points the
/// pager names.
pub async fn queues(visit: Visit, Form(asked): Form<Paged>) -> Response {
    let locale = visit.locale();
    let (paging, offset) = asked.window();
    let client = visit.state().ferrotask();
    let report = match client.queues(&visit.token).await {
        Ok(report) => report,
        Err(error) => return refused(&visit, &error),
    };
    let waiting = match client
        .commit_points(&visit.token, offset, paging.size)
        .await
    {
        Ok(page) => page,
        Err(error) => return refused(&visit, &error),
    };
    let lead = crate::locale::tr_with(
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
    let content = stack_at(
        Gap::Loose,
        heading(locale, Msg::Queues, lead)
            .then(queue_cards(locale, &report))
            .then(waiting_table(locale, &waiting.commit_points))
            .then(pager),
    );
    framed_page(&visit, Drawn::new(tr(locale, Msg::Queues), content))
}

/// The commit points in `commit pending` or `held`, each with the CDR's
/// status, the typed refusal class and the request id of its last attempt
/// and never an error body (`docs/architecture.md` sections 9.1 and 25.8).
fn waiting_table(locale: &Locale, points: &[WaitingCommit]) -> Html {
    let columns = [
        Column::text("point", tr(locale, Msg::ColumnPoint)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("template", tr(locale, Msg::ColumnTemplate)),
        Column::text("attempts", tr(locale, Msg::ColumnAttempts)),
        Column::text("status", tr(locale, Msg::ColumnCdrStatus)),
        Column::text("class", tr(locale, Msg::ColumnRefusalClass)),
        Column::text("request", tr(locale, Msg::ColumnRequestId)),
        Column::text("next", tr(locale, Msg::NextAttempt)),
    ];
    let [_, state, template, attempts, status, class, request, next] = &columns;
    let rows = points.iter().map(|point| {
        let shown = match point.state {
            WaitingState::CommitPending => Msg::CommitPending,
            WaitingState::Held => Msg::CommitHeld,
        };
        Html::raw(format!(
            "<tr>{}{}{}{}{}{}{}{}</tr>",
            title_cell(None, None, Html::text(&point.commit_id), None),
            cell(state, Html::text(tr(locale, shown))),
            cell(template, Html::text(&point.template_id)),
            cell(attempts, Html::text(point.attempts.to_string())),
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
                next,
                or_none(locale, point.next_attempt.clone().unwrap_or_default())
            ),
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

/// One card per queue and the scheduler's.
fn queue_cards(locale: &Locale, report: &QueueReport) -> Html {
    let at = |value: &Option<String>| or_none(locale, value.clone().unwrap_or_default());
    let commits = &report.commit_points;
    let scheduler = &report.scheduler;
    let commit_card = card(
        tr(locale, Msg::CommitPoints),
        definitions(vec![
            (tr(locale, Msg::CommitIntent), count(commits.intent)),
            (
                tr(locale, Msg::CommitPending),
                concern(commits.commit_pending),
            ),
            (tr(locale, Msg::CommitHeld), concern(commits.held)),
            (tr(locale, Msg::NextAttempt), at(&commits.next_attempt)),
        ])
        .then(link_button(
            String::from(HALTS),
            Variant::Secondary,
            None,
            tr(locale, Msg::ShowHeld),
        )),
    );
    let dispatch = &report.dispatch;
    let dispatch_card = card(
        tr(locale, Msg::DispatchLane),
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
    let outbound = card(
        tr(locale, Msg::Outbound),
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
    let scheduler_card = card(
        tr(locale, Msg::Scheduler),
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

/// `GET` and `POST /rates`: the acceptance and override rates per decision
/// module, in the order the sortable headers post.
pub async fn rates(visit: Visit, Form(asked): Form<Paged>) -> Response {
    let locale = visit.locale();
    let sorted = asked.sorted::<RateKey>();
    let page = match visit
        .state()
        .ferrotask()
        .rates(&visit.token, sorted.asked)
        .await
    {
        Ok(page) => page,
        Err(error) => return refused(&visit, &error),
    };
    let columns = [
        Column::text("definition", tr(locale, Msg::ColumnDefinition)).sortable(),
        Column::text("hash", tr(locale, Msg::ColumnContentHash)),
        Column::text("cards", tr(locale, Msg::ColumnCards)).sortable(),
        Column::text("accepted", tr(locale, Msg::ColumnAccepted)).sortable(),
        Column::text("overridden", tr(locale, Msg::ColumnOverridden)).sortable(),
    ];
    let caption = tr(locale, Msg::Rates);
    let body = if page.artefacts.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoRates)))
    } else {
        Body::Rows(Html::join(
            page.artefacts
                .iter()
                .map(|rate| rate_row(locale, &columns, rate)),
        ))
    };
    let content = stack_at(
        Gap::Loose,
        heading(locale, Msg::Rates, tr(locale, Msg::RatesLead)).then(data_table(
            DataTable::new(&caption, &columns, body)
                .with_shape(Shape::Wide)
                .with_sorting(sorted.sorting(RATES, &[])),
        )),
    );
    framed_page(&visit, Drawn::new(caption, content))
}

/// The whole percent `part` is of `cards`, `None` when no card was issued.
fn percent(part: i64, cards: i64) -> Option<i64> {
    part.checked_mul(100)?.checked_div(cards)
}

/// A rate with its count, marked as the rubber-stamping signal at 95 % and
/// over.
fn rate(locale: &Locale, part: i64, cards: i64) -> Html {
    match percent(part, cards) {
        // NOTE: docs/architecture.md section 10.5: a rate near 100 % is the rubber-stamping
        // signal; 95 % as the mark's threshold is no specification's: our own design.
        Some(whole) => state(
            if whole >= 95 {
                Mark::Warn
            } else {
                Mark::Neutral
            },
            crate::locale::tr_with(
                locale,
                Msg::RateOf,
                &[
                    ("count", part.to_string().as_str().into()),
                    ("value", whole.to_string().as_str().into()),
                ],
            ),
            None,
        ),
        None => or_none(locale, String::new()),
    }
}

/// The row of one artefact's rates.
fn rate_row(locale: &Locale, columns: &[Column; 5], artefact: &ArtefactRate) -> Html {
    let [_, hash, cards, accepted, overridden] = columns;
    Html::raw(format!(
        "<tr>{}{}{}{}{}</tr>",
        title_cell(None, None, Html::text(&artefact.definition), None),
        cell(hash, Html::text(&artefact.content_hash)),
        cell(cards, count(artefact.cards)),
        cell(accepted, rate(locale, artefact.accepted, artefact.cards)),
        cell(
            overridden,
            rate(locale, artefact.overridden, artefact.cards)
        ),
    ))
}

/// `GET` and `POST /audit`: the page of the operator actions the pager
/// names, newest first unless the sortable headers post another order.
pub async fn audit(visit: Visit, Form(asked): Form<Paged>) -> Response {
    let locale = visit.locale();
    let (paging, offset) = asked.window();
    let sorted = asked.sorted::<ActionKey>();
    let page = match visit
        .state()
        .ferrotask()
        .actions(&visit.token, sorted.asked, offset, paging.size)
        .await
    {
        Ok(page) => page,
        Err(error) => return refused(&visit, &error),
    };
    let columns = [
        Column::text("sequence", tr(locale, Msg::ColumnSequence)).sortable(),
        Column::text("time", tr(locale, Msg::ColumnTime)),
        Column::text("type", tr(locale, Msg::ColumnEntryType)),
        Column::text("signing_role", tr(locale, Msg::ColumnSigningRole)).sortable(),
        Column::text("actor", tr(locale, Msg::ColumnActor)),
        Column::text("step", tr(locale, Msg::ColumnStep)),
        Column::text("touched", tr(locale, Msg::ColumnTouched)),
    ];
    let caption = tr(locale, Msg::Audit);
    let body = if page.actions.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoActions)))
    } else {
        Body::Rows(Html::join(
            page.actions
                .iter()
                .map(|action| action_row(locale, &columns, action)),
        ))
    };
    let pager = offset_pager(
        locale,
        (paging, page.actions.len()),
        (Msg::AuditPager, Msg::NounActions),
        ("audit", AUDIT),
        &sorted.fields,
    );
    let content = stack_at(
        Gap::Loose,
        heading(locale, Msg::Audit, tr(locale, Msg::AuditLead))
            .then(data_table(
                DataTable::new(&caption, &columns, body)
                    .with_shape(Shape::Wide)
                    .with_sorting(sorted.sorting(AUDIT, &size(paging))),
            ))
            .then(pager),
    );
    framed_page(&visit, Drawn::new(caption, content))
}

/// The row of one operator action.
fn action_row(locale: &Locale, columns: &[Column; 7], action: &OperatorAction) -> Html {
    let [_, time, entry_type, signing, actor, step, touched] = columns;
    let what = [
        (Msg::TouchedArtefact, &action.artefact),
        (Msg::TouchedDeployment, &action.deployment),
        (Msg::TouchedGroup, &action.group),
        (Msg::TouchedHalt, &action.scope),
    ]
    .into_iter()
    .filter_map(|(words, value)| {
        value
            .as_ref()
            .map(|value| crate::locale::tr_with(locale, words, &[("value", value.clone().into())]))
    })
    .collect::<Vec<_>>()
    .join(", ");
    Html::raw(format!(
        "<tr>{}{}{}{}{}{}{}</tr>",
        title_cell(None, None, Html::text(action.sequence.to_string()), None),
        cell(time, Html::text(&action.made_at)),
        cell(entry_type, Html::text(&action.entry_type)),
        cell(signing, Html::text(&action.signing_role)),
        cell(
            actor,
            or_none(locale, action.actor.clone().unwrap_or_default())
        ),
        cell(
            step,
            or_none(locale, action.step.clone().unwrap_or_default())
        ),
        cell(touched, or_none(locale, what)),
    ))
}
