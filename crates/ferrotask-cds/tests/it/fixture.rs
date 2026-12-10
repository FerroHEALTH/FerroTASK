// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The suite's fixtures: the draft's example module, two synthetic
//! operational templates holding the archetype nodes its illustrative paths
//! name, the draft's example work plan with a parameter variable, and a
//! helper that loads a variant of the example and returns its refusals.

#![expect(
    clippy::disallowed_types,
    reason = "the tests build module variants on their JSON form"
)]

use std::collections::BTreeMap;

use ferrotask_cds::artefact::{Artefacts, TemplateArtefact};
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::refusal::{LoadCode, Refusal};
use ferrotask_cds::set::{LoadFailure, ModuleSet};
use ferrotask_cds::trust::Keyring;
use ferrotask_tp::source::DefinitionSource;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use serde_json::Value;

/// The example module of master12.
pub(crate) const EXAMPLE: &str =
    include_str!("../../../../docs/drafts/cds/examples/cha2ds2_vasc.module.json");

/// The example work plan of the PROC 2.0.0 draft.
const WORK_PLAN: &str =
    include_str!("../../../../docs/drafts/proc/examples/sepsis_screening.work_plan.json");

/// The identifier of the example work plan.
pub(crate) const PLAN_ID: &str =
    "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0";

/// Returns the example module's JSON form.
fn example() -> Value {
    serde_json::from_str(EXAMPLE).expect("the example is JSON")
}

/// Returns the templates the example's paths resolve in.
pub(crate) fn artefacts() -> Artefacts {
    let template = |name: &str| {
        let path = format!(
            "{}/tests/fixtures/templates/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        TemplateArtefact::from_bytes(std::fs::read(path).expect("fixture"))
            .expect("an OPT 1.4 document")
    };
    Artefacts::new()
        .with_template("Problem list", template("problem_list.opt"))
        .with_template("Stroke risk score", template("stroke_risk_score.opt"))
}

/// The loaded Task Planning definitions of the suite.
#[derive(Debug)]
pub(crate) struct Plans(BTreeMap<String, ProcDefinition>);

impl DefinitionSource for Plans {
    fn definition(&self, id: &str) -> Option<&ProcDefinition> {
        self.0.get(id)
    }
}

/// Returns the example work plan, with a `Boolean` parameter variable
/// `urgent` added and its subject set by `subject`.
pub(crate) fn plans(subject: &str) -> Plans {
    let mut plan: Value = serde_json::from_str(WORK_PLAN).expect("JSON");
    plan["subject_kind"] = Value::from(subject);
    plan["context"]
        .as_array_mut()
        .expect("a context")
        .push(serde_json::json!({
            "_type": "PARAMETER_VARIABLE",
            "name": "urgent",
            "type": "Boolean",
            "patient_derived": false,
            "is_mandatory": true
        }));
    let plan: WorkPlan = serde_json::from_value(plan).expect("a work plan");
    Plans(BTreeMap::from([(
        PLAN_ID.to_owned(),
        ProcDefinition::WorkPlan(Box::new(plan)),
    )]))
}

/// Loads `module` into `set` under the suite's sources and `keyring`.
pub(crate) fn load_into(
    set: &mut ModuleSet,
    module: &Value,
    keyring: &Keyring,
) -> Result<(), LoadFailure> {
    let artefacts = artefacts();
    let plans = plans("individual");
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &plans,
    };
    let text = serde_json::to_string(module).expect("serialises");
    set.load(&text, &context).map(|_loaded| ())
}

/// Loads `module` into an empty set and returns its refusals, none when it
/// loads.
pub(crate) fn refusals(module: &Value) -> Vec<Refusal> {
    match load_into(&mut ModuleSet::new(), module, &Keyring::new()) {
        Ok(()) => Vec::new(),
        Err(LoadFailure::Refused(error)) => error.refusals().to_vec(),
        Err(other) => panic!("unexpected failure: {other}"),
    }
}

/// Returns the valid base of the refusal cases: the example with the
/// definitions that call `DECISION_CONTEXT` functions with parameters
/// written without them, since the EL check types those only with #524.
pub(crate) fn base() -> Value {
    let mut module = example();
    for definition in module["definitions"].as_array_mut().expect("definitions") {
        let expression = definition["expression"].as_str().expect("text").to_owned();
        if expression.starts_with("age_in_years") {
            definition["expression"] = Value::from("70");
        } else if expression.contains("in_value_set") {
            definition["expression"] = Value::from("there_exists d : diagnoses ¦ True");
        }
    }
    module
}

/// Returns a variant of the base with `change` applied.
pub(crate) fn variant(change: impl FnOnce(&mut Value)) -> Value {
    let mut module = base();
    change(&mut module);
    module
}

/// Adds a term text for `code` to every term set of `module`.
pub(crate) fn add_term(module: &mut Value, code: &str) {
    for set in module["terminology"]["term_definitions"]
        .as_array_mut()
        .expect("term sets")
    {
        set["terms"]
            .as_array_mut()
            .expect("terms")
            .push(serde_json::json!({
                "_type": "TERM",
                "code": code,
                "text": code
            }));
    }
}

/// Appends `item` to the list member `key` of `object`, creating the list.
pub(crate) fn push(object: &mut Value, key: &str, item: Value) {
    match object.get_mut(key).and_then(Value::as_array_mut) {
        Some(list) => list.push(item),
        None => object[key] = Value::Array(vec![item]),
    }
}

/// Asserts that `module` is refused with `code` at `pointer`.
pub(crate) fn assert_refused(module: &Value, code: LoadCode, pointer: &str) {
    let found = refusals(module);
    assert!(
        found
            .iter()
            .any(|refusal| refusal.code == code && refusal.pointer == pointer),
        "expected {code} at {pointer}, found {found:#?}"
    );
}
