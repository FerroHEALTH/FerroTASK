// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The patient compartment over the one address of each record: a token
//! granted only through `patient/` scopes reads its launch EHR's records
//! and never another patient's, by address, by list or on the worklist,
//! where `count=true` counts only what the token sees (PROC 2.0.0 draft,
//! "REST binding (ITS)", Authorisation and rule R14). The case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "the binding's bodies are JSON")]

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api_e2e::{
    Case, PATIENT, answer, approve, case, definition_id, deploy, item, work_plan,
};
use crate::settings_e2e::{admitted, deviates_on_ehrbase};
use ferrotask_server::api::BASE;
use ferrotask_server::api::worklist::TOTAL;

#[tokio::test]
async fn a_patient_token_reads_its_own_records_and_never_another_patients() {
    const CASE: &str = "a_patient_token_reads_its_own_records_and_never_another_patients";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's stored query name carries the version (#655).
    deviates_on_ehrbase(&[655], CASE, Box::pin(compartment())).await;
}

async fn compartment() {
    let case = Box::pin(case()).await;
    let (status, loaded) = case
        .post("/definition/proc", &work_plan("1.0.0", "Compartment note"))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    let (status, deployed) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (task, _) = item(&case, &execution, "record").await;

    let as_patient = |ehr: &str, path: &str| {
        case.client
            .get(format!("{}{BASE}{path}", case.base))
            .header(PATIENT, ehr)
            .send()
    };
    let own = case.ehr_id.as_str();
    let other = uuid::Uuid::new_v4().to_string();
    let records = [
        format!("/work_plan_execution/{execution}"),
        format!("/work_plan_execution/{execution}/history"),
        format!("/task_execution/{task}"),
    ];
    for path in &records {
        let (status, read) = answer(as_patient(own, path).await.unwrap()).await;
        assert_eq!(StatusCode::OK, status, "the patient's own {path}: {read}");
        let (status, refused) = answer(as_patient(&other, path).await.unwrap()).await;
        assert_eq!(
            StatusCode::NOT_FOUND,
            status,
            "another patient's {path}: {refused}"
        );
    }
    let listed = |ehr: &str| {
        let ehr = ehr.to_owned();
        let path = format!("/work_plan_execution?ehr_id={own}");
        async move {
            let (status, body) = answer(as_patient(&ehr, &path).await.unwrap()).await;
            assert_eq!(StatusCode::OK, status, "{body}");
            uids(&body)
        }
    };
    assert_eq!(vec![execution.clone()], listed(own).await);
    assert!(
        listed(&other).await.is_empty(),
        "a patient lists no record of another patient"
    );

    worklist_holds_to_the_compartment(&case, &task, own, &other).await;
}

/// Claims `task` for the case's caller and checks its worklist: the owner
/// and a token of its own EHR see and count the task, a token of the EHR
/// `other` neither, and a call without `count=true` carries no total.
async fn worklist_holds_to_the_compartment(case: &Case, task: &str, own: &str, other: &str) {
    let path = format!("/task_execution/{task}");
    let tag = case.tag(&path).await;
    let claim = format!("{path}/allocation");
    let (status, _, claimed) = case
        .act(
            None,
            (Method::POST, &claim),
            (Some(&tag), None),
            Some(&json!({"kind": "claimed"})),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{claimed}");
    let worklist = |ehr: Option<String>| {
        let mut request = case
            .client
            .get(format!("{}{BASE}/worklist?count=true", case.base));
        if let Some(ehr) = ehr {
            request = request.header(PATIENT, ehr);
        }
        async move {
            let response = request.send().await.unwrap();
            let total = response.headers()[TOTAL].to_str().unwrap().to_owned();
            let (status, body) = answer(response).await;
            assert_eq!(StatusCode::OK, status, "{body}");
            // NOTE: PROC 2.0.0 draft, WORKLIST_RESULT class: `entries` is 0..1, so a page with no entry leaves it out.
            let tasks: Vec<String> = body["entries"]
                .as_array()
                .map(|entries| {
                    entries
                        .iter()
                        .map(|entry| {
                            entry["task_execution"]["value"]
                                .as_str()
                                .unwrap()
                                .to_owned()
                        })
                        .collect()
                })
                .unwrap_or_default();
            (total, tasks)
        }
    };
    let own_task = ("1".to_owned(), vec![task.to_owned()]);
    assert_eq!(own_task, worklist(None).await, "the owner's worklist");
    assert_eq!(
        own_task,
        worklist(Some(own.to_owned())).await,
        "a patient token's worklist holds its own EHR's task"
    );
    assert_eq!(
        ("0".to_owned(), Vec::<String>::new()),
        worklist(Some(other.to_owned())).await,
        "another patient's token neither sees nor counts the task"
    );
    let uncounted = case
        .client
        .get(format!("{}{BASE}/worklist", case.base))
        .send()
        .await
        .unwrap();
    assert!(
        !uncounted.headers().contains_key(TOTAL),
        "a worklist is counted only when asked"
    );
}

/// The uids of a list of records.
fn uids(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|record| record["uid"]["value"].as_str().unwrap().to_owned())
        .collect()
}
