// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Imports (CDS 3.0.0 draft, master03, Imports and visibility and
//! `DEPENDENCY_MANIFEST`): an import resolves only to a loaded module at its
//! pinned digest, with `L-IMPORT-UNRESOLVED`, `L-IMPORT-CYCLE`,
//! `L-IMPORT-MODIFIER`, `L-IMPORT-VISIBILITY`, `L-IMPORT-BINDING` and the
//! module pins of `L-MANIFEST`.

#![expect(
    clippy::disallowed_types,
    reason = "the cases build module variants on their JSON form"
)]

use ferrotask_cds::canonical::DigestAlgorithm;
use ferrotask_cds::refusal::{LoadCode, Refusal};
use ferrotask_cds::set::{LoadFailure, ModuleSet};
use ferrotask_cds::trust::Keyring;
use serde_json::{Value, json};

use crate::fixture::{example, load_into, push};
use crate::refusals::{definition, published};

/// The library's identifier.
const LIBRARY: &str = "org.example::risk_library.v1.0.0-rc.1";

/// A library with one required input, one public and one private definition.
fn library() -> Value {
    let term = |code: &str| json!({"_type": "TERM", "code": code, "text": code});
    json!({
        "_type": "DECISION_MODULE",
        "id": {"_type": "MODULE_ID", "value": LIBRARY},
        "kind": "library",
        "lifecycle_state": "release_candidate",
        "language_version": "3.0.0-draft",
        "rm_release": "1.2.0",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "description": {
            "_type": "RESOURCE_DESCRIPTION",
            "original_author": {"name": "Example"},
            "lifecycle_state": "release_candidate",
            "details": [{
                "_type": "RESOURCE_DESCRIPTION_ITEM",
                "language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
                "purpose": "Shared risk definitions."
            }]
        },
        "intended_use": {"_type": "INTENDED_USE", "automation_ceiling": "proposal"},
        "inputs": [{"_type": "INPUT_DEFINITION", "name": "age_years", "type": "Integer", "min": 1}],
        "definitions": [
            {"_type": "DEFINITION", "name": "elderly", "type": "Boolean", "expression": "age_years >= 75", "visibility": "public"},
            {"_type": "DEFINITION", "name": "secret", "type": "Boolean", "expression": "age_years >= 65", "visibility": "private"}
        ],
        "terminology": {
            "_type": "MODULE_TERMINOLOGY",
            "term_definitions": [{"_type": "TERM_SET", "language": "en", "terms": [term("age_years"), term("elderly"), term("secret")]}]
        },
        "dependencies": {"_type": "DEPENDENCY_MANIFEST", "rm_release": "1.2.0"}
    })
}

/// The example importing the library as `lib`, binding `age_years` to
/// `expression`, with a manifest pin carrying `digest`.
fn importer(expression: &str, digest: Option<&str>) -> Value {
    let mut module = example();
    push(
        &mut module,
        "imports",
        json!({
            "_type": "MODULE_IMPORT",
            "module": {"_type": "MODULE_ID", "value": LIBRARY},
            "alias": "lib",
            "input_bindings": [{"_type": "INPUT_BINDING", "input": "age_years", "expression": expression}]
        }),
    );
    let mut pin =
        json!({"_type": "MODULE_PIN", "module": {"_type": "MODULE_ID", "value": LIBRARY}});
    if let Some(digest) = digest {
        pin["digest"] = json!({"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": digest});
    }
    push(&mut module["dependencies"], "modules", pin);
    module
}

/// A set holding the loaded library, and the library's sha-256 digest.
fn with_library() -> (ModuleSet, String) {
    let mut set = ModuleSet::default();
    load_into(&mut set, &library(), &Keyring::default()).expect("the library loads");
    let digest = set
        .get(LIBRARY)
        .expect("loaded")
        .digest(DigestAlgorithm::Sha256)
        .value;
    (set, digest)
}

/// Loads `module` into `set` and returns its refusals.
fn refused(set: &mut ModuleSet, module: &Value) -> Vec<Refusal> {
    match load_into(set, module, &Keyring::default()) {
        Ok(()) => Vec::new(),
        Err(LoadFailure::Refused(error)) => error.refusals().to_vec(),
        Err(other) => panic!("unexpected failure: {other}"),
    }
}

fn has(refusals: &[Refusal], code: LoadCode, pointer: &str) -> bool {
    refusals
        .iter()
        .any(|r| r.code == code && r.pointer == pointer)
}

#[test]
fn an_import_pinned_at_its_digest_resolves_and_its_public_features_read() {
    let (mut set, digest) = with_library();
    let mut module = importer("70", Some(&digest));
    definition(&mut module, "elderly_patient", "Boolean", "lib.elderly");
    assert_eq!(refused(&mut set, &module), Vec::new());
    let loaded = set
        .get("org.example::cha2ds2_vasc.v1.0.0-rc.1")
        .expect("loaded");
    assert!(loaded.imports().contains_key("lib"));
}

#[test]
fn an_import_not_loaded_or_not_at_its_pinned_digest_is_unresolved() {
    let found = refused(&mut ModuleSet::default(), &importer("70", None));
    assert!(
        has(&found, LoadCode::ImportUnresolved, "/imports/0/module"),
        "{found:#?}"
    );
    let (mut set, _digest) = with_library();
    let found = refused(&mut set, &importer("70", Some(&"0".repeat(64))));
    assert!(
        has(&found, LoadCode::ImportUnresolved, "/imports/0/module"),
        "{found:#?}"
    );
}

#[test]
fn an_import_the_manifest_does_not_pin_is_refused() {
    let (mut set, _digest) = with_library();
    let mut module = importer("70", None);
    module["dependencies"]
        .as_object_mut()
        .expect("object")
        .remove("modules");
    let found = refused(&mut set, &module);
    assert!(
        has(&found, LoadCode::Manifest, "/dependencies/modules"),
        "{found:#?}"
    );
}

#[test]
fn a_module_that_imports_itself_closes_a_cycle() {
    let mut module = example();
    let id = module["id"].clone();
    push(
        &mut module,
        "imports",
        json!({"_type": "MODULE_IMPORT", "module": id, "alias": "me"}),
    );
    let found = refused(&mut ModuleSet::default(), &module);
    assert!(
        has(&found, LoadCode::ImportCycle, "/imports/0/module"),
        "{found:#?}"
    );
}

#[test]
fn a_released_module_imports_no_modified_version() {
    let (mut set, digest) = with_library();
    let mut module = importer("70", Some(&digest));
    published(&mut module);
    let found = refused(&mut set, &module);
    assert!(
        has(&found, LoadCode::ImportModifier, "/imports/0/module"),
        "{found:#?}"
    );
}

#[test]
fn a_private_feature_of_an_import_is_not_visible() {
    let (mut set, digest) = with_library();
    let mut module = importer("70", Some(&digest));
    definition(&mut module, "peeking", "Boolean", "lib.secret");
    let found = refused(&mut set, &module);
    assert!(
        has(
            &found,
            LoadCode::ImportVisibility,
            "/definitions/8/expression"
        ),
        "{found:#?}"
    );
}

#[test]
fn bindings_name_exactly_the_imported_inputs_with_their_types() {
    let (mut set, digest) = with_library();
    let found = refused(&mut set, &importer("True", Some(&digest)));
    assert!(
        has(
            &found,
            LoadCode::ImportBinding,
            "/imports/0/input_bindings/0/expression"
        ),
        "{found:#?}"
    );
    let mut module = importer("70", Some(&digest));
    module["imports"][0]["input_bindings"][0]["input"] = "years".into();
    let found = refused(&mut set, &module);
    assert!(
        has(
            &found,
            LoadCode::ImportBinding,
            "/imports/0/input_bindings/0/input"
        ),
        "{found:#?}"
    );
    assert!(
        has(&found, LoadCode::ImportBinding, "/imports/0/input_bindings"),
        "{found:#?}"
    );
}
