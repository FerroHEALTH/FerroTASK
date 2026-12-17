// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS 3.0.0 draft's worked `sepsis_screen` module, the module the PROC
//! 2.0.0 draft's worked work plan calls. It is `published`, so it loads only
//! with its signature verified under the example key (master03,
//! `Published_complete`; master12, Digests and signatures; master13,
//! `L-ID-STATE`, `L-PUBLISHED`, `L-DIGEST`, `L-SIGNATURE-SIGNER`,
//! `L-SIGNATURE`, `L-MANIFEST` and `L-DATA-PATH`), and its signature fits
//! the plan's decision call (PROC 2.0.0 draft, Decision calls, Load-time
//! checks).

#![expect(
    clippy::disallowed_types,
    reason = "the cases build module variants on their JSON form"
)]

use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::refusal::{LoadCode, Refusal};
use ferrotask_cds::set::{LoadFailure, LoadedModule, ModuleSet};
use ferrotask_cds::trust::{Keyring, TrustedKey};
use serde_json::Value;

use crate::fixture::plans;

/// The worked module.
const MODULE: &str = include_str!("../../../../docs/drafts/cds/examples/sepsis_screen.module.json");

/// The operational template its paths resolve in and its manifest pins.
const TEMPLATE: &[u8] = include_bytes!("../../../../docs/drafts/cds/examples/sepsis_screen.opt");

/// The example signing key's public JSON Web Key.
const KEY: &str =
    include_str!("../../../../docs/drafts/cds/examples/sepsis_screen.public.jwk.json");

/// The PROC 2.0.0 draft's worked work plan.
const PLAN: &str =
    include_str!("../../../../conformance/tp-cases/bases/sepsis_screening.work_plan.json");

fn module() -> Value {
    serde_json::from_str(MODULE).expect("the module is JSON")
}

/// A keyring that trusts the example key for `namespace`.
fn trusting(namespace: &str) -> Keyring {
    Keyring::default().with_key(
        namespace,
        TrustedKey::from_jwk(KEY).expect("the example key reads"),
    )
}

/// Loads `module` against the `served` templates under `keyring`.
fn load(
    module: &Value,
    served: Vec<Vec<u8>>,
    keyring: &Keyring,
) -> Result<std::sync::Arc<LoadedModule>, LoadFailure> {
    let artefacts = Artefacts::new(served).expect("OPT 1.4 documents");
    let plans = plans("individual");
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &plans,
    };
    let text = serde_json::to_string(module).expect("serialises");
    ModuleSet::default().load(&text, &context)
}

/// The refusals of loading `module` against `served` under `keyring`.
fn refusals(module: &Value, served: Vec<Vec<u8>>, keyring: &Keyring) -> Vec<Refusal> {
    match load(module, served, keyring) {
        Ok(_) => Vec::new(),
        Err(LoadFailure::Refused(error)) => error.refusals().to_vec(),
        Err(other) => panic!("unexpected failure: {other}"),
    }
}

fn assert_refused(found: &[Refusal], code: LoadCode, pointer: &str) {
    assert!(
        found
            .iter()
            .any(|refusal| refusal.code == code && refusal.pointer == pointer),
        "expected {code} at {pointer}, found {found:#?}"
    );
}

#[test]
fn the_published_module_loads_under_its_signing_key() {
    let loaded = load(&module(), vec![TEMPLATE.to_vec()], &trusting("org.example"))
        .expect("the worked module loads");
    assert_eq!(
        "org.example::sepsis_screen.v1.2.0",
        loaded.module().id.value
    );
}

#[test]
fn with_no_trusted_key_it_is_refused_with_l_signature_signer() {
    let found = refusals(&module(), vec![TEMPLATE.to_vec()], &Keyring::default());
    assert_refused(
        &found,
        LoadCode::SignatureSigner,
        "/authentication/signatures/0",
    );
    assert_eq!(1, found.len(), "only the signature is refused: {found:#?}");
}

#[test]
fn a_key_trusted_for_another_namespace_does_not_verify() {
    let found = refusals(&module(), vec![TEMPLATE.to_vec()], &trusting("org.other"));
    assert_refused(
        &found,
        LoadCode::SignatureSigner,
        "/authentication/signatures/0",
    );
}

#[test]
fn a_changed_member_breaks_the_digest_and_the_signature() {
    let mut changed = module();
    changed["description"]["details"][0]["purpose"] = "Another purpose.".into();
    let found = refusals(&changed, vec![TEMPLATE.to_vec()], &trusting("org.example"));
    assert_refused(&found, LoadCode::Digest, "/authentication/digest");
    assert_refused(&found, LoadCode::Signature, "/authentication/signatures/0");
}

#[test]
fn a_version_modifier_does_not_fit_the_published_state() {
    let mut changed = module();
    changed["id"]["value"] = "org.example::sepsis_screen.v1.2.0-rc.1".into();
    let found = refusals(&changed, vec![TEMPLATE.to_vec()], &trusting("org.example"));
    assert_refused(&found, LoadCode::IdState, "/id/value");
}

#[test]
fn a_published_module_without_its_signature_is_refused_with_l_published() {
    let mut changed = module();
    changed["authentication"]
        .as_object_mut()
        .expect("an authentication")
        .remove("signatures");
    let found = refusals(&changed, vec![TEMPLATE.to_vec()], &trusting("org.example"));
    assert_refused(&found, LoadCode::Published, "/authentication");
}

#[test]
fn a_template_other_than_the_pinned_one_is_refused_with_l_manifest() {
    let mut other = TEMPLATE.to_vec();
    other.push(b'\n');
    let found = refusals(&module(), vec![other], &trusting("org.example"));
    assert_refused(
        &found,
        LoadCode::Manifest,
        "/dependencies/artefacts/2/digest",
    );
}

#[test]
fn without_its_template_the_paths_do_not_resolve() {
    let found = refusals(&module(), Vec::new(), &trusting("org.example"));
    assert_refused(
        &found,
        LoadCode::DataPath,
        "/data_requirements/0/template_id",
    );
    assert_refused(&found, LoadCode::DataPath, "/outputs/0/target_path");
    assert_refused(&found, LoadCode::Manifest, "/dependencies/artefacts/2");
}

/// The plan's decision task.
fn call(plan: &Value) -> &Value {
    &plan["plans"][0]["body"]["members"][0]["call"]
}

/// The type of the plan's context variable `name`, with its class.
fn variable<'a>(plan: &'a Value, name: &str) -> (&'a str, &'a str) {
    let variable = plan["context"]
        .as_array()
        .expect("a context")
        .iter()
        .find(|variable| variable["name"] == name)
        .expect("the variable is declared");
    (
        variable["_type"].as_str().expect("a class"),
        variable["type"].as_str().expect("a type"),
    )
}

#[test]
fn its_signature_fits_the_worked_plans_decision_call() {
    let plan: Value = serde_json::from_str(PLAN).expect("the plan is JSON");
    let call = call(&plan);
    let loaded = load(&module(), vec![TEMPLATE.to_vec()], &trusting("org.example"))
        .expect("the worked module loads");
    assert_eq!(call["module"]["value"], loaded.module().id.value.as_str());
    let signature = loaded.signature();
    let outputs = signature.outputs.unwrap_or_default();
    for mapping in call["output_map"].as_array().expect("an output map") {
        let parameter = mapping["parameter"].as_str().expect("a parameter");
        let output = outputs
            .iter()
            .find(|output| output.name == parameter)
            .expect("each mapped output is in the signature");
        let (_, ty) = variable(&plan, mapping["variable"].as_str().expect("a variable"));
        assert_eq!(output.r#type, ty, "the variable's type is the output's");
    }
    let bound: Vec<&str> = call["input_map"].as_array().map_or_default(|map| {
        map.iter()
            .filter_map(|mapping| mapping["parameter"].as_str())
            .collect()
    });
    for input in signature.inputs.unwrap_or_default() {
        assert!(
            input.min == 0
                || bound.contains(&input.name.as_str())
                || input.data_requirement.is_some(),
            "the required input {} is bound or filled by a data requirement",
            input.name
        );
    }
    let result = call["result_variable"].as_str().expect("a result variable");
    assert_eq!(
        ("LOCAL_VARIABLE", "HIER_OBJECT_ID"),
        variable(&plan, result)
    );
}

// NOTE: CDS 3.0.0 draft master11, How a case runs: a module reaches `published` only when
// every case of its suites passes on the engine that evaluates it.
#[tokio::test]
async fn the_published_module_passes_its_own_test_suite() {
    let loaded = load(&module(), vec![TEMPLATE.to_vec()], &trusting("org.example"))
        .expect("the worked module loads");
    let reports = ferrotask_cds::suite::run(&loaded, &crate::evaluation::engine()).await;
    assert_eq!(5, reports.len(), "the module has five cases");
    for report in &reports {
        assert!(report.passed(), "{}: {:?}", report.case, report.failures());
    }
}
