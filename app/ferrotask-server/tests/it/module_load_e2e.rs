// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load of a decision module, `POST /definition`, when what its load
//! checks run beside cannot be had: a template the CDR does not serve
//! answers `502` with `B-CDR`, and a store that cannot be read answers
//! `503` with `B-UNAVAILABLE` (CDS 3.0.0 draft master14, "Headers, Prefer
//! and errors"). Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use ferrotask_server::api::BASE;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;

use crate::api_e2e::{answer, case};
use crate::settings_e2e::admitted;

/// The module the cases load: the evaluation suite's calculator, which
/// pins the template the reference CDR serves.
fn module() -> Value {
    serde_json::from_str(&crate::evaluation_e2e::module()).unwrap()
}

#[tokio::test]
async fn a_module_load_whose_template_fetch_fails_answers_b_cdr() {
    const CASE: &str = "a_module_load_whose_template_fetch_fails_answers_b_cdr";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    // The outsider server's CDR is a wiremock stub that answers every call 404.
    let response = case
        .client
        .post(format!("{}{BASE}/definition", case.outsider))
        .header("Prefer", "return=representation")
        .json(&module())
        .send()
        .await
        .unwrap();
    let (status, refused) = answer(response).await;
    assert_eq!(StatusCode::BAD_GATEWAY, status, "{refused}");
    assert_eq!(
        json!([{"terminology": "openehr_cds", "code": "B-CDR"}]),
        refused["codes"],
        "{refused}"
    );
}

#[tokio::test]
async fn a_module_load_whose_store_read_fails_answers_b_unavailable() {
    const CASE: &str = "a_module_load_whose_store_read_fails_answers_b_unavailable";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    sqlx::raw_sql(AssertSqlSafe(
        "REVOKE SELECT ON artefact FROM ferrotask_application".to_owned(),
    ))
    .execute(case.stores.owner.pool())
    .await
    .unwrap();
    let (status, refused) = case.post("/definition", &module()).await;
    assert_eq!(StatusCode::SERVICE_UNAVAILABLE, status, "{refused}");
    assert_eq!(
        json!([{"terminology": "openehr_cds", "code": "B-UNAVAILABLE"}]),
        refused["codes"],
        "{refused}"
    );
}
