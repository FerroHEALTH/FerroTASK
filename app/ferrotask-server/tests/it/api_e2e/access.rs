// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a caller who reads no EHR of an execution sees, and a decision
//! explained to a caller who reads its EHR.

use super::*;

use ferrotask_server::api::BASE;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_testkit::seed::note;
use reqwest::StatusCode;
use serde_json::json;

#[tokio::test]
async fn a_caller_who_reads_no_ehr_of_an_execution_sees_none_of_it() {
    const CASE: &str = "a_caller_who_reads_no_ehr_of_an_execution_sees_none_of_it";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(unread())).await;
}

async fn unread() {
    let case = Box::pin(case()).await;
    let plan = work_plan("1.0.0", "API note");
    let (_, loaded) = case.post("/definition", &plan).await;
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    case.deployed("1.0.0").await;
    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    for path in [
        format!("/work_plan_execution/{execution}"),
        format!("/work_plan_execution/{execution}/history"),
    ] {
        let response = case
            .client
            .get(format!("{}{BASE}{path}", case.outsider))
            .send()
            .await
            .unwrap();
        let (status, refused) = answer(response).await;
        assert_eq!(StatusCode::NOT_FOUND, status, "{path}: {refused}");
        assert_eq!("P-NOT-FOUND", code(&refused), "{path}");
    }
}

// NOTE: PROC 2.0.0 draft, REST binding, UPDATE_TASK_TRANSITION: a `finish` that names an entry of an incomplete composition version is refused.
#[tokio::test]
async fn a_finish_with_an_entry_of_a_draft_is_refused_and_leaves_the_task_underway() {
    const CASE: &str = "a_finish_with_an_entry_of_a_draft_is_refused_and_leaves_the_task_underway";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(unfinished_entry())).await;
}

async fn unfinished_entry() {
    let case = Box::pin(case()).await;
    let (_, loaded) = case
        .post("/definition", &work_plan("1.0.0", "API note"))
        .await;
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    case.deployed("1.0.0").await;
    let (_, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, _) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status);
    let (record, _) = item(&case, &execution, "record").await;
    let task = format!("/task_execution/{record}");
    let transition = format!("{task}/transition");
    let post = async |body: Value| {
        let tag = case.tag(&task).await;
        call(
            &case,
            &case.base,
            reqwest::Method::POST,
            &transition,
            Some(&tag),
            Some(&body),
        )
        .await
    };
    let (status, started, _) = post(json!({"transition": "commence"})).await;
    assert_eq!(StatusCode::CREATED, status, "{started}");

    let seeder = Seeder::new(case.cdr.base_url()).unwrap();
    let ehr = ferrotask_engine::cdr::EhrId::new(&case.ehr_id);
    let draft = seeder.draft(&ehr, None, &note(0)).await.unwrap();
    let finished = seeder.commit(&ehr, &note(1)).await.unwrap();
    let finish = |version: &str| {
        json!({"transition": "finish", "entries": [{
            "_type": "LOCATABLE_REF", "namespace": "local", "type": "COMPOSITION",
            "id": {"_type": "OBJECT_VERSION_ID", "value": version}
        }]})
    };
    let (status, refused, _) = post(finish(draft.as_str())).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("P-COMMIT", code(&refused), "{refused}");
    assert_eq!("underway", item(&case, &execution, "record").await.1);

    let (status, done, _) = post(finish(finished.as_str())).await;
    assert_eq!(StatusCode::CREATED, status, "{done}");
    assert_eq!("completed", item(&case, &execution, "record").await.1);
}

/// A decision record of the case's EHR whose every value is a marker an
/// explanation never answers.
fn decision(
    uid: uuid::Uuid,
    ehr: &str,
) -> openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult {
    serde_json::from_value(json!({
        "_type": "EVALUATION_RESULT",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid.to_string()},
        "module": {"_type": "MODULE_ID", "value": "org.example::sepsis_screen.v1.2.0"},
        "module_digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "aa"},
        "requested_by": NURSE,
        "clinical_use": true,
        "subject": {"_type": "HIER_OBJECT_ID", "value": ehr},
        "instant": {"_type": "Iso8601_date_time", "value": "2026-12-12T09:00:00Z"},
        "time_zone": "Europe/Amsterdam",
        "tzdb_version": "2026a",
        "engine": "ferrotask",
        "status": "completed",
        "parameters": [{"_type": "NAMED_VALUE", "name": "threshold", "value": "VALUE-PARAMETER"}],
        "inputs": [{
            "_type": "INPUT_RECORD",
            "requirement": "lactate",
            "version_uid": {"_type": "OBJECT_VERSION_ID", "value": format!("{ehr}::ferroehr::1")},
            "entry_position": 1,
            "anchor_time": "VALUE-ANCHOR",
            "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "bb"}
        }],
        "outputs": [{"_type": "OUTPUT_VALUE", "name": "score", "state": "present", "value": "VALUE-OUTPUT"}]
    }))
    .unwrap()
}

#[tokio::test]
async fn a_decision_is_explained_by_reference_to_a_caller_who_reads_its_ehr() {
    const CASE: &str = "a_decision_is_explained_by_reference_to_a_caller_who_reads_its_ehr";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(explained())).await;
}

async fn explained() {
    use ferrotask_cds::service::Results as _;
    use ferrotask_server::evaluation::StoreResults;
    let case = Box::pin(case()).await;
    let uid = uuid::Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_0081);
    StoreResults::new(
        case.stores.application.pool().clone(),
        LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap(),
        Kek::new("kek-a", &[0x4b; 32]).unwrap(),
    )
    .put(&decision(uid, &case.ehr_id), "default")
    .await
    .unwrap();

    let (status, explanation) = case
        .get(&format!("/evaluation/{uid}?view=explanation"))
        .await;
    assert_eq!(StatusCode::OK, status, "{explanation}");
    let text = explanation.to_string();
    assert!(!text.contains("VALUE-"), "no value is answered: {text}");
    assert!(explanation["parameters"].is_null(), "{explanation}");
    assert_eq!(
        format!("{}::ferroehr::1", case.ehr_id),
        explanation["inputs"][0]["version_uid"]["value"]
    );
    assert_eq!("present", explanation["outputs"][0]["state"]);

    let (status, record) = case.get(&format!("/decision_record/{uid}")).await;
    assert_eq!(StatusCode::OK, status, "{record}");
    assert_eq!("DECISION_RECORD", record["_type"], "{record}");
    assert_eq!(uid.to_string(), record["result"]["value"], "{record}");
    assert_eq!(case.ehr_id, record["subject"]["value"], "{record}");
    assert_eq!(
        "org.example::sepsis_screen.v1.2.0", record["module"]["value"],
        "{record}"
    );
    assert!(
        !record.to_string().contains("VALUE-"),
        "the record repeats nothing of the result: {record}"
    );

    for (read, path, refusal) in [
        ("record", format!("/decision_record/{uid}"), "B-NOT-FOUND"),
        (
            "explanation",
            format!("/evaluation/{uid}?view=explanation"),
            "R-RESULT-UNKNOWN",
        ),
    ] {
        let response = case
            .client
            .get(format!("{}{BASE}{path}", case.outsider))
            .send()
            .await
            .unwrap();
        let (status, refused) = answer(response).await;
        assert_eq!(StatusCode::NOT_FOUND, status, "{read}: {refused}");
        assert_eq!(refusal, code(&refused), "{read}");
    }
    let (status, _) = case
        .get(&format!(
            "/decision_record/{}",
            uuid::Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_0082)
        ))
        .await;
    assert_eq!(StatusCode::NOT_FOUND, status);
}
