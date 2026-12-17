// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The work plan the console's authoring form writes
//! (`app/ferrotask-console/tests/fixtures/authored_work_plan.json`, which
//! the console's own test holds equal to what its form sends) through the
//! dry run, the load and an execution: it is valid (PROC 2.0.0 draft,
//! `validate_definition`), it loads with its author, and once approved and
//! deployed it runs, its first task available (`docs/architecture.md`
//! section 12). The definitions that use every construct of the forms are
//! valid and load too.

use super::*;

use std::collections::BTreeSet;

use ferrotask_engine::retrieve::compile::definition::composition_types;
use ferrotask_testkit::seed::{ENCOUNTER_TEMPLATE, ENCOUNTER_TEMPLATE_ID};
use openehr_rm::Generation;
use reqwest::StatusCode;
use serde_json::json;

/// The work plan the console's form writes.
const AUTHORED: &str =
    include_str!("../../../../ferrotask-console/tests/fixtures/authored_work_plan.json");

/// Its complete identifier.
const AUTHORED_ID: &str = "org.example.hospital::openEHR-PROC-WORK_PLAN.authored_round.v1.0.0-rc.1";

#[tokio::test]
async fn a_work_plan_the_console_authors_is_valid_and_runs() {
    const CASE: &str = "a_work_plan_the_console_authors_is_valid_and_runs";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(authored_through_the_api())).await;
}

async fn authored_through_the_api() {
    let case = Box::pin(case()).await;
    let plan: Value = serde_json::from_str(AUTHORED).unwrap();

    let (status, report) = case.post("/definition?dry_run=true", &plan).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!(
        json!({"_type": "VALIDATION_REPORT"}),
        report,
        "the dry run refuses nothing"
    );

    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    assert_eq!(json!(["Synthetic Author"]), loaded["authors"]);
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let deployment = json!({
        "_type": "DEPLOYMENT",
        "definition": AUTHORED_ID,
        "data_category": {"terminology_id": "local", "code_string": "default"}
    });
    let (status, deployed) = case.post("/deployment", &deployment).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");

    let (status, created) = case.create(AUTHORED_ID, json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (status, read) = case.tree(&execution).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!("active", read["work_plan_execution"]["status"]);
    let record = read["item_executions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["item_id"] == "record")
        .unwrap()["uid"]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, task) = answer(
        case.client
            .get(case.url(&format!("/task_execution/{record}")))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{task}");
    assert_eq!("available", task["state"], "the authored plan runs");
}

/// The decision module, the work plan and the task definition that use
/// every construct of the console's forms, as the console's own test holds
/// its forms to send them; the module imports the notes module and the plan
/// calls it.
const EVERY: [&str; 3] = [
    include_str!(
        "../../../../ferrotask-console/tests/fixtures/every_construct_decision_module.json"
    ),
    include_str!("../../../../ferrotask-console/tests/fixtures/every_construct_work_plan.json"),
    include_str!(
        "../../../../ferrotask-console/tests/fixtures/every_construct_task_definition.json"
    ),
];

#[tokio::test]
async fn definitions_using_every_construct_of_the_forms_are_valid_and_load() {
    const CASE: &str = "definitions_using_every_construct_of_the_forms_are_valid_and_load";
    if !admitted(CASE) {
        return;
    }
    Box::pin(every_construct_through_the_api()).await;
}

async fn every_construct_through_the_api() {
    let case = Box::pin(case()).await;
    let module: Value = serde_json::from_str(&crate::evaluation_e2e::module()).unwrap();
    let (status, loaded) = case.post("/definition", &module).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    for text in EVERY {
        valid_and_loaded(&case, text).await;
    }
}

/// Holds the definition `text` to an empty dry-run report and a load with
/// its author under its declared identifier.
async fn valid_and_loaded(case: &Case, text: &str) {
    let definition: Value = serde_json::from_str(text).unwrap();
    let (status, report) = case.post("/definition?dry_run=true", &definition).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!(
        json!({"_type": "VALIDATION_REPORT"}),
        report,
        "the dry run refuses nothing"
    );
    let (status, loaded) = case.post("/definition", &definition).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    assert_eq!(json!(["Synthetic Author"]), loaded["authors"]);
    let id = definition
        .get("definition_id")
        .unwrap_or_else(|| &definition["id"]);
    assert_eq!(id["value"], loaded["declared_id"]);
}

/// The work plan and the decision module that hold every RM member the
/// console's forms draw, as the console's own test holds its forms to send
/// them; the module imports the notes module.
const EVERY_RM: [&str; 2] = [
    include_str!("../../../../ferrotask-console/tests/fixtures/every_rm_member_work_plan.json"),
    include_str!(
        "../../../../ferrotask-console/tests/fixtures/every_rm_member_decision_module.json"
    ),
];

/// The path of the weight the encounter template's observation holds.
const WEIGHT_PATH: &str = "/content[openEHR-EHR-OBSERVATION.synthetic_weight.v1]/data[at0001]/events[at0002]/data[at0003]/items[at0004]/value";

/// Every template id `value` names: each `TEMPLATE_ID` object's value, each
/// `template_id` string and each operational template pin's id.
fn named_templates(value: &Value, into: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            let named = match (fields.get("_type"), fields.get("kind")) {
                (Some(class), _) if class == "TEMPLATE_ID" => fields.get("value"),
                (_, Some(kind)) if kind == "operational_template" => fields.get("id"),
                _ => fields.get("template_id").filter(|id| id.is_string()),
            };
            into.extend(named.and_then(Value::as_str).map(str::to_owned));
            fields
                .values()
                .for_each(|field| named_templates(field, into));
        }
        Value::Array(items) => items.iter().for_each(|item| named_templates(item, into)),
        _ => {}
    }
}

#[test]
fn the_rm_fixtures_name_only_templates_the_seeded_cdr_serves() {
    let mut named = BTreeSet::new();
    for text in EVERY_RM {
        named_templates(&serde_json::from_str(text).unwrap(), &mut named);
    }
    assert_eq!(
        BTreeSet::from([ENCOUNTER_TEMPLATE_ID.to_owned(), TEMPLATE_ID.to_owned()]),
        named
    );
    let template = openehr_its::opt14::from_xml(ENCOUNTER_TEMPLATE).unwrap();
    assert_eq!(ENCOUNTER_TEMPLATE_ID, template.template_id.value);
    assert_eq!(
        BTreeSet::from(["DV_QUANTITY".to_owned()]),
        composition_types(&template, WEIGHT_PATH, Generation::V1_2, "").unwrap(),
        "the prototype's and the composition's weight is a quantity of the template"
    );
}

#[tokio::test]
async fn definitions_holding_every_rm_member_of_the_forms_are_valid_and_load() {
    const CASE: &str = "definitions_holding_every_rm_member_of_the_forms_are_valid_and_load";
    if !admitted(CASE) {
        return;
    }
    Box::pin(every_rm_member_through_the_api()).await;
}

async fn every_rm_member_through_the_api() {
    let case = Box::pin(case()).await;
    Seeder::new(case.cdr.base_url())
        .unwrap()
        .upload(ENCOUNTER_TEMPLATE)
        .await
        .unwrap();
    let module: Value = serde_json::from_str(&crate::evaluation_e2e::module()).unwrap();
    let (status, loaded) = case.post("/definition", &module).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    for text in EVERY_RM {
        valid_and_loaded(&case, text).await;
    }
}

/// A task definition the dependency case's work plan uses, invented for it.
const REVIEW_ID: &str = "org.example.hospital::openEHR-PROC-TASK_DEFINITION.review.v1.0.0-rc.1";

#[tokio::test]
async fn the_definitions_list_names_the_work_plans_that_use_a_task_definition() {
    const CASE: &str = "the_definitions_list_names_the_work_plans_that_use_a_task_definition";
    if !admitted(CASE) {
        return;
    }
    Box::pin(dependents_through_the_api()).await;
}

async fn dependents_through_the_api() {
    let case = Box::pin(case()).await;
    let review = json!({
        "_type": "TASK_DEFINITION",
        "definition_id": {"_type": "DEFINITION_ID", "value": REVIEW_ID},
        "archetype_node_id": "id1",
        "name": {"_type": "DV_TEXT", "value": "Review"},
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "description": {
            "_type": "RESOURCE_DESCRIPTION",
            "original_author": {"name": "author"},
            "lifecycle_state": "release_candidate"
        },
        "task_kind": "PERFORMABLE_TASK"
    });
    let (status, loaded) = case.post("/definition", &review).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let mut plan = work_plan("1.0.0", "Uses review");
    plan["plans"][0]["body"]["members"][1]["definition_ref"] =
        json!({"_type": "DEFINITION_ID", "value": REVIEW_ID});
    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let (status, other) = case
        .post("/definition", &work_plan("2.0.0", "Uses nothing"))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{other}");

    let encoded: String = url::form_urlencoded::byte_serialize(REVIEW_ID.as_bytes()).collect();
    let (status, listed) = case.get(&format!("/definition?dependency={encoded}")).await;
    assert_eq!(StatusCode::OK, status, "{listed}");
    let named: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|described| described["declared_id"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(vec![definition_id("1.0.0").as_str()], named, "{listed}");

    let plan_id: String =
        url::form_urlencoded::byte_serialize(definition_id("1.0.0").as_bytes()).collect();
    let (status, none) = case.get(&format!("/definition?dependency={plan_id}")).await;
    assert_eq!(StatusCode::OK, status, "{none}");
    assert_eq!(json!([]), none, "no definition uses the work plan");

    let (status, refused) = case.get("/definition?dependency=review").await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}");
}

#[tokio::test]
async fn the_definitions_list_takes_each_filter_of_list_definitions() {
    const CASE: &str = "the_definitions_list_takes_each_filter_of_list_definitions";
    if !admitted(CASE) {
        return;
    }
    Box::pin(filters_through_the_api()).await;
}

/// The declared identifiers `GET /definition?{query}` lists, in order.
async fn listed(case: &Case, query: &str) -> Vec<String> {
    let (status, listed) = case.get(&format!("/definition?{query}")).await;
    assert_eq!(StatusCode::OK, status, "{query}: {listed}");
    listed
        .as_array()
        .unwrap()
        .iter()
        .map(|described| described["declared_id"].as_str().unwrap().to_owned())
        .collect()
}

async fn filters_through_the_api() {
    let case = Box::pin(case()).await;
    let review = json!({
        "_type": "TASK_DEFINITION",
        "definition_id": {"_type": "DEFINITION_ID", "value": REVIEW_ID},
        "archetype_node_id": "id1",
        "name": {"_type": "DV_TEXT", "value": "Review"},
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "description": {
            "_type": "RESOURCE_DESCRIPTION",
            "original_author": {"name": "author"},
            "lifecycle_state": "release_candidate"
        },
        "task_kind": "PERFORMABLE_TASK"
    });
    let (status, loaded) = case.post("/definition", &review).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let mut plan = work_plan("1.0.0", "Uses review");
    plan["plans"][0]["body"]["members"][1]["definition_ref"] =
        json!({"_type": "DEFINITION_ID", "value": REVIEW_ID});
    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let (status, other) = case
        .post("/definition", &work_plan("2.0.0", "Uses nothing"))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{other}");
    let (first, second) = (definition_id("1.0.0"), definition_id("2.0.0"));

    assert_eq!(
        vec![REVIEW_ID.to_owned(), first.clone(), second.clone()],
        listed(&case, "namespace=org.example.hospital").await
    );
    assert_eq!(
        Vec::<String>::new(),
        listed(&case, "namespace=org.example").await
    );
    assert_eq!(
        vec![first.clone(), second.clone()],
        listed(&case, "concept=api_note").await
    );
    assert_eq!(
        vec![first.clone(), second.clone()],
        listed(&case, "class=WORK_PLAN").await
    );
    assert_eq!(
        vec![REVIEW_ID.to_owned()],
        listed(&case, "class=TASK_DEFINITION").await
    );
    assert_eq!(
        vec![second.clone()],
        listed(
            &case,
            "namespace=org.example.hospital&concept=api_note&class=WORK_PLAN&lifecycle_state=release_candidate&sort=uploaded&order=desc&fetch=1"
        )
        .await,
        "the filters combine with the sort and the page"
    );
    let review_id: String = url::form_urlencoded::byte_serialize(REVIEW_ID.as_bytes()).collect();
    assert_eq!(
        vec![first.clone()],
        listed(&case, &format!("dependency={review_id}&class=WORK_PLAN")).await
    );

    let path = format!("/definition/{REVIEW_ID}");
    let tag = case.tag(&path).await;
    let (status, _, moved) = case
        .act(
            Some("approver"),
            (reqwest::Method::PUT, &format!("{path}/lifecycle_state")),
            (Some(&tag), None),
            Some(&json!({"lifecycle_state": "rejected"})),
        )
        .await;
    assert_eq!(StatusCode::OK, status, "{moved}");
    assert_eq!(
        vec![REVIEW_ID.to_owned()],
        listed(&case, "lifecycle_state=rejected").await,
        "a move is the state the filter reads"
    );
    assert_eq!(
        vec![first, second],
        listed(&case, "lifecycle_state=release_candidate").await
    );

    for refused in [
        "namespace=1org",
        "concept=a",
        "class=work_plan",
        "lifecycle_state=unmanaged",
        "dependency=review",
    ] {
        let (status, answer) = case.get(&format!("/definition?{refused}")).await;
        assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}: {answer}");
        assert_eq!("P-REQUEST", code(&answer), "{refused}: {answer}");
    }
}
