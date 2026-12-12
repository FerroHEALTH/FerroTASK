// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval, grant and artefact lifecycle routes of the REST API over
//! the store and the reference CDR (`docs/architecture.md` sections 10.2,
//! 10.3, 11.1 and 25.10): a decision module uploaded with no class
//! manifest, a definition whose decision call resolves against it, the
//! load report, an approval that records the classes the module carries
//! and refuses its uploader, a refused grant, a lifecycle move and a
//! retirement, each step with its journal entry. Each case says it skipped
//! and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::api_e2e::{Case, case};
use crate::settings_e2e::{admitted, deviates_on_ehrbase};

/// The module the evaluation suite uploads: one `observation_note` output.
const MODULE_ID: &str = "org.ferrotask::e2e_notes.v0.1.0-alpha.1";

/// A work plan in development whose one task is a decision call of the
/// module, mapping its output into `count`.
fn calling_plan() -> Value {
    json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.api_count.v1.0.0-alpha.1"
        },
        "name": {"_type": "DV_TEXT", "value": "Count the notes"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "description": {
            "_type": "RESOURCE_DESCRIPTION",
            "original_author": {"name": "author"},
            "lifecycle_state": "development"
        },
        "subject_kind": "individual",
        "context": [
            {"_type": "LOCAL_VARIABLE", "name": "count", "type": "Integer", "patient_derived": true},
            {"_type": "LOCAL_VARIABLE", "name": "result", "type": "HIER_OBJECT_ID", "patient_derived": false}
        ],
        "plans": [{
            "_type": "TASK_PLAN",
            "id": "p1",
            "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP",
                "id": "body",
                "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"},
                "required": true,
                "ordering": "sequential",
                "join": "all",
                "members": [{
                    "_type": "DECISION_TASK",
                    "id": "count_notes",
                    "archetype_node_id": "id4",
                    "name": {"_type": "DV_TEXT", "value": "Count the notes"},
                    "required": true,
                    "call": {
                        "_type": "DECISION_CALL",
                        "service": {"_type": "DV_URI", "value": "urn:ferrotask:evaluation"},
                        "operation": "evaluate",
                        "module": {"_type": "MODULE_ID", "value": MODULE_ID},
                        "output_map": [{"_type": "PARAMETER_MAPPING", "parameter": "note_count", "variable": "count"}],
                        "result_variable": "result"
                    }
                }]
            }
        }]
    })
}

/// The rules of the refusals a validation answers.
fn rules(validated: &Value) -> Vec<String> {
    validated["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|refusal| format!("{} {}", refusal["rule"], refusal["path"]))
        .collect()
}

/// The type of every journal entry the case's store holds, in sequence,
/// whether the row holds the entry or its signed frame.
async fn entries(case: &Case) -> Vec<String> {
    let kinds: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT coalesce(e->>'type', e->'entry'->>'type') \
         FROM (SELECT convert_from(entry, 'UTF8')::jsonb AS e, seq FROM journal_outbox) o \
         ORDER BY seq",
    )
    .fetch_all(case.stores.owner.pool())
    .await
    .unwrap();
    kinds.into_iter().flatten().collect()
}

#[tokio::test]
async fn an_artefact_is_approved_and_retired_through_the_rest_api() {
    const CASE: &str = "an_artefact_is_approved_and_retired_through_the_rest_api";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(through_the_routes())).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each route where it happens"
)]
async fn through_the_routes() {
    let case = Box::pin(case()).await;
    let unresolved = "\"D5\" \"/plans/0/body/members/0/call/module\"".to_owned();
    let (status, validated) = case.post("/artefacts/$validate", &calling_plan()).await;
    assert_eq!(StatusCode::OK, status);
    assert!(rules(&validated).contains(&unresolved), "{validated}");

    let module: Value = serde_json::from_str(&crate::evaluation_e2e::module()).unwrap();
    let (status, loaded) = case.post("/artefacts", &module).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    assert_eq!("cds", loaded["kind"]);
    assert_eq!(MODULE_ID, loaded["declared_id"]);
    assert_eq!("draft", loaded["approval_state"]);
    let module_hash = loaded["content_hash"].as_str().unwrap().to_owned();
    let (status, again) = case.post("/artefacts", &module).await;
    assert_eq!(StatusCode::OK, status, "{again}");

    let (_, validated) = case.post("/artefacts/$validate", &calling_plan()).await;
    assert!(
        !rules(&validated).contains(&unresolved),
        "the decision call resolves against the stored module: {validated}"
    );
    let (status, plan) = case.post("/artefacts", &calling_plan()).await;
    assert_eq!(StatusCode::CREATED, status, "{plan}");
    let plan_hash = plan["content_hash"].as_str().unwrap().to_owned();
    let (status, listed) = case.get("/artefacts").await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!(2, listed["artefacts"].as_array().unwrap().len(), "{listed}");

    let (status, report) = case.get(&format!("/artefacts/{module_hash}/report")).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!("note_count", report["outputs"][0]["output"]);
    assert_eq!("observation_note", report["outputs"][0]["class"]);
    assert_eq!("attended", report["outputs"][0]["handling"]);

    let approve = format!("/approvals/{module_hash}/$approve");
    let confirmed = json!({
        "outputs": {"note_count": "observation_note"},
        "reason": "reviewed",
        "risk_reference": "risk-1"
    });
    let (status, _) = case.post(&approve, &confirmed).await;
    assert_eq!(
        StatusCode::FORBIDDEN,
        status,
        "only a clinical approver approves"
    );
    let (status, refused) = case.post_as("nurse", &approve, &confirmed).await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    assert_eq!("https://ferrotask.eu/problems/refused", refused["type"]);
    let (status, differs) = case
        .post_as(
            "approver",
            &approve,
            &json!({"outputs": {"note_count": "score"}, "reason": "r", "risk_reference": "risk-1"}),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{differs}");
    let (status, unconfirmed) = case
        .post_as(
            "approver",
            &approve,
            &json!({"reason": "r", "risk_reference": "risk-1"}),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{unconfirmed}");
    let (status, approved) = case.post_as("approver", &approve, &confirmed).await;
    assert_eq!(StatusCode::OK, status, "{approved}");
    assert_eq!("approved", approved["state"]);
    assert_eq!(
        json!({"note_count": "observation_note"}),
        approved["action_classes"],
        "the approval records the class the module carries"
    );
    assert_eq!(1, approved["templates"].as_array().unwrap().len());
    let (status, _) = case.post_as("approver", &approve, &confirmed).await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "an approved artefact is approved once"
    );
    let (status, approvals) = case.get("/approvals").await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!(module_hash, approvals["approvals"][0]["artefact"]);

    let (status, grant) = case
        .post_as(
            "approver",
            "/grants",
            &json!({
                "artefact": module_hash,
                "actions": ["score"],
                "reason": "safe",
                "risk_reference": "risk-2",
                "basis": {
                    "art22": "law",
                    "art9": "substantial_public_interest",
                    "measures_reference": "measures-1",
                    "assessment_reference": "dpia-1"
                }
            }),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{grant}");
    assert!(
        grant["refusals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|refusal| refusal.as_str().unwrap().contains("produces no")),
        "a grant covers only actions the artefact produces: {grant}"
    );
    let (status, _) = case
        .post_as("approver", "/grants/999/$withdraw", &json!({"reason": "r"}))
        .await;
    assert_eq!(StatusCode::NOT_FOUND, status);

    let lifecycle = format!("/artefacts/{plan_hash}/$lifecycle");
    let (status, moved) = case
        .post_as("approver", &lifecycle, &json!({"state": "rejected"}))
        .await;
    assert_eq!(StatusCode::OK, status, "{moved}");
    assert_eq!("rejected", moved["lifecycle_state"]);
    let (status, _) = case
        .post_as("approver", &lifecycle, &json!({"state": "rejected"}))
        .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "a moved definition moves no more"
    );
    let (status, _) = case
        .post_as(
            "approver",
            &format!("/artefacts/{module_hash}/$lifecycle"),
            &json!({"state": "deprecated"}),
        )
        .await;
    assert_eq!(StatusCode::CONFLICT, status);

    let retire = format!("/approvals/{module_hash}/$retire");
    let reasons = json!({"reason": "superseded", "risk_reference": "risk-3"});
    let (status, retired) = case.post_as("approver", &retire, &reasons).await;
    assert_eq!(StatusCode::OK, status, "{retired}");
    assert_eq!("retired", retired["state"]);
    let (status, _) = case.post_as("approver", &retire, &reasons).await;
    assert_eq!(StatusCode::CONFLICT, status);

    let journal = entries(&case).await;
    for kind in ["approval", "lifecycle_state", "artefact_retired"] {
        assert_eq!(
            1,
            journal.iter().filter(|entry| *entry == kind).count(),
            "{kind} in {journal:?}"
        );
    }
}
