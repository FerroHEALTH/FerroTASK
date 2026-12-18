// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task definition library (docs/architecture.md section 12): the
//! loaded task definitions, read by `list_definitions` with
//! `class=TASK_DEFINITION` (PROC 2.0.0 draft, "Definition operations"), a
//! find over them, and one definition's role, instructions, inputs, records
//! and the plans that use it, read by `list_definitions` with `dependency`.
//! A loaded version is read-only (PROC 2.0.0 draft, "Versioning"). Every
//! identifier and value here is invented.

use ferrotask_operator_api::artefact::{ApprovalState, Artefact, Described};
use ferrotask_operator_api::paths::REST;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::governance::json;
use crate::lifecycle::encoded;
use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, bearer, problem};

/// The published synthetic task definition.
const PUBLISHED: &str = "org.example::openEHR-PROC-TASK_DEFINITION.synthetic_step.v1.0.0";

/// A development version of another synthetic task definition.
const DEVELOPED: &str = "org.example::openEHR-PROC-TASK_DEFINITION.other_step.v1.1.0-alpha.1";

/// The synthetic work plan that uses [`PUBLISHED`].
const USER: &str = "org.example::openEHR-PROC-WORK_PLAN.synthetic_plan.v2.0.0";

/// The listing of `id` by `author`.
fn listed(id: &str, author: &str) -> Artefact {
    Artefact {
        content_hash: String::from("ab12"),
        kind: ArtefactKind::Tp,
        declared_id: id.to_owned(),
        version_label: id
            .rsplit_once(".v")
            .map_or("", |(_, version)| version)
            .to_owned(),
        authors: vec![author.to_owned()],
        approval_state: ApprovalState::Draft,
        uploaded_at: String::from("2026-12-01T09:00:00Z"),
    }
}

/// The draft's JSON of the synthetic task definition `id`.
fn task_json(id: &str) -> String {
    format!(
        r#"{{
        "_type": "TASK_DEFINITION",
        "original_language": {{"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"}},
        "definition_id": {{"_type": "DEFINITION_ID", "value": "{id}"}},
        "name": {{"_type": "DV_TEXT", "value": "Synthetic step"}},
        "context": [
            {{"_type": "PARAMETER_VARIABLE", "name": "synthetic_urgency", "type": "Integer", "is_mandatory": true, "description": "Synthetic urgency text."}}
        ],
        "task_kind": "PERFORMABLE_TASK",
        "instructions": {{"_type": "DV_TEXT", "value": "Synthetic instruction text."}},
        "performer": {{
            "_type": "PERFORMER_SPEC",
            "roles": [{{
                "_type": "DV_CODED_TEXT",
                "value": "Synthetic performer role",
                "defining_code": {{"_type": "CODE_PHRASE", "terminology_id": {{"_type": "TERMINOLOGY_ID", "value": "local"}}, "code_string": "at1"}}
            }}]
        }},
        "action": {{"_type": "ENTRY_ACTION", "template_id": {{"_type": "TEMPLATE_ID", "value": "synthetic.entry_template.v1"}}}}
    }}"#
    )
}

/// Mounts `GET /definition` narrowed by `filter` to `value`, answering
/// `rows` to the first token alone.
async fn mount_listing(console: &Console, filter: &str, value: &str, rows: &[Artefact]) {
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition")))
        .and(query_param(filter, value))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(json(&rows.to_vec())))
        .mount(&console.ferrotask)
        .await;
}

/// Mounts the definition `id` with the JSON `text`, tagged in `state`.
async fn mount_definition(console: &Console, id: &str, text: &str, state: &str) {
    let described = Described {
        artefact: listed(id, "Synthetic Author"),
        definition: serde_json::value::RawValue::from_string(text.to_owned())
            .expect("the definition is JSON"),
    };
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(id))))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", format!("\"{id}::ab12:{state}\"").as_str())
                .set_body_string(json(&described)),
        )
        .mount(&console.ferrotask)
        .await;
}

/// A console with an operator signed in, and the operator's cookie.
async fn signed_in() -> (Console, String) {
    let console = Console::start().await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    (console, cookie)
}

#[tokio::test]
async fn the_library_lists_each_task_definition_the_class_filter_answers() {
    let (console, cookie) = signed_in().await;
    mount_listing(
        &console,
        "class",
        "TASK_DEFINITION",
        &[
            listed(PUBLISHED, "Synthetic Author"),
            listed(DEVELOPED, "Other Synthetic Author"),
        ],
    )
    .await;
    let (response, body) = console.get("/task-definitions", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    for id in [PUBLISHED, DEVELOPED] {
        assert!(
            body.contains(&format!("/task-definitions/{}", encoded(id))),
            "{id} links to its page"
        );
    }
    assert!(
        body.contains("role=\"search\""),
        "the list has its find field"
    );
}

#[tokio::test]
async fn an_empty_library_says_no_task_definition_is_loaded() {
    let (console, cookie) = signed_in().await;
    mount_listing(&console, "class", "TASK_DEFINITION", &[]).await;
    let (response, body) = console.get("/task-definitions", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("No task definition is loaded."));
}

#[tokio::test]
async fn a_find_keeps_the_task_definitions_its_words_name() {
    let (console, cookie) = signed_in().await;
    mount_listing(
        &console,
        "class",
        "TASK_DEFINITION",
        &[
            listed(PUBLISHED, "Synthetic Author"),
            listed(DEVELOPED, "Other Synthetic Author"),
        ],
    )
    .await;
    let (response, body) = console
        .post("/task-definitions", &cookie, &[("q", "other_step")])
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains(&encoded(DEVELOPED)));
    assert!(
        !body.contains(&encoded(PUBLISHED)),
        "the find leaves out the definition its words do not name"
    );
    let (_, body) = console
        .post("/task-definitions", &cookie, &[("q", "no such words")])
        .await;
    assert!(body.contains("No task definition matches these words."));
}

#[tokio::test]
async fn a_task_definition_draws_its_role_instructions_inputs_records_and_users() {
    let (console, cookie) = signed_in().await;
    mount_definition(&console, PUBLISHED, &task_json(PUBLISHED), "published").await;
    mount_listing(
        &console,
        "dependency",
        PUBLISHED,
        &[listed(USER, "Synthetic Author")],
    )
    .await;
    let (response, body) = console
        .get(
            &format!("/task-definitions/{}", encoded(PUBLISHED)),
            &cookie,
        )
        .await;
    assert_eq!(StatusCode::OK, response.status());
    for drawn in [
        "Synthetic step",
        "PERFORMABLE_TASK",
        "Synthetic performer role",
        "Synthetic instruction text.",
        "synthetic_urgency",
        "Synthetic urgency text.",
        "synthetic.entry_template.v1",
    ] {
        assert!(body.contains(drawn), "the page draws {drawn}");
    }
    assert!(
        body.contains(&format!("/definitions/{}", encoded(USER))),
        "the plan that uses it links to its artefact page"
    );
    assert!(!body.contains("No loaded plan uses this definition."));
}

#[tokio::test]
async fn a_task_definition_no_plan_uses_says_so() {
    let (console, cookie) = signed_in().await;
    mount_definition(&console, DEVELOPED, &task_json(DEVELOPED), "development").await;
    mount_listing(&console, "dependency", DEVELOPED, &[]).await;
    let (response, body) = console
        .get(
            &format!("/task-definitions/{}", encoded(DEVELOPED)),
            &cookie,
        )
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("No loaded plan uses this definition."));
}

#[tokio::test]
async fn a_published_version_is_read_only_and_edits_as_a_new_version() {
    let (console, cookie) = signed_in().await;
    mount_definition(&console, PUBLISHED, &task_json(PUBLISHED), "published").await;
    mount_listing(&console, "dependency", PUBLISHED, &[]).await;
    let (_, body) = console
        .get(
            &format!("/task-definitions/{}", encoded(PUBLISHED)),
            &cookie,
        )
        .await;
    assert!(body.contains("This version is published and read-only."));
    assert!(
        body.contains(&format!("/definitions/{}/edit", encoded(PUBLISHED))),
        "Edit as a new version opens the authoring form of the next version"
    );
    assert!(
        !body.contains("<form method=\"post\" action=\"/task-definitions/"),
        "the page posts nothing to the definition"
    );
}

#[tokio::test]
async fn a_development_version_draws_no_published_notice() {
    let (console, cookie) = signed_in().await;
    mount_definition(&console, DEVELOPED, &task_json(DEVELOPED), "development").await;
    mount_listing(&console, "dependency", DEVELOPED, &[]).await;
    let (_, body) = console
        .get(
            &format!("/task-definitions/{}", encoded(DEVELOPED)),
            &cookie,
        )
        .await;
    assert!(!body.contains("This version is published and read-only."));
    assert!(body.contains(&format!("/definitions/{}/edit", encoded(DEVELOPED))));
}

#[tokio::test]
async fn a_library_read_the_scope_refuses_is_the_forbidden_page() {
    let (console, cookie) = signed_in().await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition")))
        .respond_with(problem(403, &[]))
        .mount(&console.ferrotask)
        .await;
    let (response, body) = console.get("/task-definitions", &cookie).await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_definition_read_the_scope_refuses_is_the_forbidden_page() {
    let (console, cookie) = signed_in().await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(PUBLISHED))))
        .respond_with(problem(403, &[]))
        .mount(&console.ferrotask)
        .await;
    let (response, body) = console
        .get(
            &format!("/task-definitions/{}", encoded(PUBLISHED)),
            &cookie,
        )
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_work_plan_is_no_task_definition_of_the_library() {
    let (console, cookie) = signed_in().await;
    let plan =
        include_str!("../../../../docs/drafts/proc/examples/sepsis_screening.work_plan.json");
    mount_definition(&console, USER, plan, "published").await;
    mount_listing(&console, "dependency", USER, &[]).await;
    let (response, _) = console
        .get(&format!("/task-definitions/{}", encoded(USER)), &cookie)
        .await;
    assert_eq!(StatusCode::NOT_FOUND, response.status());
}

#[tokio::test]
async fn a_definition_the_class_model_refuses_draws_no_part_of_it() {
    let (console, cookie) = signed_in().await;
    let refused =
        task_json(PUBLISHED).replacen("\"task_kind\"", "\"synthetic_member\": 1, \"task_kind\"", 1);
    mount_definition(&console, PUBLISHED, &refused, "published").await;
    mount_listing(&console, "dependency", PUBLISHED, &[]).await;
    let (response, body) = console
        .get(
            &format!("/task-definitions/{}", encoded(PUBLISHED)),
            &cookie,
        )
        .await;
    assert_eq!(StatusCode::BAD_GATEWAY, response.status());
    assert!(body.contains("The class model refuses this definition"));
    assert!(
        !body.contains("Synthetic instruction text."),
        "no part of a refused definition is drawn"
    );
}
