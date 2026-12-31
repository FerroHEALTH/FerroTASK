// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation, unattended act, contest and user mapping routes of the
//! CDS binding against the reference CDR (CDS 3.0.0 draft master14, rules
//! C2 to C4 and "Resources"; `docs/architecture.md` sections 10.2, 11.1 and
//! 11.3). Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "the binding's bodies are JSON")]

use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_server::settings::rights::Person;
use ferrotask_store::decision;
use std::sync::Arc;

use ferrotask_server::api::Operations;
use ferrotask_server::audit::AccessLog;
use ferrotask_server::commit::HeldPoints;
use ferrotask_server::declaration::CdrDeclaration;
use ferrotask_server::halt::HaltService;
use ferrotask_server::journal::Lane;
use ferrotask_server::scheduler::Service;
use ferrotask_server::settings::service::SettingsService;
use ferrotask_store::seal::Kek;
use ferrotask_testkit::seed::TEMPLATE_ID;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_e2e::{Case, case, code, send, serve_as};
use crate::hooks_e2e::{Bed, deployment};
use crate::hooks_module::signed;
use crate::hooks_module::uploaded;
use crate::reference_cdr_e2e::adapter;
use crate::settings_e2e::{Stores, admitted, deviates_on_ehrbase};
use ferrotask_server::api::BASE;
use ferrotask_testkit::module::MODULE_ID;

/// The services of the settings, halt, held commit, contest and user
/// mapping routes over `stores`, journalling through `lane`, each step
/// audited in `log`.
pub(crate) fn operations(
    stores: &Stores,
    lane: &Arc<Lane>,
    (service, kek): (&Service, &Arc<Kek>),
    log: &AccessLog,
) -> Operations {
    let lane = Arc::clone(lane);
    let kek = Arc::clone(kek);
    Operations {
        settings: SettingsService::new(
            stores.application.clone(),
            Arc::clone(&lane),
            "ferrotask-admin",
            CdrDeclaration::default(),
            log.clone(),
        ),
        halts: HaltService::new(
            stores.application.clone(),
            (Arc::clone(&lane), crate::settings_e2e::certificates()),
            log.clone(),
        ),
        held: HeldPoints::new(
            stores.application.clone(),
            Arc::clone(&lane),
            service.cdr().clone(),
            Arc::clone(&kek),
        ),
        contests: ferrotask_server::contest::Contests::new(
            stores.application.clone(),
            Arc::clone(&kek),
            Arc::clone(&lane),
            log.clone(),
        ),
        mappings: ferrotask_server::user_mapping::UserMappings::new(
            stores.application.clone(),
            Arc::clone(&lane),
            None,
        ),
        viewing: ferrotask_server::api::operator::Viewing {
            log: log.clone(),
            origin: Some(String::from("https://ferrotask.example")),
        },
    }
}

/// The note template as the case's CDR serves it.
pub(crate) async fn served(case: &Case) -> Vec<u8> {
    match adapter(&case.cdr)
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
    {
        Ok(Template::Adl14(xml)) => xml.into_bytes(),
        _ => ferrotask_testkit::seed::TEMPLATE.as_bytes().to_vec(),
    }
}

/// Deploys the end-to-end note module on the case's CDR and serves the
/// binding, trusting its signer, for a privacy officer and for a reviewer.
async fn deployed(case: &Case) -> (String, String) {
    let port = adapter(&case.cdr);
    let served = served(case).await;
    let module = signed(&served, |_| {});
    uploaded(
        &case.stores,
        (&module.text, MODULE_ID),
        &module.keyring,
        &served,
    )
    .await;
    let deployment = deployment(
        MODULE_ID,
        &json!({"triggers": [
            {"_type": "TRIGGER_BINDING", "kind": "record_opened"},
            {"_type": "TRIGGER_BINDING", "kind": "composition_edit", "template_ids": [TEMPLATE_ID]}
        ]}),
    );
    Bed::deploy(&case.stores, &port, &deployment, &module).await;
    let mut bases = Vec::new();
    for person in [
        Person::new("privacy-1", [Role::PrivacyOfficer]),
        Person::new("reviewer-1", [Role::Reviewer]),
    ] {
        let (base, _server) = serve_as(
            &case.stores,
            case.service.clone(),
            (adapter(&case.cdr), module.keyring.clone()),
            &case.log,
            person,
            Vec::new(),
        )
        .await;
        bases.push(base);
    }
    let reviewer = bases.pop().unwrap();
    (bases.pop().unwrap(), reviewer)
}

/// An `EVALUATION_REQUEST` of `module` for `ehr`.
pub(crate) fn request(module: &str, ehr: &str) -> Value {
    json!({
        "_type": "EVALUATION_REQUEST",
        "module": {"_type": "MODULE_ID", "value": module},
        "subject": {"_type": "HIER_OBJECT_ID", "value": ehr},
        "instant": {"_type": "Iso8601_date_time", "value": "2026-12-11T10:00:00+01:00"},
        "time_zone": "Europe/Amsterdam",
        "clinical_use": true,
        "requested_by": "privacy-1",
        "requested_time": {"_type": "Iso8601_date_time", "value": "2026-12-11T10:00:00+01:00"},
        "record": true
    })
}

/// Whether a request that does not set `record`, for a result that emits
/// nothing, is answered `200` with the result and nothing kept (CDS 3.0.0
/// draft master10, "Kept results and decision records"; master14, C3).
async fn answers_an_unkept_result(case: &Case, officer: &str, ehr: &str) {
    let mut asked = request(MODULE_ID, ehr);
    asked.as_object_mut().unwrap().remove("record");
    let response = case
        .client
        .post(format!("{officer}{BASE}/evaluation"))
        .json(&asked)
        .send()
        .await
        .unwrap();
    assert!(response.headers().get("location").is_none());
    let (status, result) = crate::api_e2e::answer(response).await;
    assert_eq!(StatusCode::OK, status, "{result}");
    assert!(
        result["cards"].is_null(),
        "the result emits no card: {result}"
    );
    let uid = result["uid"]["value"].as_str().unwrap();
    let (status, _, refused) = send(
        case,
        officer,
        (Method::GET, &format!("/evaluation/{uid}")),
        (None, None),
        None,
    )
    .await;
    assert_eq!(StatusCode::NOT_FOUND, status, "not kept: {refused}");
    assert_eq!("R-RESULT-UNKNOWN", code(&refused), "{refused}");
}

#[tokio::test]
async fn a_deployed_module_is_evaluated_and_its_act_contested_on_the_binding() {
    const CASE: &str = "a_deployed_module_is_evaluated_and_its_act_contested_on_the_binding";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, Box::pin(evaluated())).await;
}

async fn evaluated() {
    let case = Box::pin(case()).await;
    let (officer, reviewer) = Box::pin(deployed(&case)).await;
    let none = (None, None);
    let ehr = case.ehr_id.clone();
    let path = "/evaluation".to_owned();
    let (status, _, refused) = send(
        &case,
        &officer,
        (Method::POST, &path),
        none,
        Some(&request("org.example::unknown.v1.0.0", &ehr)),
    )
    .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("R-MODULE", code(&refused));
    let (status, _, refused) = send(
        &case,
        &officer,
        (Method::POST, &path),
        none,
        Some(&request(MODULE_ID, &Uuid::now_v7().to_string())),
    )
    .await;
    assert_eq!(
        StatusCode::NOT_FOUND,
        status,
        "an EHR the caller does not read: {refused}"
    );
    assert_eq!("B-NOT-FOUND", code(&refused));
    answers_an_unkept_result(&case, &officer, &ehr).await;
    let (status, _, result) = send(
        &case,
        &officer,
        (Method::POST, &path),
        none,
        Some(&request(MODULE_ID, &ehr)),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{result}");
    let uid = result["uid"]["value"].as_str().unwrap().to_owned();
    let (status, _, read) = send(
        &case,
        &officer,
        (Method::GET, &format!("{path}/{uid}")),
        none,
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!(uid, read["uid"]["value"]);
    let (status, _, unknown) = send(
        &case,
        &officer,
        (Method::GET, &format!("{path}/{}", Uuid::now_v7())),
        none,
        None,
    )
    .await;
    assert_eq!(StatusCode::NOT_FOUND, status);
    assert_eq!("R-RESULT-UNKNOWN", code(&unknown));
    let (status, _, readouts) = send(
        &case,
        &officer,
        (
            Method::GET,
            &format!(
                "/definition/{MODULE_ID}?view=data_requirement&instant=2026-12-11T09:00:00Z&time_zone=Europe%2FAmsterdam"
            ),
        ),
        none,
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{readouts}");
    assert_eq!("notes", readouts[0]["requirement"], "{readouts}");
    triggered(&case, &officer).await;
    contested(&case, (&officer, &reviewer), &uid).await;
}

/// A trigger, the discovery and a card's feedback through the decision
/// service (CDS 3.0.0 draft master14, rules C5 to C7).
/// Whether the decision record of the result `uid` holds the one feedback
/// given on its card (master14, rule C7).
async fn holds_the_feedback(case: &Case, officer: &str, uid: &str) {
    let (status, _, record) = send(
        case,
        officer,
        (Method::GET, &format!("/decision_record/{uid}")),
        (None, None),
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{record}");
    assert_eq!(uid, record["result"]["value"], "{record}");
    assert_eq!(
        ferrotask_testkit::module::CARD,
        record["feedback"][0]["card"],
        "the feedback joins the result's decision record: {record}"
    );
    assert_eq!(1, record["feedback"].as_array().unwrap().len(), "{record}");
}

/// Whether `GET /deployment` lists the deployed module with its two
/// triggers.
async fn lists_the_service(case: &Case, officer: &str) {
    let (status, _, listed) = send(
        case,
        officer,
        (Method::GET, "/deployment"),
        (None, None),
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{listed}");
    assert_eq!(MODULE_ID, listed[0]["module"]["value"], "{listed}");
    assert_eq!("Notes", listed[0]["title"], "{listed}");
    assert_eq!(
        2,
        listed[0]["triggers"].as_array().unwrap().len(),
        "{listed}"
    );
}

async fn triggered(case: &Case, officer: &str) {
    let none = (None, None);
    let ehr = &case.ehr_id;
    lists_the_service(case, officer).await;
    let draft: Value = serde_json::from_str(&ferrotask_testkit::seed::note(0)).unwrap();
    let triggered = |context: Value| {
        json!({
            "_type": "EVALUATION_REQUEST",
            "subject": {"_type": "HIER_OBJECT_ID", "value": ehr.as_str()},
            "instant": {"_type": "Iso8601_date_time", "value": "2026-12-11T10:00:00+01:00"},
            "time_zone": "Europe/Amsterdam",
            "clinical_use": true,
            "requested_by": "officer",
            "requested_time": {"_type": "Iso8601_date_time", "value": "2026-12-11T10:00:00+01:00"},
            "context": context
        })
    };
    let edit = triggered(json!({
        "_type": "EVALUATION_CONTEXT",
        "trigger": "composition_edit",
        "template_id": TEMPLATE_ID,
        "draft_compositions": [draft]
    }));
    let trigger = |body: &Value| {
        let request = case
            .client
            .post(format!("{officer}{BASE}/evaluation"))
            .json(body);
        async move { crate::api_e2e::answer(request.send().await.unwrap()).await }
    };
    let (status, answered) = trigger(&edit).await;
    assert_eq!(StatusCode::OK, status, "{answered}");
    let result = &answered[0]["result"];
    assert_eq!(1, result["inputs"][0]["draft_index"], "{answered}");
    assert_eq!(
        "composition_edit", result["context"]["trigger"],
        "{answered}"
    );
    assert!(
        result["context"]["draft_compositions"].is_null(),
        "{answered}"
    );
    let uid = result["uid"]["value"].as_str().unwrap();
    let feedback = format!("/decision_record/{uid}/feedback");
    let item = |card: &str| {
        json!({
            "_type": "CARD_FEEDBACK",
            "card": card,
            "outcome": "accepted",
            "accepted_suggestions": [ferrotask_testkit::module::SUGGESTION],
            "outcome_time": {"_type": "Iso8601_date_time", "value": "2026-12-11T10:01:00+01:00"}
        })
    };
    let (status, _, refused) = send(
        case,
        officer,
        (Method::POST, &feedback),
        none,
        Some(&item("no_card")),
    )
    .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("B-CARD", code(&refused));
    let (status, _, recorded) = send(
        case,
        officer,
        (Method::POST, &feedback),
        none,
        Some(&item(ferrotask_testkit::module::CARD)),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{recorded}");
    holds_the_feedback(case, officer, uid).await;
    let opened = triggered(json!({"_type": "EVALUATION_CONTEXT", "trigger": "record_opened"}));
    let (status, answered) = trigger(&opened).await;
    assert_eq!(StatusCode::OK, status, "{answered}");
    assert_eq!(1, answered.as_array().unwrap().len(), "{answered}");
    assert!(answered[0]["result"].is_object(), "{answered}");
    let lacking = triggered(json!({"_type": "EVALUATION_CONTEXT", "trigger": "composition_edit"}));
    let (status, refused) = trigger(&lacking).await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "Inv_trigger_data: {refused}"
    );
}

/// Appends a committed act to the result `uid`, then reads it and contests
/// it through the binding.
async fn contested(case: &Case, (officer, reviewer): (&str, &str), uid: &str) {
    let act_uid = Uuid::now_v7().to_string();
    let act = json!({
        "_type": "UNATTENDED_ACT_RECORD",
        "uid": {"_type": "HIER_OBJECT_ID", "value": act_uid},
        "subject": {"_type": "HIER_OBJECT_ID", "value": case.ehr_id},
        "result": {"_type": "HIER_OBJECT_ID", "value": uid},
        "output": "note_count",
        "authorisation": "ferrotask.eu::automation_grant.1",
        "authorised_by": "clinician-b",
        "module_digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "00"},
        "value": 2,
        "committed_version": {"_type": "OBJECT_VERSION_ID", "value": "8849182c-82ad-4088-a07f-48ead4180515::ehr.example::1"},
        "time": {"_type": "Iso8601_date_time", "value": "2026-12-11T10:00:00Z"},
        "actor": "ferrotask-service"
    });
    let mut tx = case.stores.application.pool().begin().await.unwrap();
    decision::append_act(
        &mut tx,
        (
            Uuid::parse_str(uid).unwrap(),
            Uuid::parse_str(&act_uid).unwrap(),
        ),
        act.to_string().as_bytes(),
        &Kek::new("kek-a", &[0x4b; 32]).unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let none = (None, None);
    let ehr = &case.ehr_id;
    let (status, _, acts) = send(
        case,
        officer,
        (Method::GET, &format!("/unattended_act?ehr_id={ehr}")),
        none,
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{acts}");
    assert_eq!(act_uid, acts[0]["uid"]["value"], "{acts}");
    let at = format!("/unattended_act/{act_uid}");
    let (status, _, one) = send(case, officer, (Method::GET, &at), none, None).await;
    assert_eq!(StatusCode::OK, status, "{one}");
    assert_eq!("note_count", one["output"], "{one}");
    let point_of_view =
        json!({"_type": "CONTEST", "point_of_view": "The score misreads my record."});
    let (status, tag, contest) = send(
        case,
        officer,
        (Method::POST, &format!("{at}/contest")),
        none,
        Some(&point_of_view),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{contest}");
    let cid = contest["uid"]["value"].as_str().unwrap().to_owned();
    let (status, _, again) = send(
        case,
        officer,
        (Method::POST, &format!("{at}/contest")),
        none,
        Some(&point_of_view),
    )
    .await;
    assert_eq!(StatusCode::CONFLICT, status, "contested once: {again}");
    assert_eq!("B-STATE", code(&again), "{again}");
    let review = format!("{at}/contest/{cid}/review");
    let outcome = json!({
        "_type": "CONTEST_REVIEW",
        "outcome": {"_type": "DV_CODED_TEXT", "value": "upheld",
            "defining_code": {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": "upheld"}},
        "comment": "The note count was read before the latest note."
    });
    let (status, _, missing) = send(
        case,
        reviewer,
        (Method::POST, &review),
        none,
        Some(&outcome),
    )
    .await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{missing}");
    for (expected, refusal) in [(StatusCode::CREATED, ""), (StatusCode::CONFLICT, "B-STATE")] {
        let (status, _, answer) = send(
            case,
            reviewer,
            (Method::POST, &review),
            (tag.as_deref(), None),
            Some(&outcome),
        )
        .await;
        assert_eq!(expected, status, "reviewed once: {answer}");
        assert_eq!(refusal, code(&answer), "{answer}");
    }
}

#[tokio::test]
async fn a_user_mapping_is_proposed_and_approved_as_a_change_request() {
    const CASE: &str = "a_user_mapping_is_proposed_and_approved_as_a_change_request";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let (admin, second) = (case.admin.clone(), case.second.clone());
    let none = (None, None);
    let proposal = json!({"group": "user_mapping", "value": {"client_iss": "https://epd.example", "user_id": "Practitioner/9", "cdr_subject": "cdr-clinician-9"}});
    let (status, tag, proposed) = send(
        &case,
        &admin,
        (Method::POST, "/change_request"),
        none,
        Some(&proposal),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{proposed}");
    let uid = proposed["uid"].as_str().unwrap().to_owned();
    let (status, _, open) = send(&case, &admin, (Method::GET, "/change_request"), none, None).await;
    assert_eq!(StatusCode::OK, status, "{open}");
    assert!(
        open.as_array()
            .unwrap()
            .iter()
            .any(|row| row["uid"] == uid.as_str() && row["kind"] == "user_mapping"),
        "{open}"
    );
    let decision = format!("/change_request/{uid}/decision");
    let approve = json!({"state": "approved"});
    let (status, _, own) = send(
        &case,
        &admin,
        (Method::POST, &decision),
        (tag.as_deref(), None),
        Some(&approve),
    )
    .await;
    assert_eq!(StatusCode::FORBIDDEN, status, "never the proposer: {own}");
    let (status, _, refused) = send(
        &case,
        &second,
        (Method::POST, &decision),
        (tag.as_deref(), None),
        Some(&json!({"state": "refused"})),
    )
    .await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    let (status, _, approved) = send(
        &case,
        &second,
        (Method::POST, &decision),
        (tag.as_deref(), None),
        Some(&approve),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{approved}");
    assert_eq!("approved", approved["state"]);
    let (status, _, mappings) = send(
        &case,
        &second,
        (Method::GET, "/setting/user_mapping"),
        none,
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{mappings}");
    assert!(
        mappings
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["uid"] == uid.as_str() && row["state"] == "approved"),
        "{mappings}"
    );
}

// NOTE: FerroHEALTH governance profile, DEPLOYMENT: a decision module is deployed and redeployed through the route, and its decision records are kept under the data category of the version in force (docs/architecture.md section 8.1).
#[tokio::test]
async fn a_module_is_deployed_and_redeployed_with_its_data_category() {
    const CASE: &str = "a_module_is_deployed_and_redeployed_with_its_data_category";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, Box::pin(redeployed())).await;
}

/// The version of the deployment `read` and its data category's code.
fn versioned(read: &Value) -> (i64, &str) {
    (
        read["version"].as_i64().unwrap(),
        read["deployment"]["data_category"]["code_string"]
            .as_str()
            .unwrap(),
    )
}

async fn redeployed() {
    let case = Box::pin(case()).await;
    let served = served(&case).await;
    let module = signed(&served, |_| {});
    uploaded(
        &case.stores,
        (&module.text, MODULE_ID),
        &module.keyring,
        &served,
    )
    .await;
    let (officer, _server) = serve_as(
        &case.stores,
        case.service.clone(),
        (adapter(&case.cdr), module.keyring.clone()),
        &case.log,
        Person::new("privacy-1", [Role::PrivacyOfficer]),
        Vec::new(),
    )
    .await;
    let body = |category: &str| {
        json!({
            "_type": "DEPLOYMENT",
            "definition": MODULE_ID,
            "data_category": {"terminology_id": "local", "code_string": category},
            "triggers": [{"_type": "TRIGGER_BINDING", "kind": "record_opened"}]
        })
    };
    let none = (None, None);
    let (status, tag, first) = send(
        &case,
        &officer,
        (Method::POST, "/deployment"),
        none,
        Some(&body("notes")),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{first}");
    assert_eq!((1, "notes"), versioned(&first), "{first}");
    let path = format!("/deployment/{}", first["uid"].as_str().unwrap());
    let (status, _, refused) = send(
        &case,
        &officer,
        (Method::PUT, &path),
        none,
        Some(&body("cardiology")),
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "a redeploy names its version: {refused}"
    );
    let (status, _, second) = send(
        &case,
        &officer,
        (Method::PUT, &path),
        (tag.as_deref(), None),
        Some(&body("cardiology")),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{second}");
    let (status, _, read) = send(&case, &officer, (Method::GET, &path), none, None).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!((2, "cardiology"), versioned(&read), "{read}");
    let (status, _, result) = send(
        &case,
        &officer,
        (Method::POST, "/evaluation"),
        none,
        Some(&request(MODULE_ID, &case.ehr_id)),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{result}");
    let uid = Uuid::parse_str(result["uid"]["value"].as_str().unwrap()).unwrap();
    let rows = ferrotask_store::history::rows(case.stores.application.pool(), uid)
        .await
        .unwrap();
    assert_eq!(
        vec!["local|cardiology"],
        rows.iter()
            .map(|row| row.data_category.as_str())
            .collect::<Vec<_>>(),
        "the decision record is kept under the whole category in force, terminology and code"
    );
}
