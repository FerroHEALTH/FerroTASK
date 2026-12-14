// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A deployment checks a loaded module again (CDS 3.0.0 draft, master13,
//! Load refusals, the checks marked "deployment"): the deployed parameter
//! values (`L-PARAM`), the tables under them (`L-TABLE-OVERLAP`,
//! `L-TABLE-INCOMPLETE`), the ceiling (`L-CEILING`) and a new deployment of
//! a deprecated module (`L-DEPRECATED`), and a member of a work plan's
//! deployment (`L-DEPLOYMENT-MEMBER`, the governance profile).

#![expect(
    clippy::disallowed_types,
    reason = "the cases build module variants on their JSON form"
)]

use ferrotask_cds::load::LoadContext;
use ferrotask_cds::refusal::LoadCode;
use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::governance::Deployment;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_cds::draft::cds_3_0::result::named_value::NamedValue;
use serde_json::{Value, json};

use crate::fixture::{add_term, artefacts, example, load_into, plans, push};

/// A new deployment of `module` that sets `parameters`.
fn deployment(module: &Value, parameters: &[(&str, Value)]) -> Deployment {
    let mut deployment = Deployment::new(
        module["id"]["value"].as_str().expect("an id"),
        TerminologyCode {
            terminology_id: "local".to_owned(),
            terminology_version: None,
            code_string: "notes".to_owned(),
            uri: None,
        },
    );
    deployment.parameters = parameters
        .iter()
        .map(|(name, value)| NamedValue {
            name: (*name).to_owned(),
            value: value.clone(),
        })
        .collect();
    deployment
}

/// Loads `module` and checks a new `deployment` of it, returning the codes.
fn deploy(module: &Value, deployment: &Deployment) -> Vec<(LoadCode, String)> {
    deploy_as(module, deployment, true)
}

/// Loads `module` and checks `deployment` of it, `new` or an existing one.
fn deploy_as(module: &Value, deployment: &Deployment, new: bool) -> Vec<(LoadCode, String)> {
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
    match set.check_deployment(&loaded, (deployment, new), &context) {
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
    let module = with_parameter();
    let deployment = deployment(&module, &[("cut_off", json!(70))]);
    assert_eq!(deploy(&module, &deployment), Vec::new());
}

#[test]
fn a_deployed_value_off_its_constraint_or_undeclared() {
    let module = with_parameter();
    let deployment = deployment(&module, &[("cut_off", json!(90)), ("other", json!(1))]);
    let found = deploy(&module, &deployment);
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
    let deployment = deployment(&module, &[("cut_off", json!(68))]);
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
    let module = example();
    let mut deployment = deployment(&module, &[]);
    deployment.automation_ceiling = Some(AutomationCeiling::UnattendedDerived);
    let found = deploy(&module, &deployment);
    assert_eq!(
        found,
        [(LoadCode::Ceiling, "/automation_ceiling".to_owned())]
    );
}

#[test]
fn a_new_deployment_of_a_deprecated_module() {
    let mut module = example();
    module["description"]["lifecycle_state"] = "deprecated".into();
    module["id"]["value"] = "org.example::cha2ds2_vasc.v1.0.0".into();
    let found = deploy(&module, &deployment(&module, &[]));
    assert_eq!(
        found,
        [(
            LoadCode::Deprecated,
            "/description/lifecycle_state".to_owned()
        )]
    );
    assert_eq!(
        deploy_as(&module, &deployment(&module, &[]), false),
        Vec::new()
    );
}

#[test]
fn a_deployed_value_of_another_type() {
    let module = with_parameter();
    let found = deploy(
        &module,
        &deployment(&module, &[("cut_off", json!("seventy"))]),
    );
    assert_eq!(found, [(LoadCode::Param, "/parameters/0".to_owned())]);
}

#[test]
fn a_work_plans_member_on_a_modules_deployment() {
    let module = example();
    let mut deployment = deployment(&module, &[]);
    deployment.confirming_role = Some("nurse".to_owned());
    let found = deploy(&module, &deployment);
    assert_eq!(
        found,
        [(LoadCode::DeploymentMember, "/confirming_role".to_owned())]
    );
}
