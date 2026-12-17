// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval, the grants and their withdrawal on an artefact's page
//! (`docs/architecture.md` sections 10.2, 11.1 and 12).
//!
//! A draft artefact is approved by a person who confirms the action class
//! of every output and operation its load report names; an approved one is
//! granted for the `score` outputs of a module or the task priorities of a
//! work plan definition, with the controller's recorded basis; a grant in
//! force is withdrawn under `If-Match` on its tag; an approved one is
//! retired with its reason and risk reference and stays readable (section
//! 25.10). The server holds the second-person rule: the approver is no
//! author the artefact names, no uploader and no deployer, and holds the
//! clinical approver role (sections 10.2 and 11.5); the console draws its
//! refusal with its code.

use std::collections::BTreeMap;

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::form::{Field, Posted, chip_choices};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::surface::card;
use ferrotask_operator_api::artefact::{
    ApprovalRecord, ApprovalState, Artefact, Grant, Handling, LoadReport,
};
use ferrotask_operator_api::artefact_change::{
    ApprovalPost, Approve, Art9Ground, Art22Ground, Basis, ConfirmedOperation, Enable, Retire,
    Withdraw,
};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;

use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::artefacts::{Refusal, answer, draw};
use crate::pages::{Done, form, hidden, refused, select_input, submit, text_input};
use crate::paths::{ArtefactChange, artefact_change};
use crate::server::visit::Visit;

/// One action class an approver confirms: an output's or an operation's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmation {
    /// The output `name` of class `class`.
    Output {
        /// The output's name.
        name: String,
        /// Its declared class.
        class: String,
    },
    /// The operation `service/operation` of class `class`.
    Operation {
        /// `SYSTEM_CALL.service`.
        service: String,
        /// `SYSTEM_CALL.operation`.
        operation: String,
        /// Its declared class.
        class: String,
    },
}

impl Confirmation {
    /// The value its chip posts.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Output { name, .. } => format!("output:{name}"),
            Self::Operation {
                service, operation, ..
            } => format!("operation:{service}/{operation}"),
        }
    }

    /// The words its chip shows: the element and its class.
    fn words(&self) -> String {
        match self {
            Self::Output { name, class } => format!("{name}: {class}"),
            Self::Operation {
                service,
                operation,
                class,
            } => format!("{service}/{operation}: {class}"),
        }
    }
}

/// Every class an approval confirms: each output and each dispatch to an
/// operation the load `report` names with its declared class.
#[must_use]
pub fn confirmations(report: &LoadReport) -> Vec<Confirmation> {
    let outputs = report.outputs.iter().filter_map(|handled| {
        Some(Confirmation::Output {
            name: handled.output.clone()?,
            class: handled.class.clone()?,
        })
    });
    let operations = report.dispatches.iter().filter_map(|handled| {
        let (service, operation) = handled.operation.as_deref()?.split_once('/')?;
        Some(Confirmation::Operation {
            service: service.to_owned(),
            operation: operation.to_owned(),
            class: handled.class.clone()?,
        })
    });
    outputs.chain(operations).collect()
}

/// The approval of `confirmed`, every class the report names, with its
/// reason and risk reference.
#[must_use]
pub fn approval(confirmed: &[Confirmation], reason: &str, risk_reference: &str) -> Approve {
    let mut outputs = BTreeMap::new();
    let mut operations = Vec::new();
    for each in confirmed {
        match each {
            Confirmation::Output { name, class } => {
                outputs.insert(name.clone(), class.clone());
            }
            Confirmation::Operation {
                service,
                operation,
                class,
            } => operations.push(ConfirmedOperation {
                service: service.clone(),
                operation: operation.clone(),
                class: class.clone(),
            }),
        }
    }
    Approve {
        outputs,
        operations,
        reason: reason.to_owned(),
        risk_reference: risk_reference.to_owned(),
    }
}

/// The outputs of a module a grant may cover: those the load `report`
/// hands to A2b (section 10.3).
#[must_use]
pub fn grantable(report: &LoadReport) -> Vec<String> {
    report
        .outputs
        .iter()
        .filter(|handled| handled.handling == Handling::Grantable)
        .filter_map(|handled| handled.output.clone())
        .collect()
}

/// The grants in force among `records`: each enabled grant no withdrawal
/// names.
#[must_use]
pub fn in_force(records: &[ApprovalRecord]) -> Vec<&Grant> {
    let withdrawn: Vec<&str> = records
        .iter()
        .filter_map(|record| match record {
            ApprovalRecord::Withdrawal(withdrawal) => withdrawal.withdraws.as_deref(),
            ApprovalRecord::Approval(_) | ApprovalRecord::Grant(_) => None,
        })
        .collect();
    records
        .iter()
        .filter_map(|record| match record {
            ApprovalRecord::Grant(grant)
                if grant.state == "enabled" && !withdrawn.contains(&grant.uid.as_str()) =>
            {
                Some(grant)
            }
            ApprovalRecord::Approval(_)
            | ApprovalRecord::Grant(_)
            | ApprovalRecord::Withdrawal(_) => None,
        })
        .collect()
}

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

/// The reason and risk reference fields of an approval and a grant.
const ROW_FIELDS: (&str, &str) = ("reason", "risk_reference");

/// The field of a retirement's reason, apart from the grant's on the same page.
const RETIREMENT_REASON: &str = "retirement_reason";

/// The field of a retirement's risk reference.
const RETIREMENT_RISK: &str = "retirement_risk_reference";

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
    card(
        tr(locale, Msg::ApproveTitle),
        form(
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
        ),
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

/// The value posted as `name`, trimmed, empty when none is.
fn posted<'a>(form: &'a Posted, name: &str) -> &'a str {
    form.field(name).map_or("", str::trim)
}

/// Every value posted as `name`.
fn posted_all<'a>(form: &'a Posted, name: &str) -> Vec<&'a str> {
    form.fields()
        .iter()
        .filter(|(field, _)| field == name)
        .map(|(_, value)| value.as_str())
        .collect()
}

/// The fields `names` of `form`, kept for a page drawn again.
fn keep(form: &Posted, names: &[&'static str]) -> Vec<(&'static str, String)> {
    names
        .iter()
        .map(|name| (*name, posted(form, name).to_owned()))
        .collect()
}

/// The refusal of a row that records nothing in its reason field `reason`
/// or its risk reference field `risk`.
fn unrecorded(fields: &Posted, (reason, risk): (&'static str, &'static str)) -> Option<Refusal> {
    if posted(fields, reason).is_empty() {
        Some(Refusal::field(reason, Msg::ReasonRequired))
    } else if posted(fields, risk).is_empty() {
        Some(Refusal::field(risk, Msg::RiskReferenceRequired))
    } else {
        None
    }
}

/// Posts `row` to the approval records of the artefact `id` and answers
/// with `done` when it took, or with the refusal `words` name and the
/// fields `kept`.
async fn post(
    visit: &Visit,
    id: &str,
    row: &ApprovalPost,
    (done, words): (Done, Msg),
    kept: Vec<(&'static str, String)>,
) -> Response {
    let result = visit
        .state()
        .ferrotask()
        .post_approval(&visit.token, id, row)
        .await;
    answer(visit, id, result.map(|()| done), words, kept).await
}

/// `POST /definitions/{id}/approval`: approves the draft artefact once
/// every class its load report names is confirmed.
pub async fn approve(visit: Visit, Path(id): Path<String>, body: String) -> Response {
    let fields = Posted::read(&body);
    let kept = keep(&fields, &["reason", "risk_reference"]);
    let client = visit.state().ferrotask();
    let report = match client.load_report(&visit.token, &id).await {
        Ok(report) => report,
        Err(error) => return refused(&visit, &error),
    };
    let named = confirmations(&report);
    let ticked = posted_all(&fields, "confirmed");
    let refusal = if named
        .iter()
        .all(|each| ticked.contains(&each.key().as_str()))
    {
        unrecorded(&fields, ROW_FIELDS)
    } else {
        Some(Refusal::field("confirmed", Msg::ConfirmEveryClass))
    };
    if let Some(refusal) = refusal {
        return draw(&visit, &id, Some(refusal.keeping(kept))).await;
    }
    let row = ApprovalPost::Approval(approval(
        &named,
        posted(&fields, "reason"),
        posted(&fields, "risk_reference"),
    ));
    post(
        &visit,
        &id,
        &row,
        (Done::Recorded, Msg::ApprovalRefused),
        kept,
    )
    .await
}

/// `POST /definitions/{id}/grant`: records an A2b grant on the approved
/// artefact for the outputs or tasks the form names, with the basis it
/// records.
pub async fn grant(visit: Visit, Path(id): Path<String>, body: String) -> Response {
    let fields = Posted::read(&body);
    let kept = keep(
        &fields,
        &[
            "tasks",
            "art22",
            "art9",
            "measures_reference",
            "assessment_reference",
            "reason",
            "risk_reference",
        ],
    );
    let outputs: Vec<String> = posted_all(&fields, "covered")
        .into_iter()
        .map(str::to_owned)
        .collect();
    let tasks: Vec<String> = posted(&fields, "tasks")
        .split(',')
        .map(str::trim)
        .filter(|task| !task.is_empty())
        .map(str::to_owned)
        .collect();
    let art22 = Art22Ground::ALL
        .into_iter()
        .find(|ground| ground.as_str() == posted(&fields, "art22"));
    let art9 = Art9Ground::ALL
        .into_iter()
        .find(|ground| ground.as_str() == posted(&fields, "art9"));
    let refusal = if outputs.is_empty() && tasks.is_empty() {
        Some(Refusal::field("covered", Msg::GrantCoversNothing))
    } else if art22.is_none() && !posted(&fields, "art22").is_empty() {
        Some(Refusal::field("art22", Msg::GroundUnknown))
    } else if art9.is_none() && !posted(&fields, "art9").is_empty() {
        Some(Refusal::field("art9", Msg::GroundUnknown))
    } else {
        unrecorded(&fields, ROW_FIELDS)
    };
    if let Some(refusal) = refusal {
        return draw(&visit, &id, Some(refusal.keeping(kept))).await;
    }
    let reference =
        |name: &str| Some(posted(&fields, name).to_owned()).filter(|text| !text.is_empty());
    // NOTE: docs/architecture.md section 10.2: a basis member left out goes as
    // absent, so the server refuses the grant and the console guesses none.
    let row = ApprovalPost::Grant(Enable {
        outputs,
        tasks,
        reason: posted(&fields, "reason").to_owned(),
        risk_reference: posted(&fields, "risk_reference").to_owned(),
        basis: Basis {
            art22,
            art9,
            measures_reference: reference("measures_reference"),
            assessment_reference: reference("assessment_reference"),
        },
    });
    post(&visit, &id, &row, (Done::Granted, Msg::GrantRefused), kept).await
}

/// `POST /definitions/{id}/withdrawal`: withdraws the grant in force the
/// form names, with its reason.
pub async fn withdraw(visit: Visit, Path(id): Path<String>, body: String) -> Response {
    let fields = Posted::read(&body);
    let grant = posted(&fields, "grant");
    if grant.is_empty() {
        return draw(&visit, &id, Some(Refusal::field("grant", Msg::NoSuchGrant))).await;
    }
    if posted(&fields, "reason").is_empty() {
        return draw(
            &visit,
            &id,
            Some(Refusal::field("reason", Msg::ReasonRequired)),
        )
        .await;
    }
    let row = ApprovalPost::Withdrawal(Withdraw {
        grant: grant.to_owned(),
        reason: posted(&fields, "reason").to_owned(),
    });
    post(
        &visit,
        &id,
        &row,
        (Done::Ungranted, Msg::WithdrawalRefused),
        Vec::new(),
    )
    .await
}

/// `POST /definitions/{id}/retirement`: retires the approved artefact with
/// the reason and risk reference the form records.
pub async fn retire(visit: Visit, Path(id): Path<String>, body: String) -> Response {
    let fields = Posted::read(&body);
    let kept = keep(&fields, &[RETIREMENT_REASON, RETIREMENT_RISK]);
    if let Some(refusal) = unrecorded(&fields, (RETIREMENT_REASON, RETIREMENT_RISK)) {
        return draw(&visit, &id, Some(refusal.keeping(kept))).await;
    }
    let retirement = Retire {
        reason: posted(&fields, RETIREMENT_REASON).to_owned(),
        risk_reference: posted(&fields, RETIREMENT_RISK).to_owned(),
    };
    let result = visit
        .state()
        .ferrotask()
        .retire(&visit.token, &id, &retirement)
        .await;
    match result {
        // NOTE: no specification governs this: our own design (section 12): a retirement
        // refused for the role or a stale tag is drawn with its code and its fields kept.
        Err(CallError::Refused { status, codes, .. })
            if !codes.is_empty()
                && [StatusCode::FORBIDDEN, StatusCode::PRECONDITION_FAILED].contains(&status) =>
        {
            let refusal = Refusal {
                status,
                codes,
                field: None,
                words: Msg::RetirementRefused,
                kept,
            };
            draw(&visit, &id, Some(refusal)).await
        }
        result => {
            answer(
                &visit,
                &id,
                result.map(|()| Done::Retired),
                Msg::RetirementRefused,
                kept,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::artefact::{ApprovalRecord, Grant, Handled, Handling, LoadReport};

    use super::{Confirmation, approval, confirmations, grantable, in_force};

    fn report() -> LoadReport {
        LoadReport {
            outputs: vec![
                Handled {
                    path: String::from("/outputs/0"),
                    output: Some(String::from("synthetic_score")),
                    class: Some(String::from("score")),
                    operation: None,
                    handling: Handling::Grantable,
                },
                Handled {
                    path: String::from("/outputs/1"),
                    output: Some(String::from("synthetic_order")),
                    class: Some(String::from("order")),
                    operation: None,
                    handling: Handling::Attended,
                },
            ],
            dispatches: vec![Handled {
                path: String::from("/items/0"),
                output: None,
                class: Some(String::from("logistics")),
                operation: Some(String::from("synthetic_service/notify")),
                handling: Handling::Logistics,
            }],
            a2b: vec![String::from("score")],
            refusals: Vec::new(),
        }
    }

    fn grant(uid: &str, state: &str, withdraws: Option<&str>) -> Grant {
        Grant {
            uid: uid.to_owned(),
            artefact: String::from("ab12"),
            state: state.to_owned(),
            withdraws: withdraws.map(str::to_owned),
            outputs: vec![String::from("synthetic_score")],
            tasks: Vec::new(),
            approver: String::from("synthetic-approver"),
            at: String::from("2026-12-01T11:00:00Z"),
            reason: String::from("synthetic"),
            risk_reference: String::from("RISK-1"),
            art22: String::from("law"),
            art9: String::from("substantial_public_interest"),
            measures_reference: String::from("M-1"),
            assessment_reference: String::from("A-1"),
            templates: Vec::new(),
        }
    }

    #[test]
    fn an_approval_confirms_every_output_and_operation_with_its_declared_class() {
        let named = confirmations(&report());
        assert_eq!(3, named.len());
        assert_eq!(
            Confirmation::Operation {
                service: String::from("synthetic_service"),
                operation: String::from("notify"),
                class: String::from("logistics"),
            },
            named[2]
        );
        let approve = approval(&named, "synthetic reason", "RISK-1");
        assert_eq!(
            Some(&String::from("order")),
            approve.outputs.get("synthetic_order")
        );
        assert_eq!(1, approve.operations.len());
    }

    #[test]
    fn only_the_outputs_the_report_hands_to_a2b_are_grantable() {
        assert_eq!(vec![String::from("synthetic_score")], grantable(&report()));
    }

    #[test]
    fn a_withdrawn_grant_is_not_in_force() {
        let records = vec![
            ApprovalRecord::Grant(grant("grant-1", "enabled", None)),
            ApprovalRecord::Grant(grant("grant-2", "enabled", None)),
            ApprovalRecord::Withdrawal(grant("grant-3", "withdrawn", Some("grant-1"))),
        ];
        let force: Vec<&str> = in_force(&records)
            .into_iter()
            .map(|grant| grant.uid.as_str())
            .collect();
        assert_eq!(vec!["grant-2"], force);
    }
}
