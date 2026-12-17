// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A module loaded in the lifecycle state a `set_lifecycle_state` move set
//! (CDS 3.0.0 draft master03, "Lifecycle"): one moved to `rejected` is
//! refused with `L-LIFECYCLE-REJECTED` (master13), one moved to
//! `deprecated` is evaluated and its result records `module_deprecated`
//! (master10), and a state no move reaches is refused.

#![expect(
    clippy::disallowed_types,
    reason = "the cases build module variants on their JSON form"
)]

use std::sync::Arc;

use ferrotask_cds::load::LoadContext;
use ferrotask_cds::refusal::LoadCode;
use ferrotask_cds::set::{LoadFailure, LoadedModule, ModuleSet, MovedFailure};
use ferrotask_cds::trust::Keyring;
use ferrotask_operator_api::lifecycle::LifecycleState;
use serde_json::{Value, json};

use crate::evaluation::evaluate_case;
use crate::fixture::{artefacts, example, plans};
use crate::signatures::signed_published;

/// Loads `module` into `set` in the state `effective`, under `keyring`.
fn load_moved_into(
    set: &mut ModuleSet,
    module: &Value,
    keyring: &Keyring,
    effective: LifecycleState,
) -> Result<Arc<LoadedModule>, MovedFailure> {
    let artefacts = artefacts();
    let plans = plans("individual");
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &plans,
    };
    let text = serde_json::to_string(module).expect("serialises");
    set.load_moved(&text, &context, effective)
}

/// Loads `module` into an empty set in the state `effective`.
fn load_moved(
    module: &Value,
    effective: LifecycleState,
) -> Result<Arc<LoadedModule>, MovedFailure> {
    load_moved_into(
        &mut ModuleSet::default(),
        module,
        &Keyring::default(),
        effective,
    )
}

/// Asserts that `loaded` is refused with `L-LIFECYCLE-REJECTED` alone.
fn assert_rejected(loaded: Result<Arc<LoadedModule>, MovedFailure>) {
    match loaded {
        Err(MovedFailure::Load(LoadFailure::Refused(error))) => assert_eq!(
            error
                .refusals()
                .iter()
                .map(|refusal| (refusal.code, refusal.pointer.as_str()))
                .collect::<Vec<_>>(),
            [(LoadCode::LifecycleRejected, "/description/lifecycle_state")]
        ),
        other => panic!("refused as rejected, got {other:?}"),
    }
}

/// Asserts that `loaded` is refused as a state no move reaches.
fn assert_no_move(loaded: &Result<Arc<LoadedModule>, MovedFailure>, state: LifecycleState) {
    assert!(
        matches!(loaded, Err(MovedFailure::NoMove { state: refused, .. }) if *refused == state),
        "{loaded:?}"
    );
}

/// Returns whether `module`'s evaluation of its first case records the
/// warning `code`.
async fn warns(module: &LoadedModule, code: &str) -> bool {
    evaluate_case(module, 0)
        .await
        .messages
        .iter()
        .flatten()
        .any(|message| message.code == code)
}

#[test]
fn a_release_candidate_moved_to_rejected_is_refused() {
    assert_rejected(load_moved(&example(), LifecycleState::Rejected));
}

#[test]
fn a_development_module_moved_to_rejected_is_refused() {
    let mut module = example();
    module["description"]["lifecycle_state"] = json!("development");
    module["id"]["value"] = json!("org.example::cha2ds2_vasc.v1.0.0-alpha.1");
    assert_rejected(load_moved(&module, LifecycleState::Rejected));
}

#[tokio::test]
async fn a_published_module_moved_to_deprecated_is_evaluated_with_its_warning() {
    let (module, keyring) = signed_published();
    let moved = load_moved_into(
        &mut ModuleSet::default(),
        &module,
        &keyring,
        LifecycleState::Deprecated,
    )
    .expect("a moved module loads");
    assert_eq!(LifecycleState::Deprecated, moved.state());
    assert!(warns(&moved, "module_deprecated").await);
}

#[tokio::test]
async fn a_published_module_with_no_move_records_no_deprecation() {
    let (module, keyring) = signed_published();
    let loaded = load_moved_into(
        &mut ModuleSet::default(),
        &module,
        &keyring,
        LifecycleState::Published,
    )
    .expect("loads");
    assert_eq!(LifecycleState::Published, loaded.state());
    assert!(!warns(&loaded, "module_deprecated").await);
}

#[test]
fn a_module_in_its_declared_state_loads() {
    let loaded = load_moved(&example(), LifecycleState::ReleaseCandidate).expect("loads");
    assert_eq!(LifecycleState::ReleaseCandidate, loaded.state());
}

// NOTE: CDS 3.0.0 draft master03, "Lifecycle": only published to deprecated and development or release_candidate to rejected are made on a loaded module.
#[test]
fn a_state_no_move_reaches_is_refused() {
    for state in [
        LifecycleState::Development,
        LifecycleState::Published,
        LifecycleState::Deprecated,
    ] {
        assert_no_move(&load_moved(&example(), state), state);
    }
    let (module, keyring) = signed_published();
    assert_no_move(
        &load_moved_into(
            &mut ModuleSet::default(),
            &module,
            &keyring,
            LifecycleState::Rejected,
        ),
        LifecycleState::Rejected,
    );
}

#[test]
fn a_module_loaded_in_another_state_is_refused() {
    let mut set = ModuleSet::default();
    load_moved_into(
        &mut set,
        &example(),
        &Keyring::default(),
        LifecycleState::ReleaseCandidate,
    )
    .expect("loads");
    assert_no_move(
        &load_moved_into(
            &mut set,
            &example(),
            &Keyring::default(),
            LifecycleState::Rejected,
        ),
        LifecycleState::Rejected,
    );
}
