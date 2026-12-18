// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The forms of an artefact's page in its approval state.

use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::form::{Field, chip_choices};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::surface::{Container, card, card_action, titled_panel};
use ferrotask_operator_api::artefact::{
    ApprovalRecord, ApprovalState, Artefact, Grant, LoadReport,
};
use ferrotask_operator_api::artefact_change::{Art9Ground, Art22Ground};
use ferrotask_operator_api::settings::schema::ArtefactKind;

use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::artefacts::Refusal;
use crate::pages::{form, hidden, select_input, submit, text_input};
use crate::paths::{ArtefactChange, artefact_change, artefact_compare};

use super::{RETIREMENT_REASON, RETIREMENT_RISK, confirmations, grantable, in_force};

/// Returns the forms of the artefact `id` in its approval state.
///
/// A draft offers its approval, and an approved one its grant, the
/// withdrawals and its retirement, the fields a refused form posted drawn
/// again from `kept`. A retired artefact offers none.
#[must_use]
pub fn forms(
    locale: &Locale,
    id: &str,
    artefact: &Artefact,
    (records, report): (&[ApprovalRecord], &LoadReport),
    kept: Option<&Refusal>,
) -> Html {
    match artefact.approval_state {
        ApprovalState::Draft => approval_card(locale, id, report, kept),
        ApprovalState::Approved => grant_card(locale, id, artefact.kind, report, kept)
            .then(withdrawals(locale, id, &in_force(records)))
            .then(retirement_card(locale, id, kept)),
        ApprovalState::Retired => Html::empty(),
    }
}

/// The value `kept` holds for the field `name`, empty when none.
fn value<'a>(kept: Option<&'a Refusal>, name: &str) -> &'a str {
    kept.and_then(|kept| kept.kept(name)).unwrap_or_default()
}

/// A text field `id` named `name` labelled `label`, holding `value`.
fn line(locale: &Locale, (id, name): (&str, &str), label: Msg, value: &str) -> Html {
    Field::new(id, tr(locale, label)).view(text_input(id, name, value, true))
}

/// The approval form of a draft artefact.
fn approval_card(locale: &Locale, id: &str, report: &LoadReport, kept: Option<&Refusal>) -> Html {
    let chips = confirmations(report)
        .iter()
        .map(|each| (each.key(), each.words()))
        .collect::<Vec<_>>();
    let confirm = if chips.is_empty() {
        Html::empty()
    } else {
        chip_choices("confirmed", tr(locale, Msg::ConfirmClasses), chips, &[])
    };
    titled_panel(
        tr(locale, Msg::ApproveTitle),
        card_action(artefact_compare(id), tr(locale, Msg::CompareReview)),
        Container::PanelBody.wrap(form(
            &artefact_change(id, ArtefactChange::Approval),
            confirm
                .then(line(
                    locale,
                    ("approval-reason", "reason"),
                    Msg::Reason,
                    value(kept, "reason"),
                ))
                .then(line(
                    locale,
                    ("approval-risk", "risk_reference"),
                    Msg::RiskReference,
                    value(kept, "risk_reference"),
                ))
                .then(submit(Variant::Primary, &tr(locale, Msg::Approve), None)),
        )),
    )
}

/// The grant form of an approved artefact of `kind`.
fn grant_card(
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
            chip_choices("covered", tr(locale, Msg::GrantOutputs), outputs, &[])
        }
        ArtefactKind::Tp => Field::new("grant-tasks", tr(locale, Msg::GrantTasks))
            .help(tr(locale, Msg::GrantTasksHelp))
            .view(text_input(
                "grant-tasks",
                "tasks",
                value(kept, "tasks"),
                true,
            )),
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
    let basis = Field::new("grant-art22", tr(locale, Msg::Art22Ground))
        .view(select_input(
            "grant-art22",
            "art22",
            &art22,
            value(kept, "art22"),
        ))
        .then(
            Field::new("grant-art9", tr(locale, Msg::Art9Ground)).view(select_input(
                "grant-art9",
                "art9",
                &art9,
                value(kept, "art9"),
            )),
        )
        .then(line(
            locale,
            ("grant-measures", "measures_reference"),
            Msg::MeasuresReference,
            value(kept, "measures_reference"),
        ))
        .then(line(
            locale,
            ("grant-assessment", "assessment_reference"),
            Msg::AssessmentReference,
            value(kept, "assessment_reference"),
        ));
    card(
        tr(locale, Msg::GrantTitle),
        form(
            &artefact_change(id, ArtefactChange::Grant),
            covers
                .then(basis)
                .then(line(
                    locale,
                    ("grant-reason", "reason"),
                    Msg::Reason,
                    value(kept, "reason"),
                ))
                .then(line(
                    locale,
                    ("grant-risk", "risk_reference"),
                    Msg::RiskReference,
                    value(kept, "risk_reference"),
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
fn retirement_card(locale: &Locale, id: &str, kept: Option<&Refusal>) -> Html {
    card(
        tr(locale, Msg::RetireTitle),
        notice_text(Tone::Warn, Announce::Status, tr(locale, Msg::RetireLead)).then(form(
            &artefact_change(id, ArtefactChange::Retirement),
            line(
                locale,
                ("retirement-reason", RETIREMENT_REASON),
                Msg::Reason,
                value(kept, RETIREMENT_REASON),
            )
            .then(line(
                locale,
                ("retirement-risk", RETIREMENT_RISK),
                Msg::RiskReference,
                value(kept, RETIREMENT_RISK),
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
                        .then(line(locale, (&reason_id, "reason"), Msg::Reason, ""))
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
    data_table(DataTable::new(&caption, &columns, body))
}
