// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The History tab of an artefact's page.
//!
//! It lists the other loaded versions of the artefact, latest first, and
//! the dated records of this version: its upload and each approval, grant
//! and withdrawal (`docs/architecture.md` sections 10.2 and 12).
//!
//! A version is read at the REST listing with the person's token, by the
//! `list_definitions` filters that select one artefact (PROC 2.0.0 draft,
//! "Definition operations"). A record's reason is not drawn.

use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::surface::card_action;
use ferrohealth_ui::view::timeline::{Event, timeline};
use ferrotask_operator_api::artefact::{ApprovalRecord, Artefact, Grant};

use super::Read;
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::artefacts::approval_state;
use crate::pages::compare::versions;
use crate::pages::operations::part;
use crate::paths::{artefact, artefact_compare};
use crate::server::visit::Visit;

/// Returns the History tab of the artefact `read` holds.
///
/// # Errors
///
/// The [`CallError`] of a listing of its versions the server refused.
pub(super) async fn tab(visit: &Visit, read: &Read<'_>) -> Result<Html, CallError> {
    let locale = visit.locale();
    let loaded = match versions::filters(read.id) {
        Some(filters) => {
            visit
                .state()
                .ferrotask()
                .every_artefact(&visit.token, &filters)
                .await?
        }
        None => Vec::new(),
    };
    let others = versions::others(
        read.id,
        loaded.iter().map(|artefact| artefact.declared_id.as_str()),
    );
    let listed: Vec<&Artefact> = others
        .into_iter()
        .filter_map(|other| loaded.iter().find(|each| each.declared_id == other))
        .collect();
    Ok(part(
        locale,
        tr(locale, Msg::OtherVersions),
        Some(card_action(
            artefact_compare(read.id),
            tr(locale, Msg::CompareReview),
        )),
        versions_table(locale, &listed),
    )
    .then(part(
        locale,
        tr(locale, Msg::VersionRecords),
        None,
        timeline(
            locale,
            tr(locale, Msg::VersionRecords),
            &events(locale, read),
        ),
    )))
}

/// The other versions, each linking to its page.
fn versions_table(locale: &Locale, listed: &[&Artefact]) -> Html {
    let columns = [
        Column::text("definition", tr(locale, Msg::ColumnDeclaredId)),
        Column::text("version", tr(locale, Msg::ColumnVersionLabel)),
        Column::text("state", tr(locale, Msg::ColumnState)),
        Column::text("uploaded", tr(locale, Msg::ColumnUploaded)),
    ];
    let [_, version, state, uploaded] = &columns;
    let rows = listed.iter().map(|other| {
        Html::raw(format!(
            "<tr>{}{}{}{}</tr>",
            title_cell(
                None,
                Some(&artefact(&other.declared_id)),
                Html::text(&other.declared_id),
                None
            ),
            cell(version, Html::text(&other.version_label)),
            cell(state, approval_state(locale, other.approval_state)),
            cell(uploaded, Html::text(&other.uploaded_at)),
        ))
    });
    let body = if listed.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoOtherVersion)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let caption = tr(locale, Msg::OtherVersions);
    data_table(DataTable::new(&caption, &columns, body).with_shape(Shape::Wide))
}

/// The dated records of the version: its upload and each row of its
/// approval record, each titled by what it covers, with who recorded it,
/// its state as the code and no reason.
fn events(locale: &Locale, read: &Read<'_>) -> Vec<Event> {
    let event = |(key, title): (String, String),
                 (at, kind, tone): (&str, Msg, Tone),
                 (actor, code): (Option<&str>, Option<&str>)| Event {
        key,
        at: at.to_owned(),
        kind: tr(locale, kind),
        code: code.map(str::to_owned),
        tone,
        actor: actor.map(str::to_owned),
        title,
        identifiers: Vec::new(),
        reason: None,
        body: None,
    };
    let uploaded = read.artefact.map(|artefact| {
        event(
            (String::from("uploaded"), artefact.version_label.clone()),
            (&artefact.uploaded_at, Msg::EventUploaded, Tone::Info),
            (None, None),
        )
    });
    let rows = read.records.iter().map(|record| match record {
        ApprovalRecord::Approval(approval) => event(
            (format!("approval-{}", approval.uid), approval.role.clone()),
            (&approval.at, Msg::RecordApproval, Tone::Ok),
            (Some(&approval.approver), Some(&approval.state)),
        ),
        ApprovalRecord::Grant(grant) => event(
            (format!("grant-{}", grant.uid), covered(grant)),
            (&grant.at, Msg::RecordGrant, Tone::Ok),
            (Some(&grant.approver), Some(&grant.state)),
        ),
        ApprovalRecord::Withdrawal(withdrawal) => event(
            (
                format!("withdrawal-{}", withdrawal.uid),
                covered(withdrawal),
            ),
            (&withdrawal.at, Msg::RecordWithdrawal, Tone::Warn),
            (Some(&withdrawal.approver), Some(&withdrawal.state)),
        ),
    });
    uploaded.into_iter().chain(rows).collect()
}

/// What a grant or its withdrawal covers: its outputs and tasks.
fn covered(grant: &Grant) -> String {
    grant
        .outputs
        .iter()
        .chain(&grant.tasks)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}
