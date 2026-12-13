// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A deployment checks a loaded module again (CDS 3.0.0 draft, master13,
//! Load refusals, the checks marked "deployment"): the deployed parameter
//! values (`L-PARAM`), the tables under them (`L-TABLE-OVERLAP`,
//! `L-TABLE-INCOMPLETE`), the ceiling (`L-CEILING`) and a new deployment of
//! a deprecated module (`L-DEPRECATED`).

#![expect(
    clippy::disallowed_types,
    reason = "the cases build module variants on their JSON form"
)]

use std::collections::BTreeMap;

use ferrotask_cds::load::{Deployment, LoadContext};
use ferrotask_cds::refusal::LoadCode;
use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::Keyring;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use serde_json::{Value, json};

use crate::fixture::{add_term, artefacts, example, load_into, plans, push};

/// Loads `module` and checks `deployment` against it, returning the codes.
fn deploy(module: &Value, deployment: &Deployment) -> Vec<(LoadCode, String)> {
    let mut set = ModuleSet::default();
    load_into(&mut set, module, &Keyring::default()).expect("loads");
    let id = module["id"]["value"].as_str().expect("an id");
    let loaded = set.get(id).expect("loaded").clone();
    let artefacts = artefacts();
    let plans = plans("individual");
    let keyring = Keyring::default();
    let context = LoadContext {
        keyring: &keyring,
        artefacts: &artefacts,
        definitions: &plans,
    };
    match set.check_deployment(&loaded, deployment, &context) {
        Ok(()) => Vec::new(),
        Err(error) => error
            .refusals()
            .iter()
            .map(|r| (r.code, r.pointer.clone()))
            .collect(),
    }
}

/// The example with an `Integer` parameter `cut_off` the age row reads, and a
/// constraint that it lies between 60 and 80.
fn with_parameter() -> Value {
    let mut module = example();
    push(
        &mut module,
        "parameters",
        json!({"_type": "PARAMETER_DEFINITION", "name": "cut_off", "type": "Integer", "default_value": "75", "constraint": "value >= 60 and value <= 80"}),
    );
    add_term(&mut module, "cut_off");
    module["decision_tables"][0]["rows"][2]["input_entries"][2] = ">= cut_off".into();
    module
}

#[test]
fn a_deployment_within_the_module_passes() {
    let deployment = Deployment {
        parameters: BTreeMap::from([("cut_off".to_owned(), "70".to_owned())]),
        ..Deployment::default()
    };
    assert_eq!(deploy(&with_parameter(), &deployment), Vec::new());
}

#[test]
fn a_deployed_value_off_its_constraint_or_undeclared() {
    let deployment = Deployment {
        parameters: BTreeMap::from([
            ("cut_off".to_owned(), "90".to_owned()),
            ("other".to_owned(), "1".to_owned()),
        ]),
        ..Deployment::default()
    };
    let found = deploy(&with_parameter(), &deployment);
    assert!(
        found.contains(&(LoadCode::Param, "/parameters/0".to_owned())),
        "{found:?}"
    );
    assert!(
        found.contains(&(LoadCode::Param, "/parameters".to_owned())),
        "{found:?}"
    );
}

#[test]
fn a_deployed_value_that_makes_rows_overlap() {
    let mut module = with_parameter();
    module["decision_tables"][0]["hit_policy"] = "unique".into();
    module["decision_tables"][0]
        .as_object_mut()
        .expect("object")
        .remove("aggregation");
    let rows = module["decision_tables"][0]["rows"]
        .as_array_mut()
        .expect("rows");
    rows.retain(|row| row["name"] == "row_age_75" || row["name"] == "row_age_65");
    module["decision_tables"][0]["rows"][1]["input_entries"][2] = "|65..<70|".into();
    for column in [0, 1, 3, 4, 5, 6] {
        module["decision_tables"][0]["rows"][0]["input_entries"][column] = "-".into();
        module["decision_tables"][0]["rows"][1]["input_entries"][column] = "-".into();
    }
    let deployment = Deployment {
        parameters: BTreeMap::from([("cut_off".to_owned(), "68".to_owned())]),
        ..Deployment::default()
    };
    let found = deploy(&module, &deployment);
    assert!(
        found
            .iter()
            .any(|(code, _)| *code == LoadCode::TableOverlap),
        "{found:?}"
    );
}

#[test]
fn a_ceiling_above_the_modules() {
    let deployment = Deployment {
        ceiling: AutomationCeiling::UnattendedDerived,
        ..Deployment::default()
    };
    let found = deploy(&example(), &deployment);
    assert_eq!(
        found,
        [(
            LoadCode::Ceiling,
            "/intended_use/automation_ceiling".to_owned()
        )]
    );
}

#[test]
fn a_new_deployment_of_a_deprecated_module() {
    let mut module = example();
    module["lifecycle_state"] = "deprecated".into();
    module["description"]["lifecycle_state"] = "deprecated".into();
    module["id"]["value"] = "org.example::cha2ds2_vasc.v1.0.0".into();
    let found = deploy(&module, &Deployment::default());
    assert_eq!(
        found,
        [(LoadCode::Deprecated, "/lifecycle_state".to_owned())]
    );
    let existing = Deployment {
        new: false,
        ..Deployment::default()
    };
    assert_eq!(deploy(&module, &existing), Vec::new());
}
