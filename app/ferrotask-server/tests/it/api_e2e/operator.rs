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
use ferrotask_operator_api::sort::{ActionKey, DeploymentKey, Direction, ExecutionKey, RateKey};
use ferrotask_server::api::operator;

use crate::openapi::keys;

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
        (Person::new(NURSE, []), Vec::new()),
        EVERY_SCOPE,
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
    case.deployed("1.0.0").await;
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
    attention_listed(&case, &base, &token).await;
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
        "/execution_count",
        "/daily_count",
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
    let counts = answers["/execution_count"].as_object().unwrap();
    assert_eq!(
        std::collections::BTreeSet::from([
            "active",
            "attention",
            "ended",
            "ended_since",
            "measured_at",
            "open_tasks",
            "unclaimed_tasks"
        ]),
        counts.keys().map(String::as_str).collect(),
        "the counts carry no member that names an execution"
    );
    assert!(counts["active"].as_i64().is_some_and(|active| active >= 1));
    assert!(
        counts["open_tasks"]
            .as_i64()
            .is_some_and(|open| open >= counts["unclaimed_tasks"].as_i64().unwrap())
    );
    let daily = &answers["/daily_count"];
    let days = daily["days"].as_array().unwrap();
    assert_eq!(7, days.len(), "seven days without days: {daily}");
    assert!(
        days.iter()
            .filter_map(|day| day["started"].as_i64())
            .sum::<i64>()
            >= 1,
        "the execution the case created counts: {daily}"
    );
    assert!(
        days.windows(2)
            .all(|pair| pair[0]["day"].as_str() < pair[1]["day"].as_str()),
        "the days run oldest first: {daily}"
    );
    days_counted(&case, &base, &token).await;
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
/// Reads `/daily_count` for one and for ninety days, and asserts every
/// other `days` is refused.
async fn days_counted(case: &Case, base: &str, token: &str) {
    for (asked, length) in [("/daily_count?days=1", 1), ("/daily_count?days=90", 90)] {
        let (status, body, text) = read(case, base, asked, token).await;
        assert_eq!(StatusCode::OK, status, "{asked}: {text}");
        assert_eq!(
            Some(length),
            body["days"].as_array().map(Vec::len),
            "{asked}"
        );
    }
    for refused in ["days=0", "days=91", "days=seven", "days=-1", "days="] {
        let asked = format!("/daily_count?{refused}");
        let (status, body, text) = read(case, base, &asked, token).await;
        assert_eq!(StatusCode::BAD_REQUEST, status, "{asked}: {text}");
        assert_eq!("P-REQUEST", code(&body), "{asked}");
    }
}

#[tokio::test]
async fn each_operator_list_sorts_by_each_of_its_keys_and_refuses_any_other() {
    const CASE: &str = "each_operator_list_sorts_by_each_of_its_keys_and_refuses_any_other";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(sorted())).await;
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
    Box::pin(unadmitted()).await;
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
        ("/daily_count", Some("days")),
        ("/commit_point", Some("offset")),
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

#[tokio::test]
async fn an_operator_lists_each_waiting_commit_point_with_its_last_attempt_and_never_a_body() {
    const CASE: &str =
        "an_operator_lists_each_waiting_commit_point_with_its_last_attempt_and_never_a_body";
    if !admitted(CASE) {
        return;
    }
    Box::pin(waiting_points()).await;
}

/// Stores the points of the waiting case, invented for it: one in each
/// state, each holding the case's EHR marker only in its sealed columns.
async fn waiting_points_stored(case: &Case) -> [String; 4] {
    let ids = [
        "0c0a0000-0000-4000-8000-00000000c001",
        "0c0a0000-0000-4000-8000-00000000c002",
        "0c0a0000-0000-4000-8000-00000000c003",
        "0c0a0000-0000-4000-8000-00000000c004",
    ];
    let mut statements = vec![String::from(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256('waiting'::bytea), 'tp', 'org.example::openEHR-PROC-WORK_PLAN.waiting.v1.0.0', '1.0.0', 'waiting'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'));",
    )];
    for (id, state, status, class, request) in [
        (ids[0], "intent", "NULL", "NULL", "NULL"),
        (
            ids[1],
            "commit pending",
            "503",
            "'unavailable'",
            "'req-pending-1'",
        ),
        (ids[2], "held", "401", "'unauthorised'", "'req-held-1'"),
        (ids[3], "discarded", "422", "'invalid'", "'req-discarded-1'"),
    ] {
        let decided = if state == "discarded" {
            "'operator-1', 'synthetic reason', decode(repeat('dd', 32), 'hex')"
        } else {
            "NULL, NULL, NULL"
        };
        statements.push(format!(
            " INSERT INTO subject_key (key_id, ehr_index, wrapped_key, kek_id, lookup_key_id, ehr_id_sealed, \
             ehr_index_algorithm, wrap_algorithm, seal_algorithm) \
             VALUES ('{id}', sha256('{id}'::bytea), '\\x01', 'kek-1', 'lookup-1', decode(repeat('dd', 40), 'hex'), \
             'hmac-sha-256', 'aes-256-kwp', 'aes-256-gcm'); \
             INSERT INTO commit_point (commit_id, decision_uid, act_sealed, artefact_hash, commit_key, template_id, key_id, \
               ehr_id_sealed, composition_sealed, commit_state, attempts, cdr_status, refusal_class, request_id, seal_algorithm, \
               decided_by, decision_reason, decision_entry) \
             VALUES ('{id}', '{id}', decode(repeat('cc', 40), 'hex'), sha256('waiting'::bytea), '{id}::waiting', 'waiting.v1', \
               '{id}', convert_to('{ehr}{ehr}', 'UTF8'), convert_to('{{\"error\":\"{ehr}\"}}', 'UTF8'), '{state}', 5, \
               {status}, {class}, {request}, 'aes-256-gcm', {decided});",
            ehr = case.ehr_id,
        ));
    }
    run_sql(&case.stores.owner, statements.join(" ")).await;
    ids.map(String::from)
}

async fn waiting_points() {
    let case = Box::pin(case()).await;
    let [_intent, pending, held, _discarded] = waiting_points_stored(&case).await;
    let (log, records) = crate::access::memory();
    let (base, _server, token, _keys) = operator_api(&case, &log).await;

    let (status, body, text) = read(&case, &base, "/commit_point", &token).await;
    assert_eq!(StatusCode::OK, status, "{text}");
    let points = body["commit_points"].as_array().unwrap();
    assert_eq!(
        vec![pending.as_str(), held.as_str()],
        points
            .iter()
            .map(|point| point["commit_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        "only commit pending and held wait, commit pending first: {text}"
    );
    assert_eq!("commit_pending", points[0]["state"], "{text}");
    assert_eq!(503, points[0]["cdr_status"], "{text}");
    assert_eq!("unavailable", points[0]["refusal_class"], "{text}");
    assert_eq!("req-pending-1", points[0]["request_id"], "{text}");
    assert_eq!(5, points[0]["attempts"], "{text}");
    assert!(points[0]["next_attempt"].is_string(), "{text}");
    assert_eq!("held", points[1]["state"], "{text}");
    assert_eq!(401, points[1]["cdr_status"], "{text}");
    assert_eq!("unauthorised", points[1]["refusal_class"], "{text}");
    assert_eq!("req-held-1", points[1]["request_id"], "{text}");
    assert_eq!(
        points[1]["commit_id"], points[1]["decision"],
        "the point names the decision it came from: {text}"
    );
    assert!(points[1].get("execution").is_none(), "{text}");
    assert!(points[1].get("next_attempt").is_none(), "{text}");
    for point in points {
        let mut members: Vec<&str> = point
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert!(
            members.iter().all(|member| [
                "artefact",
                "attempts",
                "cdr_status",
                "commit_id",
                "decision",
                "next_attempt",
                "refusal_class",
                "request_id",
                "state",
                "template_id"
            ]
            .contains(member)),
            "a point carries no member beyond the listed ones: {text}"
        );
    }
    for patient in [&case.ehr_id, &case.subject_id, &case.namespace] {
        assert!(
            !text.contains(patient.as_str()),
            "the listing names the patient: {text}"
        );
    }
    assert!(!text.contains("error"), "no error body appears: {text}");

    for (asked, expected) in [
        ("/commit_point?state=held", vec![held.as_str()]),
        ("/commit_point?state=commit_pending", vec![pending.as_str()]),
        (
            "/commit_point?state=held&state=commit_pending",
            vec![pending.as_str(), held.as_str()],
        ),
        ("/commit_point?offset=1&fetch=1", vec![held.as_str()]),
    ] {
        let (status, body, text) = read(&case, &base, asked, &token).await;
        assert_eq!(StatusCode::OK, status, "{asked}: {text}");
        assert_eq!(
            expected,
            body["commit_points"]
                .as_array()
                .unwrap()
                .iter()
                .map(|point| point["commit_id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            "{asked}"
        );
    }
    for refused in [
        "/commit_point?state=intent",
        "/commit_point?state=discarded",
    ] {
        let (status, body, text) = read(&case, &base, refused, &token).await;
        assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}: {text}");
        assert_eq!("P-REQUEST", code(&body), "{refused}");
    }
    assert!(
        records.records().is_empty(),
        "the listing shows no instance and stores no access record"
    );
}

/// Lists the executions that need attention as `operator_api`'s operator
/// with `token`, and asserts each names the summary members, what it needs
/// attention for, and no patient; `attention=false` is refused.
async fn attention_listed(case: &Case, base: &str, token: &str) {
    let (status, attention, text) =
        read(case, base, "/work_plan_execution?attention=true", token).await;
    assert_eq!(StatusCode::OK, status, "{text}");
    for patient in [&case.ehr_id, &case.subject_id, &case.namespace] {
        assert!(
            !text.contains(patient.as_str()),
            "the attention list names the patient: {text}"
        );
    }
    for entry in attention["executions"].as_array().unwrap() {
        let condition = entry["attention"]["condition"].as_str().unwrap_or_default();
        assert!(
            ferrotask_operator_api::execution::AttentionCondition::ALL
                .iter()
                .any(|known| known.as_str() == condition),
            "an execution listed for attention says what for: {entry}"
        );
        assert_eq!(
            std::collections::BTreeSet::from([
                "attention",
                "created_time",
                "definition",
                "status",
                "uid"
            ]),
            entry
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect(),
            "{entry}"
        );
    }
    let (status, _, text) = read(case, base, "/work_plan_execution?attention=false", token).await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{text}");
}

#[tokio::test]
async fn a_retry_now_makes_only_a_commit_pending_point_due() {
    const CASE: &str = "a_retry_now_makes_only_a_commit_pending_point_due";
    if !admitted(CASE) {
        return;
    }
    Box::pin(retried()).await;
}

/// The status and body of a retry of `id` on the case's REST API.
async fn retry(case: &Case, id: &str) -> (StatusCode, Value) {
    let response = case
        .client
        .post(case.url(&format!("/pending_commit/{id}/retry")))
        .send()
        .await
        .unwrap();
    answer(response).await
}

async fn retried() {
    let case = Box::pin(case()).await;
    let [intent, pending, held, discarded] = waiting_points_stored(&case).await;
    run_sql(
        &case.stores.owner,
        format!(
            "UPDATE commit_point SET next_attempt_at = clock_timestamp() + interval '1 day' \
             WHERE commit_id = '{pending}';"
        ),
    )
    .await;
    let (status, body) = retry(&case, &pending).await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{body}");
    let (log, _records) = crate::access::memory();
    let (base, _server, token, _keys) = operator_api(&case, &log).await;
    let (_, listed, text) = read(&case, &base, "/commit_point?state=commit_pending", &token).await;
    let point = &listed["commit_points"][0];
    assert_eq!(pending.as_str(), point["commit_id"], "{text}");
    assert_eq!(
        "commit_pending", point["state"],
        "the retry keeps its state: {text}"
    );
    let next: jiff::Timestamp = point["next_attempt"].as_str().unwrap().parse().unwrap();
    assert!(
        next < jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1),
        "the point is due now, not tomorrow: {text}"
    );
    for refused in [intent.as_str(), held.as_str(), discarded.as_str()] {
        let (status, body) = retry(&case, refused).await;
        assert_eq!(StatusCode::CONFLICT, status, "{refused}: {body}");
        assert_eq!("P-STATE", code(&body), "{refused}");
    }
    let (status, body) = retry(&case, "0c0a0000-0000-4000-8000-00000000c0ff").await;
    assert_eq!(StatusCode::NOT_FOUND, status, "{body}");
    assert_eq!("P-NOT-FOUND", code(&body));
    let (status, body) = retry(&case, "not-a-uuid").await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{body}");
    assert_eq!("P-REQUEST", code(&body));
    let journalled: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT frame #>> '{entry,commit_id}', frame #>> '{entry,retried_by}', \
         frame -> 'made_at' IS NOT NULL \
         FROM (SELECT convert_from(entry, 'UTF8')::jsonb AS frame FROM journal_outbox) e \
         WHERE frame #>> '{entry,type}' = 'commit_point_retry'",
    )
    .fetch_all(case.stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![(pending, NURSE.to_owned(), true)],
        journalled,
        "one entry for the retry made, none for a refused one"
    );
}
