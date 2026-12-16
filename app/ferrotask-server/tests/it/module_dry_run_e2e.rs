// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The dry run of a decision module's load, `POST /definition?dry_run=true`
//! (CDS 3.0.0 draft master10, "The evaluation service", `validate_module`;
//! master14, the resource table; `docs/architecture.md` section 11.1), over
//! the store and the reference CDR: a module that would load answers an
//! empty `VALIDATION_REPORT`, a module of each refused load check family
//! answers its `L-` codes with their JSON pointers (master13, "Load
//! refusals"), and no dry run stores an artefact or writes a journal
//! entry. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::api_e2e::{Case, case};
use crate::settings_e2e::admitted;

/// The module the cases validate: the evaluation suite's calculator, which
/// loads against the template the reference CDR serves.
fn module() -> Value {
    serde_json::from_str(&crate::evaluation_e2e::module()).unwrap()
}

/// The `code pointer` of each refusal a `VALIDATION_REPORT` answers, after
/// checking that each is an `openehr_cds` code with a message.
fn refusals(report: &Value) -> Vec<String> {
    let codes = report["refusals"].as_array().unwrap();
    let pointers = report["pointers"].as_array().unwrap();
    let messages = report["messages"].as_array().unwrap();
    assert_eq!(codes.len(), pointers.len(), "{report}");
    assert_eq!(codes.len(), messages.len(), "{report}");
    for (code, message) in codes.iter().zip(messages) {
        assert_eq!(
            "openehr_cds", code["defining_code"]["terminology_id"]["value"],
            "{report}"
        );
        assert_eq!(code["value"], code["defining_code"]["code_string"]);
        assert!(
            !message.as_str().unwrap().is_empty(),
            "every refusal says what breaks it: {report}"
        );
    }
    codes
        .iter()
        .zip(pointers)
        .map(|(code, pointer)| {
            format!(
                "{} {}",
                code["value"].as_str().unwrap(),
                pointer.as_str().unwrap()
            )
        })
        .collect()
}

/// How many artefacts and journal entries the case's store holds.
async fn held(case: &Case) -> (i64, i64) {
    let pool = case.stores.owner.pool();
    let artefacts: i64 = sqlx::query_scalar("SELECT count(*) FROM artefact")
        .fetch_one(pool)
        .await
        .unwrap();
    let entries: i64 = sqlx::query_scalar("SELECT count(*) FROM journal_outbox")
        .fetch_one(pool)
        .await
        .unwrap();
    (artefacts, entries)
}

#[tokio::test]
async fn a_module_that_would_load_answers_an_empty_report_and_is_not_stored() {
    const CASE: &str = "a_module_that_would_load_answers_an_empty_report_and_is_not_stored";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let before = held(&case).await;
    let (status, report) = case.post("/definition?dry_run=true", &module()).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!(
        json!({"refusals": [], "pointers": [], "messages": []}),
        report
    );
    assert_eq!(
        before,
        held(&case).await,
        "a dry run stores no artefact and writes no journal entry"
    );
    let id = module()["id"]["value"].as_str().unwrap().to_owned();
    let (status, read) = case.get(&format!("/definition/{id}")).await;
    assert_eq!(StatusCode::NOT_FOUND, status, "{read}");
}

/// A module changed by `change`, with the refusals its dry run answers.
type Family = (&'static str, fn(&mut Value), &'static [&'static str]);

/// One module per refused load check family (master13, "Load
/// refusals"), with every `code pointer` its report names.
const FAMILIES: &[Family] = &[
    (
        "a member unknown to its class",
        |module| module["colour"] = json!("red"),
        &["L-JSON-MEMBER /colour"],
    ),
    (
        "a language version the engine does not implement",
        |module| module["language_version"] = json!("9.9.9"),
        &["L-LANG-VERSION /language_version"],
    ),
    (
        "a version modifier that does not fit the lifecycle state",
        |module| module["id"]["value"] = json!("org.ferrotask::e2e_notes.v0.1.0"),
        &["L-ID-STATE /id/value"],
    ),
    (
        "a rejected module",
        |module| module["description"]["lifecycle_state"] = json!("rejected"),
        &["L-LIFECYCLE-REJECTED /description/lifecycle_state"],
    ),
    (
        "a name that breaks the name rule",
        |module| module["outputs"][0]["name"] = json!("Note-Count"),
        &[
            "L-NAME-GRAMMAR /outputs/0/name",
            "L-TERM-TEXT /outputs/0/name",
        ],
    ),
    (
        "an import of a module that is not loaded",
        |module| {
            module["imports"] = json!([{
                "_type": "MODULE_IMPORT",
                "alias": "other",
                "module": {"_type": "MODULE_ID", "value": "org.ferrotask::absent.v0.1.0-alpha.1"}
            }]);
        },
        &[
            "L-IMPORT-UNRESOLVED /imports/0/module",
            "L-MANIFEST /dependencies/artefacts",
        ],
    ),
    (
        "an expression that names nothing",
        |module| module["outputs"][0]["expression"] = json!("count(missing)"),
        &["L-EXPR-NAME /outputs/0/expression"],
    ),
    (
        "an element path that names no node of the template",
        |module| {
            module["data_requirements"][0]["elements"][0]["path"] =
                json!("/data[at0001]/events[at0002]/data[at0003]/items[at9999]/value");
        },
        &["L-DATA-PATH /data_requirements/0/elements/0/path"],
    ),
    (
        "a term with no text",
        |module| {
            module["terminology"]["term_definitions"][0]["terms"]
                .as_array_mut()
                .unwrap()
                .retain(|term| term["code"] != "note_count");
        },
        &["L-TERM-TEXT /outputs/0/name"],
    ),
    (
        "a score output with no RM class and target",
        |module| module["outputs"][0]["action_class"] = json!("score"),
        &[
            "L-OUTPUT /outputs/0/rm_class",
            "L-AUTOMATION /outputs/0/action_class",
        ],
    ),
];

#[tokio::test]
async fn each_refused_load_check_family_answers_its_codes_and_pointers() {
    const CASE: &str = "each_refused_load_check_family_answers_its_codes_and_pointers";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let before = held(&case).await;
    for (family, change, expected) in FAMILIES {
        let mut refused = module();
        change(&mut refused);
        let (status, report) = case.post("/definition?dry_run=true", &refused).await;
        assert_eq!(StatusCode::OK, status, "{family}: {report}");
        assert_eq!(*expected, refusals(&report).as_slice(), "{family}");
    }
    assert_eq!(
        before,
        held(&case).await,
        "a refused dry run stores no artefact and writes no journal entry"
    );
}
