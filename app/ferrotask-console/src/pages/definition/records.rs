// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Approvals and Automation tabs of an artefact's page.
//!
//! Approvals holds the approval records and the forms the approval state
//! offers; Automation the load report of the automation policy and the
//! grants (`docs/architecture.md` sections 10.2 and 10.3).

use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::refusal::{Issue, Severity, issue_list};
use ferrohealth_ui::view::surface::or_none;
use ferrotask_operator_api::artefact::{ApprovalRecord, Handled, Handling, LoadReport};

use super::{Read, Refusal};
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::approvals::cards;
use crate::pages::operations::part;

/// The Approvals tab: the approval records, then the approval of a draft
/// artefact or the retirement of an approved one.
pub(super) fn approvals(locale: &Locale, read: &Read<'_>, kept: Option<&Refusal>) -> Html {
    let forms = read.artefact.map_or_else(Html::empty, |artefact| {
        cards::approval_forms(locale, read.id, artefact, read.report, kept)
    });
    part(
        locale,
        tr(locale, Msg::ApprovalRecords),
        None,
        records_table(locale, read.records),
    )
    .then(forms)
}

/// The Automation tab: the load report, the grants in force and the grant
/// an approved artefact offers.
pub(super) fn automation(locale: &Locale, read: &Read<'_>, kept: Option<&Refusal>) -> Html {
    let forms = read.artefact.map_or_else(Html::empty, |artefact| {
        cards::automation_forms(locale, read.id, artefact, (read.records, read.report), kept)
    });
    report_view(locale, read.report).then(forms)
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
const fn handling_name(handling: Handling) -> Msg {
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
    let title = tr(locale, Msg::LoadReport);
    if !report.refusals.is_empty() {
        let issues: Vec<Issue> = report
            .refusals
            .iter()
            .map(|refusal| Issue::new(Severity::Error, tr(locale, Msg::FieldRefused)).text(refusal))
            .collect();
        return part(
            locale,
            title,
            None,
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
    part(
        locale,
        title.clone(),
        None,
        data_table(DataTable::new(&title, &columns, body).with_shape(Shape::Wide)),
    )
    .then(part(
        locale,
        tr(locale, Msg::GrantableActions),
        None,
        or_none(locale, report.a2b.join(", ")),
    ))
}
