// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A plan that would move on patient data without a person is refused when
//! it loads over the REST binding (PROC 2.0.0 draft, "Engine moves,
//! confirmation and the never-list", rule D10). The case says it skipped
//! and returns at once without `FERROTASK_E2E=1`.

use reqwest::StatusCode;
use serde_json::json;

use crate::api_e2e::{case, code, work_plan};
use crate::settings_e2e::admitted;

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn a_plan_with_an_unconfirmed_move_on_patient_data_is_refused_at_post_definition() {
    if !admitted("a_plan_with_an_unconfirmed_move_on_patient_data_is_refused_at_post_definition") {
        return;
    }
    let case = Box::pin(case()).await;
    let mut plan = work_plan("1.0.0", "Unconfirmed");
    plan["context"] = json!([{
        "_type": "PARAMETER_VARIABLE",
        "name": "septic",
        "type": "Boolean",
        "patient_derived": true,
        "is_mandatory": true
    }]);
    let start = |confirmation: &str| {
        json!({
            "_type": "START_SPEC",
            "preconditions": [{"_type": "CONTEXT_EXPRESSION", "expression": "septic", "type": "Boolean"}],
            "confirmation": confirmation
        })
    };
    plan["plans"][0]["body"]["members"][1]["start"] = start("none");
    let (status, refused) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("D10", code(&refused), "{refused}");
    assert!(
        refused
            .to_string()
            .contains("/plans/0/body/members/1/start/confirmation"),
        "the refusal names the member: {refused}"
    );
    let (status, listed) = case.get("/definition").await;
    assert_eq!(StatusCode::OK, status, "{listed}");
    assert!(
        !listed.to_string().contains("Unconfirmed"),
        "nothing is loaded: {listed}"
    );

    plan["plans"][0]["body"]["members"][1]["start"] = start("required");
    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(
        StatusCode::CREATED,
        status,
        "the move as a proposal loads: {loaded}"
    );
}
