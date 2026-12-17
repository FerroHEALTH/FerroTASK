// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task definition and decision module forms (PROC 2.0.0 draft,
//! `TASK_DEFINITION`; CDS 3.0.0 draft master03, `DECISION_MODULE`, and
//! master10, `validate_module`), and a new version of a loaded artefact
//! written in its form under the next identifier of its state (PROC 2.0.0
//! draft, "Identification and versioning"), its signed-in editor added as a
//! contributor (docs/architecture.md section 12).

#![expect(
    clippy::disallowed_types,
    reason = "the tests compare the draft's JSON the console sends"
)]

use ferrotask_operator_api::artefact::{ApprovalState, Artefact, Described};
use ferrotask_operator_api::paths::REST;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;
use serde_json::Value;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::authoring::{
    AUTHOR, AUTHORED, PLAN_ID, SERVER_MESSAGE, field_findings, mount_dry_run, mount_load,
    plan_post, report, sent,
};
use crate::lifecycle::{encoded, location};
use crate::support::{Console, FIRST_TOKEN, SECOND_TOKEN, assert_no_error_body, problem};

/// The identifier of the authored task definition.
const TASK_ID: &str =
    "org.example.hospital::openEHR-PROC-TASK_DEFINITION.synthetic_check.v1.0.0-alpha.1";

/// The identifier of the authored decision module.
const MODULE_ID: &str = "org.example::synthetic_notes.v0.1.0-alpha.1";

/// The empty report of a definition that would load.
const CLEAN: &str = r#"{"_type":"VALIDATION_REPORT"}"#;

/// The post of the task definition form, then `intent`.
fn task_post(intent: &'static str) -> Vec<(&'static str, &'static str)> {
    vec![
        ("ferroui_tree_node", "TASK_DEFINITION "),
        ("/definition_id", TASK_ID),
        ("ferroui_tree_node", "DV_TEXT /name"),
        ("/name/value", "Synthetic check"),
        ("ferroui_tree_node", "Terminology_code /original_language"),
        ("/original_language/terminology_id", "ISO_639-1"),
        ("/original_language/terminology_version", ""),
        ("/original_language/code_string", "en"),
        ("/original_language/uri", ""),
        ("/archetype_node_id", ""),
        ("/task_kind", "PERFORMABLE_TASK"),
        ("ferroui_tree_node", "DV_TEXT /instructions"),
        ("/instructions/value", "Check the synthetic item."),
        ("/expected_duration", "PT10M"),
        ("ferroui_tree_list", "/context"),
        ("ferroui_tree_node", "LOCAL_VARIABLE /context/0"),
        ("/context/0/name", "checked"),
        ("/context/0/type", "Boolean"),
        ("/context/0/description", ""),
        ("/context/0/patient_derived", "false"),
        ("intent", intent),
    ]
}

/// The post of the decision module form, then `intent`.
fn module_post(intent: &'static str) -> Vec<(&'static str, &'static str)> {
    vec![
        ("ferroui_tree_node", "DECISION_MODULE "),
        ("/id", MODULE_ID),
        ("/kind", "calculator"),
        ("/language_version", "3.0.0-draft"),
        ("/rm_release", "1.2.0"),
        ("ferroui_tree_node", "Terminology_code /original_language"),
        ("/original_language/terminology_id", "ISO_639-1"),
        ("/original_language/terminology_version", ""),
        ("/original_language/code_string", "en"),
        ("/original_language/uri", ""),
        ("/population", "population_text"),
        ("/intended_users", "users_tests"),
        ("/automation_ceiling", "proposal"),
        ("ferroui_tree_node", "RESOURCE_DESCRIPTION /description"),
        ("ferroui_tree_list", "/description/details"),
        (
            "ferroui_tree_node",
            "RESOURCE_DESCRIPTION_ITEM /description/details/0",
        ),
        (
            "ferroui_tree_node",
            "Terminology_code /description/details/0/language",
        ),
        (
            "/description/details/0/language/terminology_id",
            "ISO_639-1",
        ),
        ("/description/details/0/language/terminology_version", ""),
        ("/description/details/0/language/code_string", "en"),
        ("/description/details/0/language/uri", ""),
        (
            "/description/details/0/purpose",
            "Count synthetic notes, for tests only.",
        ),
        ("/description/details/0/use", ""),
        ("/description/details/0/misuse", "Not for clinical use."),
        ("ferroui_tree_node", "LIFECYCLE_RECORD /lifecycle"),
        ("ferroui_tree_check", "/lifecycle/experimental"),
        ("/lifecycle/experimental", "true"),
        ("ferroui_tree_list", "/data_requirements"),
        ("ferroui_tree_list", "/outputs"),
        ("ferroui_tree_node", "OUTPUT_DEFINITION /outputs/0"),
        ("/outputs/0/name", "note_count"),
        ("/outputs/0/type", "Integer"),
        ("/outputs/0/expression", "1"),
        ("/outputs/0/action_class", "observation_note"),
        ("ferroui_tree_node", "MODULE_TERMINOLOGY /terminology"),
        ("ferroui_tree_list", "/terminology/term_definitions"),
        (
            "ferroui_tree_node",
            "TERM_SET /terminology/term_definitions/0",
        ),
        ("/terminology/term_definitions/0/language", "en"),
        ("ferroui_tree_list", "/terminology/term_definitions/0/terms"),
        (
            "ferroui_tree_node",
            "TERM /terminology/term_definitions/0/terms/0",
        ),
        ("/terminology/term_definitions/0/terms/0/code", "note_count"),
        (
            "/terminology/term_definitions/0/terms/0/text",
            "Number of notes",
        ),
        ("/terminology/term_definitions/0/terms/0/description", ""),
        ("ferroui_tree_node", "DEPENDENCY_MANIFEST /dependencies"),
        ("/dependencies/rm_release", "1.2.0"),
        ("ferroui_tree_list", "/dependencies/artefacts"),
        ("intent", intent),
    ]
}

#[tokio::test]
async fn a_task_definition_is_checked_and_saved() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    mount_dry_run(&console, ResponseTemplate::new(200).set_body_string(CLEAN)).await;
    mount_load(
        &console,
        ResponseTemplate::new(201).set_body_string(format!(r#"{{"uid":"{TASK_ID}"}}"#)),
    )
    .await;
    let (response, body) = console
        .post("/authoring/task-definition", &cookie, &task_post("check"))
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("The dry run refuses nothing."));
    let checked = sent(&console, true).await;
    let definition = &checked[0];
    assert_eq!("TASK_DEFINITION", definition["_type"]);
    assert_eq!(TASK_ID, definition["definition_id"]["value"]);
    assert_eq!("PERFORMABLE_TASK", definition["task_kind"]);
    assert_eq!(
        "Check the synthetic item.",
        definition["instructions"]["value"]
    );
    assert_eq!("development", definition["description"]["lifecycle_state"]);
    assert_eq!(AUTHOR, definition["description"]["original_author"]["name"]);
    assert_eq!("LOCAL_VARIABLE", definition["context"][0]["_type"]);
    assert_eq!(false, definition["context"][0]["patient_derived"]);
    let (response, _) = console
        .post("/authoring/task-definition", &cookie, &task_post("save"))
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("/definitions/{}?done=loaded", encoded(TASK_ID)),
        location(&response)
    );
    assert_eq!(vec![definition.clone()], sent(&console, false).await);
}

#[tokio::test]
async fn a_decision_module_is_checked_and_saved() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    mount_dry_run(&console, ResponseTemplate::new(200).set_body_string(CLEAN)).await;
    mount_load(
        &console,
        ResponseTemplate::new(201).set_body_string(format!(r#"{{"uid":"{MODULE_ID}"}}"#)),
    )
    .await;
    let (response, body) = console
        .post("/authoring/decision-module", &cookie, &module_post("check"))
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("The dry run refuses nothing."));
    let checked = sent(&console, true).await;
    let module = &checked[0];
    assert_eq!("DECISION_MODULE", module["_type"]);
    assert_eq!(MODULE_ID, module["id"]["value"]);
    assert_eq!(true, module["lifecycle"]["experimental"]);
    assert_eq!(serde_json::json!(["users_tests"]), module["intended_users"]);
    assert_eq!("development", module["description"]["lifecycle_state"]);
    assert_eq!(AUTHOR, module["description"]["original_author"]["name"]);
    assert_eq!(
        "Not for clinical use.",
        module["description"]["details"][0]["misuse"]
    );
    assert_eq!(
        "Number of notes",
        module["terminology"]["term_definitions"][0]["terms"][0]["text"]
    );
    let (response, _) = console
        .post("/authoring/decision-module", &cookie, &module_post("save"))
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(vec![module.clone()], sent(&console, false).await);
}

#[tokio::test]
async fn a_module_load_check_refusal_is_drawn_on_its_field() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let pointer = "/terminology/term_definitions/0/terms/0/text";
    mount_dry_run(
        &console,
        ResponseTemplate::new(200).set_body_string(report(&[(
            "L-TERM-TEXT",
            "openehr_cds",
            pointer,
        )])),
    )
    .await;
    let (response, body) = console
        .post("/authoring/decision-module", &cookie, &module_post("save"))
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    let placed = field_findings(&body, pointer);
    assert!(placed.contains(">L-TERM-TEXT<"));
    assert!(placed.contains("Refused under the load check its code names."));
    assert!(!body.contains(SERVER_MESSAGE));
    assert_eq!(Vec::<Value>::new(), sent(&console, false).await);
}

/// Mounts the read of the artefact `id` of `kind` holding `definition`.
pub(crate) async fn mount_artefact(
    console: &Console,
    id: &str,
    kind: ArtefactKind,
    definition: &str,
) {
    let label = id.rsplit_once(".v").map_or("", |(_, label)| label);
    let described = Described {
        artefact: Artefact {
            content_hash: String::from("5e7a0c11"),
            kind,
            declared_id: id.to_owned(),
            version_label: label.to_owned(),
            authors: vec![String::from(AUTHOR)],
            approval_state: ApprovalState::Draft,
            uploaded_at: String::from("2026-12-01T09:00:00Z"),
        },
        definition: serde_json::value::RawValue::from_string(definition.to_owned())
            .expect("the fixture is JSON"),
    };
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(id))))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(serde_json::to_string(&described).expect("it serializes")),
        )
        .mount(&console.ferrotask)
        .await;
}

#[tokio::test]
async fn a_new_version_opens_under_the_next_identifier_and_names_its_editor() {
    let console = Console::start().await;
    mount_artefact(&console, PLAN_ID, ArtefactKind::Tp, AUTHORED).await;
    mount_dry_run(&console, ResponseTemplate::new(200).set_body_string(CLEAN)).await;
    let next = "org.example.hospital::openEHR-PROC-WORK_PLAN.authored_round.v1.0.0-rc.2";
    mount_load(
        &console,
        ResponseTemplate::new(201).set_body_string(format!(r#"{{"uid":"{next}"}}"#)),
    )
    .await;
    let cookie = console.sign_in("Second Editor", SECOND_TOKEN).await;
    let (response, body) = console
        .get(&format!("/definitions/{}/edit", encoded(PLAN_ID)), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains(&format!("value=\"{next}\"")),
        "the next identifier"
    );
    assert!(
        body.contains("Record the synthetic round.</textarea>"),
        "the content"
    );
    assert!(
        body.contains("name=\"source\""),
        "the version names its source"
    );
    let mut post = plan_post(&[("source", PLAN_ID), ("intent", "save")]);
    post[1] = ("/definition_id", next);
    let (response, _) = console.post("/authoring/work-plan", &cookie, &post).await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    let loaded = sent(&console, false).await;
    let description = &loaded[0]["description"];
    assert_eq!(AUTHOR, description["original_author"]["name"]);
    assert_eq!(
        serde_json::json!(["Second Editor"]),
        description["other_contributors"]
    );
    assert_eq!(next, loaded[0]["definition_id"]["value"]);
}

#[tokio::test]
async fn a_version_with_a_coded_name_opens_in_its_form() {
    let console = Console::start().await;
    let mut more: Value = serde_json::from_str(AUTHORED).expect("the fixture is JSON");
    more["plans"][0]["body"]["members"][0]["name"] = serde_json::json!({
        "_type": "DV_CODED_TEXT", "value": "Record",
        "defining_code": {"terminology_id": {"value": "local"}, "code_string": "at1"}
    });
    mount_artefact(&console, PLAN_ID, ArtefactKind::Tp, &more.to_string()).await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/definitions/{}/edit", encoded(PLAN_ID)), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("name=\"/plans/0/body/members/0/name/defining_code/code_string\""));
    assert!(body.contains("value=\"at1\""));
}

#[tokio::test]
async fn a_version_that_does_not_read_as_its_draft_opens_in_no_form() {
    let console = Console::start().await;
    let mut broken: Value = serde_json::from_str(AUTHORED).expect("the fixture is JSON");
    broken["plans"] = serde_json::json!("no task plans");
    mount_artefact(&console, PLAN_ID, ArtefactKind::Tp, &broken.to_string()).await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/definitions/{}/edit", encoded(PLAN_ID)), &cookie)
        .await;
    assert_eq!(StatusCode::BAD_GATEWAY, response.status());
    assert!(body.contains("does not read as its draft"));
    assert!(!body.contains("name=\"intent\""), "no form is drawn");
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_new_version_the_grant_does_not_reach_is_refused() {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(PLAN_ID))))
        .respond_with(problem(403, &[]))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/definitions/{}/edit", encoded(PLAN_ID)), &cookie)
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert_no_error_body(&body);
    let post = plan_post(&[("source", PLAN_ID), ("intent", "check")]);
    let (response, body) = console.post("/authoring/work-plan", &cookie, &post).await;
    assert_eq!(
        StatusCode::FORBIDDEN,
        response.status(),
        "the source is read first"
    );
    assert_no_error_body(&body);
    assert_eq!(Vec::<Value>::new(), sent(&console, true).await);
}

#[tokio::test]
async fn every_new_form_draws_its_original_language_in_iso_639_1() {
    let console = Console::start().await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    for form in ["work-plan", "task-definition", "decision-module"] {
        let (response, body) = console.get(&format!("/authoring/{form}"), &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{form}");
        assert!(
            body.contains("value=\"ISO_639-1\""),
            "the new {form} form names the language's terminology"
        );
        assert!(
            body.contains("value=\"en\""),
            "the new {form} form starts in the console's language"
        );
    }
}
