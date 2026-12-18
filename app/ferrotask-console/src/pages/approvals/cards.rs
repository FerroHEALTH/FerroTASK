// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The forms of an artefact's Approvals and Automation tabs in its approval
//! state, each a part of the tab's panel, a refused field drawn with its
//! error under it.

use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::form::{Field, chip_choices};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::surface::card_action;
use ferrotask_operator_api::artefact::{
    ApprovalRecord, ApprovalState, Artefact, Grant, LoadReport,
};
use ferrotask_operator_api::artefact_change::{Art9Ground, Art22Ground};
use ferrotask_operator_api::settings::schema::ArtefactKind;

use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::definition::{Refusal, field_error};
use crate::pages::operations::part;
use crate::pages::{form, hidden, select_input, submit, text_input};
use crate::paths::{ArtefactChange, artefact_change, artefact_compare};

use super::{RETIREMENT_REASON, RETIREMENT_RISK, confirmations, grantable, in_force};

/// Returns the forms of the Approvals tab of the artefact `id`.
///
/// A draft offers its approval and an approved one its retirement, the
/// fields a refused form posted drawn again from `kept`. A retired artefact
/// offers none.
#[must_use]
pub fn approval_forms(
    locale: &Locale,
    id: &str,
    artefact: &Artefact,
    report: &LoadReport,
    kept: Option<&Refusal>,
) -> Html {
    match artefact.approval_state {
        ApprovalState::Draft => approval_part(locale, id, report, kept),
        ApprovalState::Approved => retirement_part(locale, id, kept),
        ApprovalState::Retired => Html::empty(),
    }
}

/// Returns the forms of the Automation tab of the artefact `id`: the grant
/// of an approved artefact and the withdrawal of each grant in force.
#[must_use]
pub fn automation_forms(
    locale: &Locale,
    id: &str,
    artefact: &Artefact,
    (records, report): (&[ApprovalRecord], &LoadReport),
    kept: Option<&Refusal>,
) -> Html {
    match artefact.approval_state {
        ApprovalState::Approved => grant_part(locale, id, artefact.kind, report, kept)
            .then(withdrawals(locale, id, &in_force(records))),
        ApprovalState::Draft | ApprovalState::Retired => Html::empty(),
    }
}

/// The value `kept` holds for the field `name`, empty when none.
fn value<'a>(kept: Option<&'a Refusal>, name: &str) -> &'a str {
    kept.and_then(|kept| kept.kept(name)).unwrap_or_default()
}

/// A text field `id` named `name` labelled `label`, holding the value
/// `kept` holds for it and its error when `kept` refused it.
fn line(locale: &Locale, (id, name): (&str, &str), label: Msg, kept: Option<&Refusal>) -> Html {
    let error = field_error(locale, kept, (id, name));
    let invalid = error.is_some();
    let field = Field::new(id, tr(locale, label));
    let field = match error {
        Some(error) => field.after(error),
        None => field,
    };
    field.view(text_input(id, name, value(kept, name), (true, invalid)))
}

/// `choices` with the error `kept` names on the field `name` after them.
fn checked(
    locale: &Locale,
    choices: Html,
    (id, name): (&str, &str),
    kept: Option<&Refusal>,
) -> Html {
    choices.then(field_error(locale, kept, (id, name)).unwrap_or_else(Html::empty))
}

/// The approval form of a draft artefact.
fn approval_part(locale: &Locale, id: &str, report: &LoadReport, kept: Option<&Refusal>) -> Html {
    let chips = confirmations(report)
        .iter()
        .map(|each| (each.key(), each.words()))
        .collect::<Vec<_>>();
    let confirm = if chips.is_empty() {
        Html::empty()
    } else {
        checked(
            locale,
            chip_choices("confirmed", tr(locale, Msg::ConfirmClasses), chips, &[]),
            ("confirmed", "confirmed"),
            kept,
        )
    };
    part(
        locale,
        tr(locale, Msg::ApproveTitle),
        Some(card_action(
            artefact_compare(id),
            tr(locale, Msg::CompareReview),
        )),
        form(
            &artefact_change(id, ArtefactChange::Approval),
            confirm
                .then(line(
                    locale,
                    ("approval-reason", "reason"),
                    Msg::Reason,
                    kept,
                ))
                .then(line(
                    locale,
                    ("approval-risk", "risk_reference"),
                    Msg::RiskReference,
                    kept,
                ))
                .then(submit(Variant::Primary, &tr(locale, Msg::Approve), None)),
        ),
    )
}

/// The grant form of an approved artefact of `kind`.
fn grant_part(
    locale: &Locale,
    id: &str,
    kind: ArtefactKind,
    report: &LoadReport,
    kept: Option<&Refusal>,
) -> Html {
    let covers = match kind {
        ArtefactKind::Cds => {
            let outputs = grantable(report)
                .into_iter()
                .map(|output| (output.clone(), output))
                .collect::<Vec<_>>();
            if outputs.is_empty() {
                return Html::empty();
            }
            checked(
                locale,
                chip_choices("covered", tr(locale, Msg::GrantOutputs), outputs, &[]),
                ("covered", "covered"),
                kept,
            )
        }
        ArtefactKind::Tp => {
            let error = field_error(locale, kept, ("grant-tasks", "covered"));
            let invalid = error.is_some();
            Field::new("grant-tasks", tr(locale, Msg::GrantTasks))
                .help(tr(locale, Msg::GrantTasksHelp))
                .after(error.unwrap_or_else(Html::empty))
                .view(text_input(
                    "grant-tasks",
                    "tasks",
                    value(kept, "tasks"),
                    (true, invalid),
                ))
        }
    };
    let mut art22 = vec![("", tr(locale, Msg::NoChoice))];
    art22.extend(
        Art22Ground::ALL
            .iter()
            .map(|ground| (ground.as_str(), tr(locale, art22_words(*ground)))),
    );
    let mut art9 = vec![("", tr(locale, Msg::NoChoice))];
    art9.extend(
        Art9Ground::ALL
            .iter()
            .map(|ground| (ground.as_str(), tr(locale, art9_words(*ground)))),
    );
    let ground = |(id, name): (&str, &str), label: Msg, options: &[(&str, String)]| {
        Field::new(id, tr(locale, label))
            .after(field_error(locale, kept, (id, name)).unwrap_or_else(Html::empty))
            .view(select_input(id, name, options, value(kept, name)))
    };
    let basis = ground(("grant-art22", "art22"), Msg::Art22Ground, &art22)
        .then(ground(("grant-art9", "art9"), Msg::Art9Ground, &art9))
        .then(line(
            locale,
            ("grant-measures", "measures_reference"),
            Msg::MeasuresReference,
            kept,
        ))
        .then(line(
            locale,
            ("grant-assessment", "assessment_reference"),
            Msg::AssessmentReference,
            kept,
        ));
    part(
        locale,
        tr(locale, Msg::GrantTitle),
        None,
        form(
            &artefact_change(id, ArtefactChange::Grant),
            covers
                .then(basis)
                .then(line(locale, ("grant-reason", "reason"), Msg::Reason, kept))
                .then(line(
                    locale,
                    ("grant-risk", "risk_reference"),
                    Msg::RiskReference,
                    kept,
                ))
                .then(submit(
                    Variant::Primary,
                    &tr(locale, Msg::RecordGrantAction),
                    None,
                )),
        ),
    )
}

/// The retirement form of an approved artefact.
fn retirement_part(locale: &Locale, id: &str, kept: Option<&Refusal>) -> Html {
    part(
        locale,
        tr(locale, Msg::RetireTitle),
        None,
        notice_text(Tone::Warn, Announce::Status, tr(locale, Msg::RetireLead)).then(form(
            &artefact_change(id, ArtefactChange::Retirement),
            line(
                locale,
                ("retirement-reason", RETIREMENT_REASON),
                Msg::Reason,
                kept,
            )
            .then(line(
                locale,
                ("retirement-risk", RETIREMENT_RISK),
                Msg::RiskReference,
                kept,
            ))
            .then(submit(
                Variant::Danger,
                &tr(locale, Msg::RetireVersion),
                None,
            )),
        )),
    )
}

/// The words of an Art 22(2) ground.
const fn art22_words(ground: Art22Ground) -> Msg {
    match ground {
        Art22Ground::Contract => Msg::Art22Contract,
        Art22Ground::Law => Msg::Art22Law,
        Art22Ground::ExplicitConsent => Msg::Art22ExplicitConsent,
    }
}

/// The words of an Art 9(2) ground.
const fn art9_words(ground: Art9Ground) -> Msg {
    match ground {
        Art9Ground::ExplicitConsent => Msg::Art9ExplicitConsent,
        Art9Ground::SubstantialPublicInterest => Msg::Art9SubstantialPublicInterest,
    }
}

/// The grants in force, each with the form that withdraws it.
fn withdrawals(locale: &Locale, id: &str, grants: &[&Grant]) -> Html {
    let columns = [
        Column::text("grant", tr(locale, Msg::ColumnRecord)),
        Column::text("covers", tr(locale, Msg::ColumnCovers)),
        Column::text("withdraw", tr(locale, Msg::ColumnWithdraw)),
    ];
    let [_, covers, withdraw] = &columns;
    let rows = grants.iter().enumerate().map(|(at, grant)| {
        let reason_id = format!("withdraw-reason-{at}");
        Html::raw(format!(
            "<tr>{}{}{}</tr>",
            title_cell(None, None, Html::text(&grant.uid), None),
            cell(
                covers,
                Html::text(
                    grant
                        .outputs
                        .iter()
                        .chain(&grant.tasks)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            ),
            cell(
                withdraw,
                form(
                    &artefact_change(id, ArtefactChange::Withdrawal),
                    hidden("grant", &grant.uid)
                        .then(line(locale, (&reason_id, "reason"), Msg::Reason, None))
                        .then(submit(
                            Variant::Danger,
                            &tr(locale, Msg::WithdrawGrant),
                            None
                        ))
                )
            ),
        ))
    });
    let body = if grants.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoGrantInForce)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let caption = tr(locale, Msg::GrantsInForce);
    part(
        locale,
        caption.clone(),
        None,
        data_table(DataTable::new(&caption, &columns, body)),
    )
}
