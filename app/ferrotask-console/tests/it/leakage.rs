// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! No page shows a patient name, identifier, EHR id or clinical value, and
//! no page offers an action that resolves an instance to a patient: the
//! documents the console reads carry none, and a document that carries a
//! field they do not define is refused before anything is drawn.

use ferrotask_operator_api::paths::{OPERATOR, REST};
use http::StatusCode;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::halts::{COMMIT, mount_halts};
use crate::instances::{EXECUTION, mount_reads};
use crate::support::{Console, FIRST_TOKEN};

/// An invented EHR id, which no page may show.
const EHR_ID: &str = "0f6c1d2e-0000-4000-8000-0000000e0001";

/// An invented patient name, which no page may show.
const PATIENT: &str = "Synthetic Patient Name";

/// An invented clinical value, which no page may show.
const VALUE: &str = "synthetic-systolic-142";

/// Asserts `body` names no patient and offers no way to one.
fn assert_no_patient(page: &str, body: &str) {
    for leak in [EHR_ID, PATIENT, VALUE, "ehr_id", "/ehr/"] {
        assert!(!body.contains(leak), "{page} shows {leak}");
    }
}

#[tokio::test]
async fn no_page_shows_a_patient_or_a_way_to_one() {
    let console = Console::start().await;
    mount_reads(&console).await;
    mount_halts(&console).await;
    crate::governance::mount_governance(&console).await;
    crate::definitions::mount_definitions(&console, FIRST_TOKEN).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let pages = [
        String::from("/"),
        format!("/instances/{EXECUTION}"),
        format!("/instances/{EXECUTION}/history"),
        String::from("/halts"),
    ]
    .into_iter()
    .chain(crate::governance::pages())
    .chain(crate::definitions::pages());
    for page in pages {
        let (response, body) = console.get(&page, &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{page}");
        assert_no_patient(&page, &body);
    }
}

#[tokio::test]
async fn a_held_point_shows_no_commit_id_as_text() {
    let console = Console::start().await;
    mount_halts(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (_, body) = console.get("/halts", &cookie).await;
    let shown = body.matches(COMMIT).count();
    let hidden = body
        .matches(&format!(
            "type=\"hidden\" name=\"commit_id\" value=\"{COMMIT}\""
        ))
        .count();
    assert_eq!(
        shown, hidden,
        "the commit id rides only the hidden field of its form"
    );
    assert!(
        !body.contains("synthetic.template.v1"),
        "the template id is not drawn"
    );
}

#[tokio::test]
async fn an_execution_carrying_patient_fields_is_refused_undrawn() {
    let console = Console::start().await;
    crate::instances::mount_counts(&console, &crate::instances::counts()).await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution")))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"executions":[{{"uid":"{EXECUTION}","definition":"synthetic.work_plan.v1","status":"active","created_time":"2026-12-01T09:00:00Z","ehr_id":"{EHR_ID}","subject":"{PATIENT}"}}],"continuation":null}}"#
        )))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/", &cookie).await;
    assert_eq!(StatusCode::BAD_GATEWAY, response.status());
    assert_no_patient("/", &body);
}

#[tokio::test]
async fn a_history_event_carrying_a_value_is_refused_undrawn() {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "{OPERATOR}/work_plan_execution/{EXECUTION}/history"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"events":[{{"sequence":1,"class":"RECORD_EVENT","erased":false,"value":"{VALUE}"}}]}}"#
        )))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let page = format!("/instances/{EXECUTION}/history");
    let (response, body) = console.get(&page, &cookie).await;
    assert_eq!(StatusCode::BAD_GATEWAY, response.status());
    assert_no_patient(&page, &body);
}

#[tokio::test]
async fn a_held_point_carrying_a_cdr_body_is_refused_undrawn() {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/halt")))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"global":true,"safe_mode":false,"artefacts":[],"held_commits":[{{"commit_id":"{COMMIT}","artefact":"a","template_id":"t","cdr_body":"{PATIENT}"}}]}}"#
        )))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/halts", &cookie).await;
    assert_eq!(StatusCode::BAD_GATEWAY, response.status());
    assert_no_patient("/halts", &body);
}
