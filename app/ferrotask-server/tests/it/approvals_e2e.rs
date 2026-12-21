// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval, grant and artefact lifecycle routes of the REST API, on
//! the ITS-REST binding, over the store and the reference CDR (`docs/architecture.md` sections 10.2,
//! 10.3, 11.1 and 25.10): a decision module uploaded with no class
//! manifest, a definition whose decision call resolves against it, the
//! load report, an approval that records the classes the module carries
//! and refuses its uploader, a refused grant, a lifecycle move and a
//! retirement, each step with its journal entry, and a published module
//! uploaded through the route that the hooks catalog serves. Each case says it skipped
//! and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use ferrotask_server::hooks::catalog::{Catalog as _, StoreCatalog};
use reqwest::StatusCode;
use serde_json::{Value, json};

use reqwest::Method;

use crate::api_e2e::{Case, case, code, trusting};
use crate::hooks_module::{Signed, signed};
use crate::settings_e2e::admitted;

/// The work plan the journey loads.
const PLAN_ID: &str = "org.example.hospital::openEHR-PROC-WORK_PLAN.api_count.v1.0.0-alpha.1";

/// The module the evaluation suite uploads: one `observation_note` output.
const MODULE_ID: &str = "org.ferrotask::e2e_notes.v0.1.0-alpha.1";

/// A work plan in development whose one task is a decision call of the
/// module, mapping its output into `count`.
fn calling_plan() -> Value {
    json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": PLAN_ID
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
                    "exit": {
                        "_type": "EXIT_SPEC",
                        "condition": {"_type": "CONTEXT_EXPRESSION", "expression": "count > 2", "type": "Boolean"},
                        "interrupting": false,
                        "outcome": "cancelled"
                    },
                    "call": {
                        "_type": "DECISION_CALL",
                        "module": {"_type": "MODULE_ID", "value": MODULE_ID},
                        "output_map": [{"_type": "PARAMETER_MAPPING", "parameter": "note_count", "variable": "count"}],
                        "result_variable": "result"
                    }
                }]
            }
        }]
    })
}

#[tokio::test]
async fn an_artefact_is_approved_and_retired_through_the_rest_api() {
    const CASE: &str = "an_artefact_is_approved_and_retired_through_the_rest_api";
    if !admitted(CASE) {
        return;
    }
    Box::pin(through_the_routes()).await;
}

/// The rule and pointer of each refusal a `VALIDATION_REPORT` answers; a
/// report with no refusal holds no list (PROC 2.0.0 draft, `VALIDATION_REPORT`).
fn rules(validated: &Value) -> Vec<String> {
    let list = |member: &str| {
        validated
            .get(member)
            .map_or_else(Vec::new, |list| list.as_array().unwrap().clone())
    };
    let codes = list("refusals");
    let pointers = list("pointers");
    codes
        .iter()
        .zip(pointers)
        .map(|(refusal, pointer)| format!("{} {}", refusal["value"], pointer))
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

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each route where it happens"
)]
async fn through_the_routes() {
    let case = Box::pin(case()).await;
    let unresolved = "\"D5\" \"/plans/0/body/members/0/call/module\"".to_owned();
    let (status, validated) = case.post("/definition?dry_run=true", &calling_plan()).await;
    assert_eq!(StatusCode::OK, status);
    assert!(rules(&validated).contains(&unresolved), "{validated}");

    let module: Value = serde_json::from_str(&crate::evaluation_e2e::module()).unwrap();
    let (status, loaded) = case.post("/definition", &module).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    assert_eq!("cds", loaded["kind"]);
    assert_eq!(MODULE_ID, loaded["declared_id"]);
    assert_eq!("draft", loaded["approval_state"]);
    let module_hash = loaded["content_hash"].as_str().unwrap().to_owned();
    let (status, again) = case.post("/definition", &module).await;
    assert_eq!(StatusCode::OK, status, "{again}");
    let (status, read) = case.get(&format!("/definition/{MODULE_ID}")).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!("DECISION_MODULE", read["definition"]["_type"]);

    let (_, validated) = case.post("/definition?dry_run=true", &calling_plan()).await;
    assert!(
        !rules(&validated).contains(&unresolved),
        "the decision call resolves against the stored module: {validated}"
    );
    let (status, plan) = case.post("/definition", &calling_plan()).await;
    assert_eq!(StatusCode::CREATED, status, "{plan}");
    let (status, listed) = case.get("/definition").await;
    assert_eq!(StatusCode::OK, status);
    let kinds: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|artefact| artefact["kind"].as_str().unwrap())
        .collect();
    assert_eq!(vec!["cds", "tp"], kinds, "one list of both kinds: {listed}");
    assert_eq!(
        "development", listed[1]["lifecycle_state"],
        "the listing names the state the plan declares: {listed}"
    );
    for (query, expected) in [
        ("sort=uploaded&order=desc", ["tp", "cds"]),
        ("sort=kind&order=desc", ["tp", "cds"]),
        ("sort=kind", ["cds", "tp"]),
        ("order=desc", ["tp", "cds"]),
    ] {
        let (status, listed) = case.get(&format!("/definition?{query}")).await;
        assert_eq!(StatusCode::OK, status, "{query}: {listed}");
        let kinds: Vec<&str> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|artefact| artefact["kind"].as_str().unwrap())
            .collect();
        assert_eq!(expected.to_vec(), kinds, "{query}: {listed}");
    }
    for query in [
        "sort=approval_state",
        "order=sideways",
        "sort=kind&sort=kind",
    ] {
        let (status, refused) = case.get(&format!("/definition?{query}")).await;
        assert_eq!(StatusCode::BAD_REQUEST, status, "{query}: {refused}");
    }

    let (status, report) = case
        .get(&format!("/definition/{MODULE_ID}?view=load_report"))
        .await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!("note_count", report["outputs"][0]["output"]);
    assert_eq!("observation_note", report["outputs"][0]["class"]);
    assert_eq!("attended", report["outputs"][0]["handling"]);
    assert_eq!(
        json!([]),
        report["moves"],
        "a decision module holds no move"
    );
    let (status, report) = case
        .get(&format!("/definition/{PLAN_ID}?view=load_report"))
        .await;
    assert_eq!(StatusCode::OK, status, "{report}");
    // NOTE: PROC 2.0.0 draft, "Engine moves, confirmation and the never-list": an exit whose condition reads a patient-derived variable waits for a person.
    assert_eq!(
        json!([{"path": "/plans/0/body/members/0/exit", "kind": "exit",
            "person_confirms": true, "authorisation_lifts": false}]),
        report["moves"]
    );

    let approve = format!("/definition/{MODULE_ID}/approval");
    let approving = (Method::POST, approve.as_str());
    let none = (None, None);
    let confirmed = json!({
        "_type": "APPROVAL",
        "outputs": {"note_count": "observation_note"},
        "reason": "reviewed",
        "risk_reference": "risk-1"
    });
    let (status, _, _) = case
        .act(None, approving.clone(), none, Some(&confirmed))
        .await;
    assert_eq!(
        StatusCode::FORBIDDEN,
        status,
        "only a clinical approver approves"
    );
    let (status, _, refused) = case
        .act(Some("nurse"), approving.clone(), none, Some(&confirmed))
        .await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    assert_eq!("P-STATE", code(&refused), "{refused}");
    let differs = json!({"_type": "APPROVAL", "outputs": {"note_count": "score"}, "reason": "r", "risk_reference": "risk-1"});
    let (status, _, differs) = case
        .act(Some("approver"), approving.clone(), none, Some(&differs))
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{differs}");
    let unconfirmed = json!({"_type": "APPROVAL", "reason": "r", "risk_reference": "risk-1"});
    let (status, _, unconfirmed) = case
        .act(
            Some("approver"),
            approving.clone(),
            none,
            Some(&unconfirmed),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{unconfirmed}");
    let (status, _, approved) = case
        .act(Some("approver"), approving.clone(), none, Some(&confirmed))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{approved}");
    assert_eq!("approved", approved["state"]);
    assert_eq!(
        json!({"note_count": "observation_note"}),
        approved["action_classes"],
        "the approval records the class the module carries"
    );
    assert_eq!(1, approved["templates"].as_array().unwrap().len());
    let (status, _, _) = case
        .act(Some("approver"), approving, none, Some(&confirmed))
        .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "an approved artefact is approved once"
    );
    let (status, approvals) = case.get(&approve).await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!(module_hash, approvals[0]["artefact"]);

    let (status, _, grant) = case
        .act(
            Some("approver"),
            (Method::POST, &approve),
            none,
            Some(&json!({
                "_type": "AUTOMATION_GRANT",
                "outputs": ["note_count"],
                "reason": "safe",
                "risk_reference": "risk-2",
                "basis": {
                    "art22": "law",
                    "art9": "substantial_public_interest",
                    "measures_reference": "measures-1",
                    "assessment_reference": "dpia-1"
                }
            })),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{grant}");
    assert_eq!("P-POLICY", code(&grant), "{grant}");
    assert!(
        grant["detail"].as_str().unwrap().contains("score outputs"),
        "a grant covers only score outputs of the module: {grant}"
    );
    let (status, _, _) = case
        .act(
            Some("approver"),
            (Method::POST, &approve),
            (Some("\"grant-999::enabled\""), None),
            Some(&json!({"_type": "GRANT_WITHDRAWAL", "grant": "grant-999", "reason": "r"})),
        )
        .await;
    assert_eq!(StatusCode::NOT_FOUND, status);

    let definition = format!("/definition/{PLAN_ID}");
    let lifecycle = format!("{definition}/lifecycle_state");
    let (_, tag, _) = case.act(None, (Method::GET, &definition), none, None).await;
    let rejected = json!({"lifecycle_state": "rejected"});
    let (status, _, _) = case
        .act(
            Some("approver"),
            (Method::PUT, &lifecycle),
            none,
            Some(&rejected),
        )
        .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "a move names the tag it read"
    );
    let (status, moved_tag, moved) = case
        .act(
            Some("approver"),
            (Method::PUT, &lifecycle),
            (tag.as_deref(), None),
            Some(&rejected),
        )
        .await;
    assert_eq!(StatusCode::OK, status, "{moved}");
    assert_ne!(tag, moved_tag, "the tag names the lifecycle state");
    let (status, listed) = case.get("/definition?lifecycle_state=rejected").await;
    assert_eq!(StatusCode::OK, status, "{listed}");
    assert_eq!(
        vec![json!("rejected")],
        listed
            .as_array()
            .unwrap()
            .iter()
            .map(|artefact| artefact["lifecycle_state"].clone())
            .collect::<Vec<_>>(),
        "the listing names the state the move set: {listed}"
    );
    let (status, _, _) = case
        .act(
            Some("approver"),
            (Method::PUT, &lifecycle),
            (moved_tag.as_deref(), None),
            Some(&rejected),
        )
        .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "a moved definition moves no more"
    );
    let module = format!("/definition/{MODULE_ID}");
    let (_, module_tag, _) = case.act(None, (Method::GET, &module), none, None).await;
    let (status, _, refused) = case
        .act(
            Some("approver"),
            (Method::PUT, &format!("{module}/lifecycle_state")),
            (module_tag.as_deref(), None),
            Some(&json!({"lifecycle_state": "no_such_state"})),
        )
        .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "the one lifecycle route reads a module and refuses a move the draft does not make: {refused}"
    );

    let retire = format!("/definition/{MODULE_ID}/retirement");
    let reasons = json!({"reason": "superseded", "risk_reference": "risk-3"});
    let (status, _, retired) = case
        .act(
            Some("approver"),
            (Method::POST, &retire),
            none,
            Some(&reasons),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{retired}");
    assert_eq!("retired", retired["state"]);
    let (status, _, _) = case
        .act(
            Some("approver"),
            (Method::POST, &retire),
            none,
            Some(&reasons),
        )
        .await;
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

#[tokio::test]
async fn a_published_module_loads_only_under_a_trusted_key() {
    const CASE: &str = "a_published_module_loads_only_under_a_trusted_key";
    if !admitted(CASE) {
        return;
    }
    let mut modules: Option<(Signed, Signed)> = None;
    let case = Box::pin(trusting(|served| {
        let trusted = signed(served, |_| {});
        let keyring = trusted.keyring.clone();
        modules = Some((trusted, signed(served, |_| {})));
        keyring
    }))
    .await;
    let (trusted, untrusted) = modules.unwrap();

    let other: Value = serde_json::from_str(&untrusted.text).unwrap();
    let (status, refused) = case.post("/definition", &other).await;
    assert_eq!(
        StatusCode::UNPROCESSABLE_ENTITY,
        status,
        "a module signed under a key the deployment does not trust is refused: {refused}"
    );
    assert!(
        refused.to_string().contains("L-SIGNATURE"),
        "the refusal names its load code: {refused}"
    );
    let (status, _) = case
        .get(&format!(
            "/definition/{}",
            ferrotask_testkit::module::MODULE_ID
        ))
        .await;
    assert_eq!(
        StatusCode::NOT_FOUND,
        status,
        "a refused module is not stored"
    );

    let module: Value = serde_json::from_str(&trusted.text).unwrap();
    let (status, loaded) = case.post("/definition", &module).await;
    assert_eq!(
        StatusCode::CREATED,
        status,
        "a module signed under the trusted key loads: {loaded}"
    );
    assert_eq!(
        ferrotask_testkit::module::MODULE_ID,
        loaded["declared_id"],
        "{loaded}"
    );
}

#[tokio::test]
async fn a_published_module_uploaded_through_the_api_is_served_by_the_hooks_catalog() {
    const CASE: &str = "a_published_module_uploaded_through_the_api_is_served_by_the_hooks_catalog";
    if !admitted(CASE) {
        return;
    }
    let mut module: Option<Signed> = None;
    let case = Box::pin(trusting(|served| {
        let trusted = signed(served, |_| {});
        let keyring = trusted.keyring.clone();
        module = Some(trusted);
        keyring
    }))
    .await;
    let module = module.unwrap();
    let body: Value = serde_json::from_str(&module.text).unwrap();
    let (status, loaded) = case.post("/definition", &body).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let (status, read) = case
        .get(&format!(
            "/definition/{}",
            ferrotask_testkit::module::MODULE_ID
        ))
        .await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!(
        body["authentication"], read["definition"]["authentication"],
        "the module reads back with its authentication"
    );
    let (status, _, approved) = case
        .act(
            Some("approver"),
            (
                Method::POST,
                &format!(
                    "/definition/{}/approval",
                    ferrotask_testkit::module::MODULE_ID
                ),
            ),
            (None, None),
            Some(&json!({
                "_type": "APPROVAL",
                "outputs": {"note_count": "observation_note"},
                "reason": "reviewed",
                "risk_reference": "risk-1"
            })),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{approved}");
    let binding = serde_json::to_value(crate::hooks_e2e::binding()).unwrap();
    let (status, deployed) = case.post("/deployment", &binding).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let catalog = StoreCatalog::new(case.stores.application.clone(), module.keyring.clone());
    assert_eq!(
        1,
        catalog.services().await.unwrap().len(),
        "the uploaded module's hook is served under its trusted key"
    );
}
