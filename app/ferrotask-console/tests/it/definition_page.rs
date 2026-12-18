// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An artefact's page in the definitions area (docs/architecture.md
//! section 12): its four tabs, the Next step card that names the one move
//! the version's state allows, the More menu that offers only the moves
//! `set_lifecycle_state` serves, and a refused field drawn on its field.

use ferrotask_operator_api::artefact::{ApprovalRecord, ApprovalState};
use http::StatusCode;

use crate::lifecycle::{Fixture, HASH};
use crate::support::{Console, FIRST_TOKEN};

/// The page `address` of `artefact`, mounted on a console with a person
/// signed in, with its status and body.
async fn drawn(artefact: &Fixture, address: &str) -> (StatusCode, String) {
    let console = Console::start().await;
    artefact.mount(&console).await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console.get(address, &cookie).await;
    (response.status(), body)
}

#[tokio::test]
async fn each_tab_is_a_route_and_marks_itself_current() {
    let artefact = Fixture::module("1.0.0", "published", ApprovalState::Approved);
    for (address, key) in [
        (artefact.page(), "overview"),
        (artefact.tab("approvals"), "approvals"),
        (artefact.tab("automation"), "automation"),
        (artefact.tab("history"), "history"),
    ] {
        let (status, body) = drawn(&artefact, &address).await;
        assert_eq!(StatusCode::OK, status, "{address}");
        for tab in ["approvals", "automation", "history"] {
            assert!(
                body.contains(&format!("href=\"{}\"", artefact.tab(tab))),
                "{address} links the {tab} tab"
            );
        }
        let current = body
            .split("aria-current=\"page\" data-tab=\"")
            .skip(1)
            .filter_map(|tab| tab.split('"').next())
            .collect::<Vec<_>>();
        assert!(
            current == [key],
            "{address} marks {key} current, not {current:?}"
        );
    }
}

#[tokio::test]
async fn the_next_step_names_the_one_move_each_state_allows() {
    let cases = [
        (
            Fixture::module("1.0.0-alpha.1", "development", ApprovalState::Draft),
            "Next step: load it as a release candidate",
            "It needs a version label",
        ),
        (
            Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft),
            "Next step: a trusted signer publishes it",
            "ferrotask artefact sign over this digest",
        ),
        (
            Fixture::module("1.0.0", "published", ApprovalState::Draft),
            "Next step: approve it",
            "who is no author, uploader or deployer",
        ),
        (
            Fixture::module("1.0.0", "published", ApprovalState::Approved),
            "Ready to deploy",
            "It is published and approved.",
        ),
        (
            Fixture::module("1.0.0", "deprecated", ApprovalState::Approved),
            "No next step",
            "No lifecycle move is made from this state.",
        ),
        (
            Fixture::module("1.0.0", "published", ApprovalState::Retired),
            "Retired",
            "This version is retired.",
        ),
    ];
    for (artefact, step, needs) in cases {
        let (status, body) = drawn(&artefact, &artefact.page()).await;
        assert_eq!(StatusCode::OK, status, "{step}");
        assert!(body.contains(step), "the card names {step}");
        assert!(body.contains(needs), "{step} says what it needs");
        assert!(
            body.contains("aria-current=\"step\""),
            "{step}: the card draws the lifecycle with the state current"
        );
        for other in [
            "Next step: load it as a release candidate",
            "Next step: a trusted signer publishes it",
            "Next step: approve it",
            "Ready to deploy",
        ] {
            if other != step {
                assert!(!body.contains(other), "{step} names no other step: {other}");
            }
        }
    }
}

#[tokio::test]
async fn the_approve_step_leads_to_the_approvals_tab() {
    let artefact = Fixture::module("1.0.0", "published", ApprovalState::Draft);
    let (_, body) = drawn(&artefact, &artefact.page()).await;
    assert!(body.contains("Open approvals"));
    assert!(body.contains(&format!("href=\"{}\"", artefact.tab("approvals"))));
}

#[tokio::test]
async fn the_more_menu_offers_only_the_set_lifecycle_state_moves_of_the_state() {
    let cases: [(&str, &str, Option<&str>); 5] = [
        ("1.0.0-alpha.1", "development", Some("rejected")),
        ("1.0.0-rc.1", "release_candidate", Some("rejected")),
        ("1.0.0", "published", Some("deprecated")),
        ("1.0.0", "deprecated", None),
        ("1.0.0-rc.1", "rejected", None),
    ];
    for (label, state, offered) in cases {
        let artefact = Fixture::module(label, state, ApprovalState::Draft);
        let (status, body) = drawn(&artefact, &artefact.page()).await;
        assert_eq!(StatusCode::OK, status, "{state}");
        for to in ["rejected", "deprecated"] {
            let dialog = format!("id=\"lifecycle-{to}\"");
            let field = format!("name=\"state\" value=\"{to}\"");
            if offered == Some(to) {
                assert!(body.contains(&dialog), "{state} confirms the move to {to}");
                assert!(body.contains(&field), "{state} posts the move to {to}");
                assert!(
                    body.contains(&format!(
                        "name=\"tag\" value=\"{}\"",
                        artefact.tag(state).replace('"', "&#34;")
                    )),
                    "{state} posts the move under the tag it was drawn with"
                );
                assert!(
                    body.contains(&format!("action=\"{}\"", artefact.change("lifecycle"))),
                    "{state} posts to the lifecycle route"
                );
            } else {
                assert!(!body.contains(&dialog), "{state} offers no move to {to}");
                assert!(!body.contains(&field), "{state} posts no move to {to}");
            }
        }
    }
}

#[tokio::test]
async fn a_retired_artefact_has_no_more_menu() {
    let artefact = Fixture::module("1.0.0", "published", ApprovalState::Retired);
    let (_, body) = drawn(&artefact, &artefact.page()).await;
    assert!(!body.contains("id=\"lifecycle-deprecated\""));
    assert!(!body.contains("id=\"definition-more\""));
}

#[tokio::test]
async fn the_overview_draws_the_facts_of_the_version() {
    let artefact = Fixture::module("1.0.0", "published", ApprovalState::Approved);
    let (_, body) = drawn(&artefact, &artefact.page()).await;
    for fact in [
        HASH,
        "Synthetic Author",
        "Decision module",
        "2026-12-01T09:00:00Z",
    ] {
        assert!(body.contains(fact), "the overview draws {fact}");
    }
}

#[tokio::test]
async fn the_history_draws_the_records_of_the_version_and_no_reason() {
    let mut artefact = Fixture::module("1.0.0", "published", ApprovalState::Approved);
    artefact.records = vec![ApprovalRecord::Approval(
        ferrotask_operator_api::artefact::Approval {
            uid: String::from("7"),
            artefact: String::from(HASH),
            state: String::from("approved"),
            approver: String::from("synthetic-approver"),
            role: String::from("clinical_approver"),
            at: String::from("2026-12-03T10:00:00Z"),
            reason: String::from("synthetic reason no page draws"),
            risk_reference: String::from("RISK-9"),
            action_classes: std::collections::BTreeMap::new(),
            templates: Vec::new(),
        },
    )];
    let (status, body) = drawn(&artefact, &artefact.tab("history")).await;
    assert_eq!(StatusCode::OK, status);
    assert!(body.contains("Uploaded"), "the upload is a record");
    assert!(body.contains("synthetic-approver"), "the approver is drawn");
    assert!(
        body.contains("clinical_approver"),
        "the approval is titled by the role it was recorded in"
    );
    assert!(
        body.contains("1.0.0<"),
        "the upload is titled by its version label"
    );
    assert!(
        body.contains("No other version of this artefact is loaded."),
        "the listing holds this version alone"
    );
    assert!(
        !body.contains("synthetic reason no page draws"),
        "a reason a person wrote is not drawn"
    );
}

#[tokio::test]
async fn a_refused_field_is_marked_invalid_with_its_error_under_it() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-alpha.1", "development", ApprovalState::Draft);
    artefact.mount(&console).await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("version"),
            &cookie,
            &[("state", "release_candidate"), ("version", "two words")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(
        body.contains("aria-invalid=\"true\" aria-describedby=\"version-release_candidate-error\""),
        "the field is marked invalid"
    );
    assert!(
        body.contains("id=\"version-release_candidate-error\""),
        "its error line is under it"
    );
}

#[tokio::test]
async fn the_publish_step_shows_the_digest_the_signer_signs() {
    let artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    let (_, body) = drawn(&artefact, &artefact.page()).await;
    let card = body
        .split("Next step: a trusted signer publishes it")
        .last()
        .and_then(|after| after.split("data-tab=").next())
        .unwrap_or_default();
    assert!(card.contains(HASH), "the card draws the digest");
    assert!(card.contains("id=\"copy-digest\""), "the digest is copied");
    let (_, body) = drawn(
        &Fixture::module("1.0.0", "published", ApprovalState::Draft),
        &artefact.page(),
    )
    .await;
    assert!(
        !body.contains("id=\"copy-digest\""),
        "only a release candidate waits for a signer"
    );
}
