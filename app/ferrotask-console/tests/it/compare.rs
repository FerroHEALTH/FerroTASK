// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The comparison of two loaded versions of one artefact
//! (docs/architecture.md section 12), over the seed of the drafts' worked
//! examples: the summary and each change by place with the earlier and the
//! later value, the comparison of a version with itself, the refusal of two
//! unrelated identifiers and the link from the approval card.

use http::StatusCode;

use crate::screens::seeded;
use crate::seed::{SEPSIS, STROKE, WORK_PLAN, WORK_PLAN_EARLIER, encoded};
use crate::support::assert_no_error_body;

/// The address of the comparison of the artefact `id`, with `with` when
/// it names a version.
fn compare(id: &str, with: Option<&str>) -> String {
    let base = format!("/definitions/{}/compare", encoded(id));
    with.map_or(base.clone(), |with| {
        format!("{base}?with={}", encoded(with))
    })
}

#[tokio::test]
async fn a_version_is_compared_with_the_last_published_one_by_default() {
    let (console, cookie) = seeded().await;
    let (response, body) = console.get(&compare(WORK_PLAN, None), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains(WORK_PLAN_EARLIER),
        "the earlier side is named"
    );
    assert!(body.contains("fui-grid-stats"), "the summary is drawn");
    assert!(
        body.contains("plans \u{203a} screening \u{203a} name \u{203a} value"),
        "a change is named by its readable place"
    );
    assert!(
        body.contains("Sepsis screening") && body.contains("Screening plan"),
        "a change shows its earlier and its later value"
    );
    assert!(
        body.contains("plans \u{203a} screening \u{203a} body \u{203a} members \u{203a} if_likely"),
        "an added step is named by its id"
    );
    assert!(body.contains("Added"), "the added step is marked in words");
}

#[tokio::test]
async fn a_version_compared_with_itself_has_no_changes() {
    let (console, cookie) = seeded().await;
    let (response, body) = console
        .get(&compare(WORK_PLAN, Some(WORK_PLAN)), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("No changes"), "the page says there is none");
    assert!(!body.contains("fui-grid-stats"), "no summary of changes");
}

#[tokio::test]
async fn a_chosen_version_is_posted_and_compared() {
    let (console, cookie) = seeded().await;
    let (response, body) = console
        .post(
            &compare(WORK_PLAN, None),
            &cookie,
            &[("with", WORK_PLAN_EARLIER)],
        )
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("if_likely"), "the chosen version is compared");
}

#[tokio::test]
async fn two_unrelated_identifiers_are_refused_before_any_read() {
    let (console, cookie) = seeded().await;
    let before = console
        .ferrotask
        .received_requests()
        .await
        .unwrap_or_default()
        .len();
    let (response, body) = console
        .get(&compare(WORK_PLAN, Some(SEPSIS)), &cookie)
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(
        body.contains("Only two versions of one definition compare"),
        "the refusal says why in the console's words"
    );
    assert!(!body.contains("fui-grid-stats"), "nothing is compared");
    let after = console
        .ferrotask
        .received_requests()
        .await
        .unwrap_or_default()
        .len();
    assert_eq!(before, after, "no definition is read for a refused pair");
}

#[tokio::test]
async fn an_identifier_that_names_no_version_is_refused() {
    let (console, cookie) = seeded().await;
    let (response, _) = console
        .get(&compare(WORK_PLAN, Some("no-version")), &cookie)
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
}

#[tokio::test]
async fn a_version_with_no_published_one_before_it_asks_for_a_choice() {
    let (console, cookie) = seeded().await;
    let (response, body) = console.get(&compare(STROKE, None), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains("No published version to compare with"),
        "the page says there is nothing to compare with"
    );
    assert!(
        body.contains("No other version of this definition is loaded."),
        "the choice says no other version is loaded"
    );
}

#[tokio::test]
async fn a_version_the_server_does_not_hold_is_not_found() {
    let (console, cookie) = seeded().await;
    let missing = "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v0.1.0";
    let (response, body) = console
        .get(&compare(WORK_PLAN, Some(missing)), &cookie)
        .await;
    assert_eq!(StatusCode::NOT_FOUND, response.status());
    assert_no_error_body(&body);
}

#[tokio::test]
async fn the_approval_card_links_to_the_comparison() {
    let (console, cookie) = seeded().await;
    let (_, body) = console
        .get(
            &format!("/definitions/{}/approvals", encoded(STROKE)),
            &cookie,
        )
        .await;
    assert!(
        body.contains(&format!("href=\"{}\"", compare(STROKE, None))),
        "the approval card leads to the comparison"
    );
    assert!(body.contains("Review the changes"));
}
