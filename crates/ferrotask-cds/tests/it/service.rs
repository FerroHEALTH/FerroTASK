// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `service` cases of the CDS corpus: a request to the evaluation
//! service of master10 over a CDR holding the module's first test case's
//! compositions and the fixture templates (`ferrotask_cds::service`).
//!
//! The request is the first test case's, with the case's `request` JSON
//! Patch edits, and one composition being edited per member of `drafts`:
//! the first test case's first composition with that member's edits.
//! `expect.refused` names the refusal code `evaluate` answers;
//! `expect.result_unknown` asks `get_result` for a `uid` the service never
//! made; `expect.draft_index` names the draft positions the result's input
//! records carry, with `expect.inputs_present` the fact `A-INPUTS` reads
//! (master06, "The composition being edited"; master13).

#![expect(
    clippy::disallowed_types,
    reason = "a case is canonical JSON that the runner edits member by member"
)]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use ferrotask_cds::evaluate::Evaluation;
use ferrotask_cds::service::{Deployed, Refusal, Results, Service};
use ferrotask_cds::set::LoadedModule;
use ferrotask_cds::suite::Fixtures;
use ferrotask_engine::cdr::{Column, EhrId, Rows, Template, TemplateId, VersionUid};
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use uuid::Uuid;

/// The subject's EHR id, synthetic.
const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

/// The results kept in memory.
#[derive(Default)]
struct Memory(Mutex<BTreeMap<Uuid, EvaluationResult>>);

impl Results for Memory {
    type Error = Infallible;

    fn put(
        &self,
        result: &EvaluationResult,
        _data_category: &str,
    ) -> impl Future<Output = Result<(), Infallible>> + Send {
        let uid = Uuid::parse_str(result.uid.value()).unwrap();
        self.0.lock().unwrap().insert(uid, result.clone());
        ready(Ok(()))
    }

    fn get(
        &self,
        uid: Uuid,
    ) -> impl Future<Output = Result<Option<EvaluationResult>, Infallible>> + Send {
        ready(Ok(self.0.lock().unwrap().get(&uid).cloned()))
    }
}

/// The CDR: the first test case's compositions in the EHR, every compiled
/// query returning them all, and the fixture templates by their ids.
fn cdr(module: &LoadedModule, compositions: &[(String, Value)]) -> Result<FixtureCdr, String> {
    let ehr = EhrId::new(EHR);
    let mut cdr = FixtureCdr::default();
    let mut rows = Vec::new();
    for (uid, content) in compositions {
        let composition = serde_json::from_value(content.clone()).map_err(|e| e.to_string())?;
        cdr = cdr.with_composition(ehr.clone(), VersionUid::new(uid.clone()), composition);
        rows.push(vec![
            RawValue::from_string(json!(uid).to_string()).map_err(|e| e.to_string())?,
        ]);
    }
    for requirement in module.requirements() {
        let query = requirement
            .request(
                &module.content_hash(),
                &ehr,
                &"2026-03-31T10:00:00+00:00[UTC]"
                    .parse::<jiff::ZonedDateTime>()
                    .unwrap(),
            )
            .unwrap()
            .query;
        cdr = cdr.with_rows(
            &query,
            Some(&ehr),
            Rows {
                columns: vec![Column {
                    name: "uid".to_owned(),
                    path: Some("/uid/value".to_owned()),
                }],
                rows: rows.clone(),
            },
        );
    }
    for name in ["problem_list.opt", "stroke_risk_score.opt"] {
        let xml = std::fs::read_to_string(format!(
            "{}/tests/fixtures/templates/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .map_err(|e| e.to_string())?;
        let opt = openehr_its::opt14::from_xml(&xml).map_err(|e| e.to_string())?;
        cdr = cdr.with_template(
            TemplateId::Adl14(opt.template_id.value.clone()),
            Template::Adl14(xml),
        );
    }
    Ok(cdr)
}

/// The first test case's compositions of `document`, by version uid.
fn compositions(document: &Value) -> Vec<(String, Value)> {
    document["test_cases"][0]["compositions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let mut content = c.clone();
            if let Some(members) = content.as_object_mut() {
                members.remove("uid");
            }
            (
                c["uid"]["value"].as_str().unwrap_or_default().to_owned(),
                content,
            )
        })
        .collect()
}

/// The case's request: the first test case's, with its edits and drafts.
fn request(
    case: &Value,
    document: &Value,
    compositions: &[(String, Value)],
) -> Result<EvaluationRequest, String> {
    let test = &document["test_cases"][0];
    let mut request = json!({
        "_type": "EVALUATION_REQUEST",
        "module": document["id"],
        "subject": {"_type": "HIER_OBJECT_ID", "value": EHR},
        "instant": test["instant"],
        "time_zone": test["time_zone"],
        "inputs": test["inputs"],
        "clinical_use": false,
        "requested_by": "conformance",
        "requested_time": test["instant"],
    });
    let edits = case["request"].as_array().cloned().unwrap_or_default();
    crate::conformance::patch(&mut request, &edits)?;
    let mut drafts = Vec::new();
    for edits in case["drafts"].as_array().into_iter().flatten() {
        let mut draft = compositions
            .first()
            .ok_or("the case has no composition")?
            .1
            .clone();
        crate::conformance::patch(&mut draft, edits.as_array().ok_or("drafts holds no edits")?)?;
        drafts.push(draft);
    }
    if !drafts.is_empty() {
        request["context"] = json!({"_type": "EVALUATION_CONTEXT", "draft_compositions": drafts});
    }
    serde_json::from_value(request).map_err(|e| format!("the request: {e}"))
}

/// The expectations of `expect` an evaluation does not meet.
fn unmet(expect: &Value, evaluation: &Evaluation) -> Vec<String> {
    let inputs = evaluation.result.inputs.iter().flatten();
    let drafts: Vec<i64> = inputs
        .clone()
        .filter_map(|input| input.draft_index.map(i64::from))
        .collect();
    let committed = inputs.filter(|input| input.version_uid.is_some()).count();
    let wanted: Vec<i64> = expect["draft_index"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    let mut failures = Vec::new();
    if drafts != wanted {
        failures.push(format!("draft inputs {drafts:?}, expected {wanted:?}"));
    }
    if let Some(count) = expect["committed_inputs"].as_u64()
        && u64::try_from(committed).ok() != Some(count)
    {
        failures.push(format!("{committed} committed inputs, expected {count}"));
    }
    if let Some(present) = expect["inputs_present"].as_bool()
        && evaluation.inputs_present != present
    {
        failures.push(format!("inputs_present {}", evaluation.inputs_present));
    }
    failures
}

/// Runs a `service` case of `module`, whose JSON form is `document`.
pub(crate) async fn run(
    case: &Value,
    module: &Arc<LoadedModule>,
    document: &Value,
) -> Result<(), String> {
    let compositions = compositions(document);
    let request = request(case, document, &compositions)?;
    let cdr = cdr(module, &compositions)?;
    let mut service = Service::new(Memory::default(), "ferrotask conformance", "2026a");
    service.serve(
        Arc::clone(module),
        Deployed {
            parameters: BTreeMap::new(),
            data_category: "conformance".to_owned(),
        },
    );
    let fixtures = Fixtures::of(
        &module
            .module()
            .test_cases
            .as_ref()
            .ok_or("the module has no test case")?[0],
    );
    let expect = &case["expect"];
    if expect["result_unknown"] == true {
        let unknown = HierObjectId::new(Uuid::now_v7().to_string()).map_err(|e| e.to_string())?;
        return match service.get_result(&unknown, &cdr).await {
            Err(error) if error.refusal().map(Refusal::code) == Some("R-RESULT-UNKNOWN") => Ok(()),
            other => Err(format!("get_result answered {other:?}")),
        };
    }
    if let Some(code) = expect["refused"].as_str() {
        return match service.evaluate(request, &cdr, &fixtures).await {
            Err(error) if error.refusal().map(Refusal::code) == Some(code) => {
                if service.results().0.lock().unwrap().is_empty() {
                    Ok(())
                } else {
                    Err(format!("{code} kept a result"))
                }
            }
            other => Err(format!("evaluate answered {other:?}, expected {code}")),
        };
    }
    let prepared = service
        .prepare::<_, Infallible>(request, &cdr)
        .await
        .map_err(|e| e.to_string())?;
    let ehr = prepared.read(&cdr).await.map_err(|e| e.to_string())?;
    let failures = unmet(expect, &prepared.evaluate(&ehr, &fixtures).await);
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

/// A completed result whose `cards` and `actions` are the ones given,
/// `None` leaving the member out.
fn emitting(cards: Option<&str>, actions: Option<&str>) -> EvaluationResult {
    let mut result = json!({
        "_type": "EVALUATION_RESULT",
        "uid": {"_type": "HIER_OBJECT_ID", "value": "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9f0081"},
        "module": {"_type": "MODULE_ID", "value": "org.example::sepsis_screen.v1.2.0"},
        "module_digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "aa"},
        "requested_by": "nurse",
        "clinical_use": true,
        "subject": {"_type": "HIER_OBJECT_ID", "value": EHR},
        "instant": {"_type": "Iso8601_date_time", "value": "2026-12-12T09:00:00Z"},
        "time_zone": "Europe/Amsterdam",
        "tzdb_version": "2026a",
        "engine": "ferrotask test",
        "status": "completed",
    });
    for (member, items) in [("cards", cards), ("actions", actions)] {
        if let Some(items) = items {
            result[member] = serde_json::from_str::<Value>(items).unwrap();
        }
    }
    serde_json::from_value(result).unwrap()
}

// NOTE: CDS 3.0.0 draft master10, Kept results and decision records: a card or an action keeps the result.
#[test]
fn a_card_or_an_action_keeps_the_result_and_nothing_else_does() {
    let item = r#"[{"_type": "EMITTED_ITEM", "name": "sepsis_card", "uuid": "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9f0082", "rules": ["sepsis_likely"]}]"#;
    assert!(ferrotask_cds::service::emits(&emitting(Some(item), None)));
    assert!(ferrotask_cds::service::emits(&emitting(None, Some(item))));
    assert!(!ferrotask_cds::service::emits(&emitting(None, None)));
    assert!(!ferrotask_cds::service::emits(&emitting(
        Some("[]"),
        Some("[]")
    )));
}
