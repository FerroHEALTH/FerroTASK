// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The authoring forms of the definitions area (docs/architecture.md
//! section 12): a work plan written in FerroUI's tree form, changed by its
//! own buttons with no call, checked by the dry run (PROC 2.0.0 draft,
//! `validate_definition`) with each refusal drawn on the place its JSON
//! Pointer names and its code, and saved by `POST /definition`; every
//! refusal of the server and of the console answered in the console's own
//! words.

#![expect(
    clippy::disallowed_types,
    reason = "the tests compare the draft's JSON the console sends"
)]

use ferrotask_operator_api::paths::REST;
use http::StatusCode;
use serde_json::Value;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, ResponseTemplate};

use crate::lifecycle::{encoded, location};
use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, coded_problem, problem};

/// The work plan the form below writes, as the console sends it.
pub(crate) const AUTHORED: &str = include_str!("../fixtures/authored_work_plan.json");

/// The identifier of the authored work plan.
pub(crate) const PLAN_ID: &str =
    "org.example.hospital::openEHR-PROC-WORK_PLAN.authored_round.v1.0.0-rc.1";

/// The signed-in author.
pub(crate) const AUTHOR: &str = "Synthetic Author";

/// The message every synthetic report carries, which no page may draw.
pub(crate) const SERVER_MESSAGE: &str = "synthetic server message";

/// The post of the work plan form holding the authored plan, then `more`.
pub(crate) fn plan_post(
    more: &[(&'static str, &'static str)],
) -> Vec<(&'static str, &'static str)> {
    let mut post = vec![
        ("ferroui_tree_node", "WORK_PLAN "),
        ("/definition_id", PLAN_ID),
        ("ferroui_tree_node", "DV_TEXT /name"),
        ("/name/value", "Authored round"),
        ("ferroui_tree_node", "Terminology_code /original_language"),
        ("/original_language/terminology_id", "ISO_639-1"),
        ("/original_language/terminology_version", ""),
        ("/original_language/code_string", "en"),
        ("/original_language/uri", ""),
        ("/archetype_node_id", "id1"),
        ("/subject_kind", "individual"),
        ("ferroui_tree_list", "/context"),
        ("ferroui_tree_list", "/plans"),
        ("ferroui_tree_node", "TASK_PLAN /plans/0"),
        ("/plans/0/id", "p1"),
        ("ferroui_tree_node", "DV_TEXT /plans/0/name"),
        ("/plans/0/name/value", "Round"),
        ("/plans/0/archetype_node_id", "id2"),
        ("ferroui_tree_node", "TASK_GROUP /plans/0/body"),
        ("/plans/0/body/id", "body"),
        ("ferroui_tree_node", "DV_TEXT /plans/0/body/name"),
        ("/plans/0/body/name/value", "Body"),
        ("/plans/0/body/archetype_node_id", "id8"),
        ("/plans/0/body/required", "true"),
        ("/plans/0/body/ordering", "sequential"),
        ("/plans/0/body/join", "all"),
        ("/plans/0/body/join_count", ""),
        ("ferroui_tree_list", "/plans/0/body/members"),
        (
            "ferroui_tree_node",
            "PERFORMABLE_TASK /plans/0/body/members/0",
        ),
        ("/plans/0/body/members/0/id", "record"),
        ("ferroui_tree_node", "DV_TEXT /plans/0/body/members/0/name"),
        ("/plans/0/body/members/0/name/value", "Record"),
        ("/plans/0/body/members/0/archetype_node_id", "id9"),
        ("/plans/0/body/members/0/required", "true"),
        (
            "ferroui_tree_node",
            "DV_TEXT /plans/0/body/members/0/description",
        ),
        (
            "/plans/0/body/members/0/description/value",
            "Record the synthetic round.",
        ),
        ("/plans/0/body/members/0/definition_ref", ""),
        ("/plans/0/body/members/0/expected_duration", ""),
    ];
    post.extend_from_slice(more);
    post
}

/// A `VALIDATION_REPORT` refusing each `(code, terminology, pointer)`, with
/// a message no page may draw.
pub(crate) fn report(refusals: &[(&str, &str, &str)]) -> String {
    let codes: Vec<Value> = refusals
        .iter()
        .map(|(code, terminology, _)| {
            serde_json::json!({
                "_type": "DV_CODED_TEXT", "value": code,
                "defining_code": {"terminology_id": {"value": terminology}, "code_string": code}
            })
        })
        .collect();
    let pointers: Vec<&str> = refusals.iter().map(|(_, _, pointer)| *pointer).collect();
    let messages = vec![SERVER_MESSAGE; refusals.len()];
    serde_json::json!({
        "_type": "VALIDATION_REPORT", "refusals": codes, "pointers": pointers, "messages": messages
    })
    .to_string()
}

/// Mounts the dry run, answering `report`.
pub(crate) async fn mount_dry_run(console: &Console, answer: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path(format!("{REST}/definition")))
        .and(query_param("dry_run", "true"))
        .respond_with(answer)
        .mount(&console.ferrotask)
        .await;
}

/// Mounts the load, answering `answer`.
pub(crate) async fn mount_load(console: &Console, answer: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path(format!("{REST}/definition")))
        .and(query_param_is_missing("dry_run"))
        .respond_with(answer)
        .mount(&console.ferrotask)
        .await;
}

/// The bodies the server received at `POST /definition`, the dry runs
/// first when `dry` and the loads otherwise.
pub(crate) async fn sent(console: &Console, dry: bool) -> Vec<Value> {
    console
        .ferrotask
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|request| request.method.as_str() == "POST")
        .filter(|request| request.url.path() == format!("{REST}/definition"))
        .filter(|request| request.url.query() == dry.then_some("dry_run=true"))
        .map(|request| serde_json::from_slice(&request.body).expect("the console sends JSON"))
        .collect()
}

/// The list of findings the form draws under the field at `pointer`, found
/// by the id FerroUI gives it: `/` written `.` and any other character
/// outside letters, digits and `-` as `_` and its hexadecimal byte.
pub(crate) fn field_findings<'a>(body: &'a str, pointer: &str) -> &'a str {
    let encoded: String = pointer
        .bytes()
        .map(|byte| match byte {
            b'/' => String::from("."),
            b'-' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => char::from(byte).to_string(),
            other => format!("_{other:02x}"),
        })
        .collect();
    let id = format!("id=\"authoring-f{encoded}-error\"");
    let start = body
        .find(&id)
        .unwrap_or_else(|| panic!("no findings under {pointer}"));
    let rest = body.get(start..).expect("the list starts on a character");
    rest.get(..rest.find("</ul>").expect("the list ends"))
        .expect("the list ends on a character")
}

#[tokio::test]
async fn each_kind_draws_its_blank_form_and_an_unknown_kind_is_not_found() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    for (form, field) in [
        ("work-plan", "/definition_id"),
        ("task-definition", "/task_kind"),
        (
            "decision-module",
            "/terminology/term_definitions/0/terms/0/code",
        ),
    ] {
        let (response, body) = console.get(&format!("/authoring/{form}"), &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{form}");
        assert!(
            body.contains(&format!("name=\"{field}\"")),
            "{form}: {field}"
        );
        assert!(body.contains("name=\"intent\" value=\"check\""), "{form}");
        assert!(body.contains("name=\"intent\" value=\"save\""), "{form}");
    }
    let (response, _) = console.get("/authoring/unknown-kind", &cookie).await;
    assert_eq!(StatusCode::NOT_FOUND, response.status());
    assert_eq!(
        Vec::<Value>::new(),
        sent(&console, true).await,
        "drawing calls nothing"
    );
}

#[tokio::test]
async fn the_definitions_list_offers_each_form() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition")))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .mount(&console.ferrotask)
        .await;
    let (response, body) = console.get("/definitions", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    for form in ["work-plan", "task-definition", "decision-module"] {
        assert!(
            body.contains(&format!("href=\"/authoring/{form}\"")),
            "{form}"
        );
    }
}

#[tokio::test]
async fn adding_a_group_draws_it_with_its_first_member_and_calls_nothing() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let post = plan_post(&[(
        "ferroui_tree_action",
        "add TASK_GROUP /plans/0/body/members",
    )]);
    let (response, body) = console.post("/authoring/work-plan", &cookie, &post).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("name=\"/plans/0/body/members/1/id\""));
    assert!(body.contains("name=\"/plans/0/body/members/1/members/0/id\""));
    assert!(
        body.contains("Record the synthetic round.</textarea>"),
        "the post is kept"
    );
    let post = plan_post(&[("ferroui_tree_action", "remove /plans/0/body/members/0")]);
    let (response, body) = console.post("/authoring/work-plan", &cookie, &post).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(!body.contains("name=\"/plans/0/body/members/0/id\""));
    assert_eq!(
        0,
        console
            .ferrotask
            .received_requests()
            .await
            .unwrap_or_default()
            .len(),
        "a change of the tree calls nothing"
    );
}

#[tokio::test]
async fn a_work_plan_is_checked_by_the_dry_run_and_saved() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    mount_dry_run(
        &console,
        ResponseTemplate::new(200).set_body_string(r#"{"_type":"VALIDATION_REPORT"}"#),
    )
    .await;
    mount_load(
        &console,
        ResponseTemplate::new(201).set_body_string(format!(r#"{{"uid":"{PLAN_ID}"}}"#)),
    )
    .await;
    let (response, body) = console
        .post(
            "/authoring/work-plan",
            &cookie,
            &plan_post(&[("intent", "check")]),
        )
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains("The dry run refuses nothing."),
        "the clean notice"
    );
    let expected: Value = serde_json::from_str(AUTHORED).expect("the fixture is JSON");
    assert_eq!(vec![expected.clone()], sent(&console, true).await);
    assert_eq!(
        Vec::<Value>::new(),
        sent(&console, false).await,
        "a check loads nothing"
    );

    let (response, _) = console
        .post(
            "/authoring/work-plan",
            &cookie,
            &plan_post(&[("intent", "save")]),
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("/definitions/{}?done=loaded", encoded(PLAN_ID)),
        location(&response)
    );
    assert_eq!(2, sent(&console, true).await.len(), "a save checks first");
    assert_eq!(vec![expected], sent(&console, false).await);
}

#[tokio::test]
async fn each_refusal_is_drawn_on_its_field_and_one_naming_no_field_at_the_top() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let refusals = [
        ("D3", "openehr_proc", "/plans/0/body/members/0/id"),
        ("D5", "openehr_proc", "/nowhere/7"),
    ];
    mount_dry_run(
        &console,
        ResponseTemplate::new(200).set_body_string(report(&refusals)),
    )
    .await;
    for intent in ["check", "save"] {
        let (response, body) = console
            .post(
                "/authoring/work-plan",
                &cookie,
                &plan_post(&[("intent", intent)]),
            )
            .await;
        assert_eq!(
            StatusCode::UNPROCESSABLE_ENTITY,
            response.status(),
            "{intent}"
        );
        let placed = field_findings(&body, "/plans/0/body/members/0/id");
        assert!(placed.contains(">D3<"), "{intent}: D3 on its field");
        assert!(placed.contains("Refused under the definition rule its code names."));
        assert!(
            body.contains("<span class=\"fui-diag-where\">/nowhere/7</span>"),
            "{intent}: a pointer naming no field is drawn at the top"
        );
        assert!(body.contains(">D5<"), "{intent}: with its code");
        assert!(!body.contains(SERVER_MESSAGE), "{intent}: no server prose");
    }
    assert_eq!(
        Vec::<Value>::new(),
        sent(&console, false).await,
        "a refused save loads nothing"
    );
}

#[tokio::test]
async fn the_console_refuses_what_does_not_read_before_any_call() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let mut published = plan_post(&[("intent", "check")]);
    published[1] = (
        "/definition_id",
        "org.example.hospital::openEHR-PROC-WORK_PLAN.authored_round.v1.0.0",
    );
    let (response, body) = console
        .post("/authoring/work-plan", &cookie, &published)
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(field_findings(&body, "/definition_id").contains("Give a version label"));
    let mut counted = plan_post(&[("intent", "check")]);
    counted.retain(|(name, _)| *name != "/plans/0/body/join_count");
    counted.push(("/plans/0/body/join_count", "several"));
    let (response, body) = console
        .post("/authoring/work-plan", &cookie, &counted)
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(field_findings(&body, "/plans/0/body/join_count").contains("Give a whole number."));
    assert_eq!(
        Vec::<Value>::new(),
        sent(&console, true).await,
        "nothing reaches the server"
    );
}

#[tokio::test]
async fn a_post_the_form_never_makes_is_refused() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    for post in [
        plan_post(&[("/timeline_origin", "surgery"), ("intent", "check")]),
        plan_post(&[("intent", "publish")]),
        plan_post(&[("ferroui_tree_action", "add DECISION_MODULE /plans")]),
        vec![
            ("ferroui_tree_node", "WORK_PLAN "),
            ("ferroui_tree_bogus", "x"),
        ],
        plan_post(&[]),
    ] {
        let (response, body) = console.post("/authoring/work-plan", &cookie, &post).await;
        assert_eq!(StatusCode::BAD_REQUEST, response.status(), "{post:?}");
        assert!(
            body.contains("post did not read, so the form starts again"),
            "{post:?}"
        );
    }
    let mut module_root = plan_post(&[("intent", "check")]);
    module_root[0] = ("ferroui_tree_node", "DECISION_MODULE ");
    let (response, _) = console
        .post("/authoring/work-plan", &cookie, &module_root)
        .await;
    assert_eq!(StatusCode::BAD_REQUEST, response.status());
    assert_eq!(
        Vec::<Value>::new(),
        sent(&console, true).await,
        "nothing reaches the server"
    );
}

#[tokio::test]
async fn a_load_the_server_refuses_draws_its_code_at_the_top() {
    let console = Console::start().await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    mount_dry_run(
        &console,
        ResponseTemplate::new(200).set_body_string(r#"{"_type":"VALIDATION_REPORT"}"#),
    )
    .await;
    mount_load(&console, coded_problem(409, &["P-IDENTIFIER"])).await;
    let (response, body) = console
        .post(
            "/authoring/work-plan",
            &cookie,
            &plan_post(&[("intent", "save")]),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains(">P-IDENTIFIER<"));
    assert!(body.contains("The load is refused under the code shown."));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_person_whose_grant_does_not_cover_the_kind_is_refused() {
    for (status, dry) in [(403, true), (403, false), (401, true)] {
        let console = Console::start().await;
        let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
        if dry {
            mount_dry_run(&console, problem(status, &[])).await;
        } else {
            mount_dry_run(
                &console,
                ResponseTemplate::new(200).set_body_string(r#"{"_type":"VALIDATION_REPORT"}"#),
            )
            .await;
            mount_load(&console, problem(status, &[])).await;
        }
        let (response, body) = console
            .post(
                "/authoring/work-plan",
                &cookie,
                &plan_post(&[("intent", "save")]),
            )
            .await;
        if status == 401 {
            assert_eq!(StatusCode::SEE_OTHER, response.status());
            assert!(location(&response).starts_with("/sign-in/unrenewed"));
        } else {
            assert_eq!(StatusCode::FORBIDDEN, response.status(), "dry {dry}");
            assert_no_error_body(&body);
        }
    }
}

#[tokio::test]
async fn a_sign_in_with_no_name_records_no_author_and_calls_nothing() {
    let console = Console::start().await;
    let cookie = console.sign_in("", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/authoring/work-plan",
            &cookie,
            &plan_post(&[("intent", "check")]),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Your sign-in carries no name"));
    assert_eq!(Vec::<Value>::new(), sent(&console, true).await);
}
