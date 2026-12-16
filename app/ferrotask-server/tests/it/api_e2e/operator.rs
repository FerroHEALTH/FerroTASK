// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator API over the store (`docs/architecture.md` section 12): an
//! operator lists, reads and follows the history of a running execution
//! sealed under its patient's key, sees no patient identifier, and every
//! view stores its access record naming the EHR, or answers nothing. The
//! governance views name no patient and store no access record.

use super::*;

use std::collections::BTreeMap;

use ferrotask_operator_api::settings::Group;
use ferrotask_operator_api::settings::schema::Roles;
use ferrotask_operator_api::sort::{
    ActionKey, DeploymentKey, Direction, ExecutionKey, Key, RateKey,
};
use ferrotask_server::api::operator;

/// The CDR base URL the case's `cdr` setting names.
const CDR: &str = "https://cdr.example.org/rest/openehr/v1/";

/// The operator API over the case's stores, behind the guard, each view
/// recorded in `log`; its base URL, its server and the token of an
/// operator.
async fn operator_api(
    case: &Case,
    log: &AccessLog,
) -> (
    String,
    tokio::task::JoinHandle<()>,
    String,
    tempfile::TempDir,
) {
    let api = api_as(
        &case.stores,
        case.service.clone(),
        (adapter(&case.cdr), Keyring::default()),
        log,
        Person::new(NURSE, []),
        Vec::new(),
    )
    .await;
    let key = crate::smart::ml_dsa("operator-key");
    let routes = Router::new().nest(operator::BASE, operator::routes().router(api));
    let (app, claims, keys) = crate::smart::guarded(routes, &[&key], "", "");
    claims.set(Roles {
        operator: Some(String::from("ward-operator")),
        ..Roles::default()
    });
    let token = crate::smart::token(
        &key,
        "operator-1",
        "user/admin-operator.r",
        &["ward-operator"],
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "http://{}{}",
        listener.local_addr().unwrap(),
        operator::BASE
    );
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, server, token, keys)
}

/// A running execution of the case's EHR, its uid.
async fn running(case: &Case) -> String {
    let plan = work_plan("1.0.0", "Operator note");
    let (_, loaded) = case.post("/definition", &plan).await;
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert!(status.is_success(), "{activated}");
    crate::hooks_e2e::set(
        &case.stores,
        Group::Cdr,
        &format!(r#"{{"base_url":"{CDR}"}}"#),
    )
    .await;
    execution
}

/// The status and body of an operator `GET` of `path` with `token`.
async fn read(case: &Case, base: &str, path: &str, token: &str) -> (StatusCode, Value, String) {
    let response = case
        .client
        .get(format!("{base}{path}"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, body, text)
}

#[tokio::test]
async fn an_operator_reads_a_running_execution_without_its_patient_and_each_view_is_recorded() {
    const CASE: &str =
        "an_operator_reads_a_running_execution_without_its_patient_and_each_view_is_recorded";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(viewed())).await;
}

async fn viewed() {
    let case = Box::pin(case()).await;
    let execution = running(&case).await;
    let (log, records) = crate::access::memory();
    let (base, _server, token, _keys) = operator_api(&case, &log).await;
    for (path, operation) in [
        (
            String::from("/work_plan_execution?status=active"),
            "list_executions",
        ),
        (format!("/work_plan_execution/{execution}"), "get_execution"),
        (
            format!("/work_plan_execution/{execution}/history"),
            "read_history",
        ),
    ] {
        let before = records.records().len();
        let (status, body, text) = read(&case, &base, &path, &token).await;
        assert_eq!(StatusCode::OK, status, "{path}: {text}");
        for patient in [&case.ehr_id, &case.subject_id, &case.namespace] {
            assert!(
                !text.contains(patient.as_str()),
                "{path} names the patient: {text}"
            );
        }
        assert!(!text.contains("\"subject\""), "{path}: {text}");
        let stored = records.records();
        assert_eq!(before + 1, stored.len(), "{path} stores one record");
        let record = stored.last().unwrap();
        assert_eq!(operation, record.request.operation);
        assert_eq!("operator-1", record.accessor.subject);
        assert_eq!(
            vec![(CDR.to_owned(), case.ehr_id.clone())],
            record
                .subject
                .ehrs
                .iter()
                .map(|ehr| (ehr.endpoint.clone(), ehr.ehr_id.clone()))
                .collect::<Vec<_>>(),
            "{path}"
        );
        assert!(body.is_object(), "{path}");
    }
    let (_, listed, _) = read(&case, &base, "/work_plan_execution", &token).await;
    assert!(
        listed["executions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["uid"] == execution.as_str()),
        "{listed}"
    );
    let (_, read_one, _) = read(
        &case,
        &base,
        &format!("/work_plan_execution/{execution}"),
        &token,
    )
    .await;
    assert_eq!("active", read_one["status"]);
    assert!(
        !read_one["items"].as_array().unwrap().is_empty(),
        "{read_one}"
    );
    let (_, history, _) = read(
        &case,
        &base,
        &format!("/work_plan_execution/{execution}/history"),
        &token,
    )
    .await;
    assert!(
        history["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event.get("actor").is_none() && event.get("change").is_none()),
        "{history}"
    );
}

#[tokio::test]
async fn an_operator_view_whose_access_record_cannot_be_stored_shows_nothing() {
    const CASE: &str = "an_operator_view_whose_access_record_cannot_be_stored_shows_nothing";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(unrecorded())).await;
}

async fn unrecorded() {
    let case = Box::pin(case()).await;
    let execution = running(&case).await;
    for log in [crate::access::full(), crate::access::lost()] {
        let (base, _server, token, _keys) = operator_api(&case, &log).await;
        for path in [
            String::from("/work_plan_execution"),
            format!("/work_plan_execution/{execution}"),
            format!("/work_plan_execution/{execution}/history"),
        ] {
            let (status, body, text) = read(&case, &base, &path, &token).await;
            assert_eq!(StatusCode::SERVICE_UNAVAILABLE, status, "{path}: {text}");
            assert_eq!("P-UNAVAILABLE", code(&body), "{path}");
            assert!(!text.contains("\"status\":\"active\""), "{path}: {text}");
        }
    }
}

#[tokio::test]
async fn an_operator_reads_the_governance_views_without_a_patient_or_an_access_record() {
    const CASE: &str =
        "an_operator_reads_the_governance_views_without_a_patient_or_an_access_record";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(governance())).await;
}

async fn governance() {
    let case = Box::pin(case()).await;
    running(&case).await;
    let (log, records) = crate::access::memory();
    let (base, _server, token, _keys) = operator_api(&case, &log).await;
    let mut answers = BTreeMap::new();
    for path in [
        "/deployment",
        "/queue",
        "/acceptance_rate",
        "/operator_action",
    ] {
        let (status, body, text) = read(&case, &base, path, &token).await;
        assert_eq!(StatusCode::OK, status, "{path}: {text}");
        for patient in [&case.ehr_id, &case.subject_id, &case.namespace] {
            assert!(
                !text.contains(patient.as_str()),
                "{path} names the patient: {text}"
            );
        }
        answers.insert(path, body);
    }
    assert!(
        records.records().is_empty(),
        "a view that shows no instance stores no access record"
    );
    assert!(answers["/deployment"]["deployments"].is_array());
    assert!(answers["/queue"]["scheduler"]["armed"].is_i64());
    assert!(answers["/acceptance_rate"]["artefacts"].is_array());
    assert!(
        answers["/operator_action"]["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|action| action["type"] == "artefact_upload"),
        "{}",
        answers["/operator_action"]
    );
    assert!(
        answers["/operator_action"]["actions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|action| action["made_at"]
                .as_str()
                .is_some_and(|made_at| made_at.ends_with('Z'))),
        "every action names when its change was made: {}",
        answers["/operator_action"]
    );
}

#[tokio::test]
async fn each_operator_list_sorts_by_each_of_its_keys_and_refuses_any_other() {
    const CASE: &str = "each_operator_list_sorts_by_each_of_its_keys_and_refuses_any_other";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(sorted())).await;
}

/// The keys `K` sorts by, as the query parameter names them.
fn keys<K: Key>() -> Vec<&'static str> {
    K::ALL.iter().map(|key| key.as_str()).collect()
}

async fn sorted() {
    let case = Box::pin(case()).await;
    let execution = running(&case).await;
    let (log, _records) = crate::access::memory();
    let (base, _server, token, _keys) = operator_api(&case, &log).await;
    for (path, keys) in [
        ("/work_plan_execution", keys::<ExecutionKey>()),
        ("/deployment", keys::<DeploymentKey>()),
        ("/acceptance_rate", keys::<RateKey>()),
        ("/operator_action", keys::<ActionKey>()),
    ] {
        for key in keys {
            for order in Direction::ALL.map(Direction::as_str) {
                let asked = format!("{path}?sort={key}&order={order}");
                let (status, _, text) = read(&case, &base, &asked, &token).await;
                assert_eq!(StatusCode::OK, status, "{asked}: {text}");
            }
        }
        for refused in [
            "sort=subject_id",
            "order=sideways",
            "sort=&order=asc",
            "order=asc&order=desc",
        ] {
            let asked = format!("{path}?{refused}");
            let (status, _, text) = read(&case, &base, &asked, &token).await;
            assert_eq!(StatusCode::BAD_REQUEST, status, "{asked}: {text}");
        }
    }
    let (status, page, text) = read(
        &case,
        &base,
        "/work_plan_execution?sort=status&order=desc&fetch=1",
        &token,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{text}");
    assert_eq!(execution, page["executions"][0]["uid"], "{text}");
    let next = page["continuation"].as_str().unwrap();
    let (status, rest, text) = read(
        &case,
        &base,
        &format!("/work_plan_execution?sort=status&order=desc&fetch=1&continuation={next}"),
        &token,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{text}");
    assert_eq!(
        Some(0),
        rest["executions"].as_array().map(Vec::len),
        "the page after the one execution is empty: {text}"
    );
}

#[tokio::test]
async fn each_operator_route_refuses_an_unknown_or_repeated_query_parameter_by_name() {
    const CASE: &str = "each_operator_route_refuses_an_unknown_or_repeated_query_parameter_by_name";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(unadmitted())).await;
}

async fn unadmitted() {
    let case = Box::pin(case()).await;
    let (log, records) = crate::access::memory();
    let (base, _server, token, _keys) = operator_api(&case, &log).await;
    let execution = "0b5a6f1e-7c2d-4e8a-9f10-3c4d5e6f7a8b";
    let history = format!("/work_plan_execution/{execution}/history");
    let one = format!("/work_plan_execution/{execution}");
    for (path, repeated) in [
        ("/work_plan_execution", Some("fetch")),
        (one.as_str(), None),
        (history.as_str(), Some("offset")),
        ("/deployment", Some("fetch")),
        ("/queue", None),
        ("/acceptance_rate", Some("sort")),
        ("/operator_action", Some("order")),
    ] {
        let unknown = format!("{path}?page_size=2");
        let (status, body, text) = read(&case, &base, &unknown, &token).await;
        assert_eq!(StatusCode::BAD_REQUEST, status, "{unknown}: {text}");
        assert_eq!("P-REQUEST", code(&body), "{unknown}");
        assert!(text.contains("page_size"), "{unknown}: {text}");
        if let Some(name) = repeated {
            let twice = format!("{path}?{name}=1&{name}=1");
            let (status, body, text) = read(&case, &base, &twice, &token).await;
            assert_eq!(StatusCode::BAD_REQUEST, status, "{twice}: {text}");
            assert_eq!("P-REQUEST", code(&body), "{twice}");
            assert!(text.contains(name), "{twice}: {text}");
        }
    }
    assert!(
        records.records().is_empty(),
        "a refused query reads no instance and stores no access record"
    );
}
