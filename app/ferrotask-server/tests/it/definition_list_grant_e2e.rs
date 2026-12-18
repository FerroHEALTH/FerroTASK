// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `GET /definition` pages the definitions the caller's grant lets it read,
//! so a grant that hides an early definition leaves no page short but the
//! last (the PROC 2.0.0 draft, "Definition operations", `list_definitions`).
//! The case says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "the binding's bodies are JSON")]

use ferrotask_cds::trust::Keyring;
use ferrotask_server::settings::rights::Person;
use reqwest::{Method, StatusCode};
use serde_json::Value;

use crate::api_e2e::{Case, api_as, case, definition_id, send, serve_api, work_plan};
use crate::reference_cdr_e2e::adapter;
use crate::settings_e2e::admitted;

// NOTE: PROC 2.0.0 draft, "Definition operations": `list_definitions` answers the definitions the caller may read; paging them: no specification governs this, our own design.
#[tokio::test]
async fn a_grant_that_hides_an_early_definition_leaves_only_the_last_page_short() {
    const CASE: &str = "a_grant_that_hides_an_early_definition_leaves_only_the_last_page_short";
    if !admitted(CASE) {
        return;
    }
    Box::pin(paged()).await;
}

async fn paged() {
    let case = Box::pin(case()).await;
    for version in ["1.0.0", "2.0.0", "3.0.0", "4.0.0"] {
        let (status, loaded) = case
            .post("/definition", &work_plan(version, "Paged note"))
            .await;
        assert_eq!(StatusCode::CREATED, status, "{loaded}");
    }
    let concept = "org.example.hospital::openEHR-PROC-WORK_PLAN.api_note";
    // The listing route asks for the `s` permission of the `plan-` family.
    let scope =
        format!("user/plan-{concept}.v2*.s user/plan-{concept}.v3*.s user/plan-{concept}.v4*.s");
    let api = api_as(
        &case.stores,
        case.service.clone(),
        (adapter(&case.cdr), Keyring::default()),
        &case.log,
        (Person::new("nurse-paged", []), Vec::new()),
        &scope,
    )
    .await;
    let (narrowed, _server) = serve_api(api).await;

    assert_eq!(
        vec![definition_id("2.0.0"), definition_id("3.0.0")],
        listed(&case, &narrowed, 0).await,
        "the first page is full though the grant hides the first definition"
    );
    assert_eq!(
        vec![definition_id("4.0.0")],
        listed(&case, &narrowed, 2).await,
        "the second page holds the next readable definition, short as the last"
    );
    assert!(
        listed(&case, &narrowed, 3).await.is_empty(),
        "no page lies past the last readable definition"
    );
}

/// The declared ids of the page of two from `offset` the caller at `base`
/// lists.
async fn listed(case: &Case, base: &str, offset: usize) -> Vec<String> {
    let path = format!("/definition?offset={offset}&fetch=2");
    let (status, _, body) = send(case, base, (Method::GET, &path), (None, None), None).await;
    assert_eq!(StatusCode::OK, status, "{path}: {body}");
    body.as_array()
        .unwrap()
        .iter()
        .map(|artefact: &Value| artefact["declared_id"].as_str().unwrap().to_owned())
        .collect()
}
