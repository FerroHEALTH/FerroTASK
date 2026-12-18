// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The routes that post an approval, a grant, a withdrawal or a retirement.

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::view::form::Posted;
use ferrotask_operator_api::artefact_change::{
    ApprovalPost, Art9Ground, Art22Ground, Basis, Enable, Retire, Withdraw,
};
use http::StatusCode;

use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::pages::definition::{Refusal, answer, draw};
use crate::pages::{Done, refused};
use crate::paths::ArtefactTab;
use crate::server::visit::Visit;

use super::{RETIREMENT_REASON, RETIREMENT_RISK, approval, confirmations};

/// The reason and risk reference fields of an approval and a grant.
const ROW_FIELDS: (&str, &str) = ("reason", "risk_reference");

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
/// fields `kept`, on the tab that offers its form.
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
    let tab = match row {
        ApprovalPost::Approval(_) => ArtefactTab::Approvals,
        ApprovalPost::Grant(_) | ApprovalPost::Withdrawal(_) => ArtefactTab::Automation,
    };
    answer(visit, (id, tab), result.map(|()| done), words, kept).await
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
        return draw(
            &visit,
            &id,
            ArtefactTab::Approvals,
            Some(refusal.keeping(kept)),
        )
        .await;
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
        return draw(
            &visit,
            &id,
            ArtefactTab::Automation,
            Some(refusal.keeping(kept)),
        )
        .await;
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
        return draw(
            &visit,
            &id,
            ArtefactTab::Automation,
            Some(Refusal::field("grant", Msg::NoSuchGrant)),
        )
        .await;
    }
    if posted(&fields, "reason").is_empty() {
        return draw(
            &visit,
            &id,
            ArtefactTab::Automation,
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
        return draw(
            &visit,
            &id,
            ArtefactTab::Approvals,
            Some(refusal.keeping(kept)),
        )
        .await;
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
            draw(&visit, &id, ArtefactTab::Approvals, Some(refusal)).await
        }
        result => {
            answer(
                &visit,
                (&id, ArtefactTab::Approvals),
                result.map(|()| Done::Retired),
                Msg::RetirementRefused,
                kept,
            )
            .await
        }
    }
}
