// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use ferrotask_cds::canonical::DigestAlgorithm;
use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::Keyring;
use ferrotask_tp::source::ModuleSource;

use crate::fixture::{example, load_into, refusals};

// NOTE: CDS 3.0.0 draft master13, The conformance suite: the example module
// of master12 is part of the valid set.
#[test]
fn the_unmodified_draft_example_loads() {
    assert_eq!(refusals(&example()), Vec::new());
}

#[test]
fn a_loaded_module_keeps_its_signature_requirements_and_expressions() {
    let mut set = ModuleSet::default();
    load_into(&mut set, &example(), &Keyring::default()).expect("loads");
    let id = "org.example::cha2ds2_vasc.v1.0.0-rc.1";
    let loaded = set.get(id).expect("loaded");
    assert!(set.module(id).is_some());
    let signature = loaded.signature();
    let inputs: Vec<_> = signature
        .inputs
        .iter()
        .flatten()
        .map(|item| (item.name.as_str(), item.r#type.as_str(), item.min))
        .collect();
    assert_eq!(
        inputs,
        [
            ("birth_date", "Iso8601_date", 1),
            ("sex", "Terminology_code", 1)
        ]
    );
    let outputs: Vec<_> = signature
        .outputs
        .iter()
        .flatten()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(outputs, ["cha2ds2_vasc"]);
    let requirements: Vec<_> = loaded
        .all_data_requirements()
        .iter()
        .map(|(_, r)| r.name.as_str())
        .collect();
    assert_eq!(requirements, ["diagnoses"]);
    let checked = loaded
        .expressions()
        .get("/definitions/0/expression")
        .expect("typed at load");
    assert_eq!(checked.ty().to_string(), "Integer");
    assert_eq!(
        loaded
            .expressions()
            .get("/definitions/7/expression")
            .map(|c| c.ty().to_string())
            .as_deref(),
        Some("Boolean")
    );
    assert!(
        loaded
            .expressions()
            .get("/rule_sets/0/rules/0/condition")
            .is_some()
    );
    assert_eq!(loaded.digest(DigestAlgorithm::Sha256).value.len(), 64);
}

#[test]
fn loading_the_same_content_again_returns_the_loaded_module() {
    let mut set = ModuleSet::default();
    load_into(&mut set, &example(), &Keyring::default()).expect("loads");
    load_into(&mut set, &example(), &Keyring::default()).expect("the same content loads again");
    let mut changed = example();
    changed["description"]["details"][0]["purpose"] = "Another purpose.".into();
    assert!(matches!(
        load_into(&mut set, &changed, &Keyring::default()),
        Err(ferrotask_cds::set::LoadFailure::Conflict { .. })
    ));
}
