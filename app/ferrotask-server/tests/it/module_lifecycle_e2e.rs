// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A deployed decision module moved by `set_lifecycle_state` (CDS 3.0.0
//! draft master03, "Lifecycle"): one moved to `deprecated` is still
//! evaluated by a decision call, a hook and a re-evaluation, and every
//! result records `module_deprecated` (master10); one moved to `rejected`
//! is evaluated by none of them, and a decision call naming it answers
//! `R-MODULE` (master13). The hook route and the re-evaluation lane read
//! the deployed modules from the catalog, which the cases read directly.
//! Each case says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "the binding's bodies are JSON")]

use ferrotask_cds::trust::Keyring;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_server::hooks::catalog::{Catalog as _, StoreCatalog};
use ferrotask_server::settings::rights::Person;
use ferrotask_store::lifecycle::{self, Move};
use ferrotask_testkit::module::MODULE_ID;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api_e2e::{Case, case, code, send, serve_as};
use crate::cds_binding_e2e::{request, served};
use crate::hooks_e2e::{Bed, SERVICE, deployment};
use crate::hooks_module::{signed, uploaded};
use crate::reference_cdr_e2e::adapter;
use crate::settings_e2e::{admitted, deviates_on_ehrbase};

/// The note module in development, the state a move to `rejected` leaves.
const DEVELOPMENT_ID: &str = "org.ferrotask::e2e_note_card.v1.0.0-alpha.1";

/// Uploads and deploys the note module with `change` applied, under
/// `declared_id`, bound to `patient-view` and to `record_opened`, and
/// serves the binding for a privacy officer; answers the base, the
/// module's content hash and the keys its signature verifies under.
async fn deployed(
    case: &Case,
    declared_id: &str,
    change: impl FnOnce(&mut Value),
) -> (String, [u8; 32], Keyring) {
    let served = served(case).await;
    let module = signed(&served, change);
    let (hash, _template) = uploaded(
        &case.stores,
        (&module.text, declared_id),
        &module.keyring,
        &served,
    )
    .await;
    let deployment = deployment(
        declared_id,
        &json!({"triggers": [
            {"_type": "TRIGGER_BINDING", "kind": "cds_hook", "hook": "patient-view", "service_id": SERVICE},
            {"_type": "TRIGGER_BINDING", "kind": "record_opened"}
        ]}),
    );
    Bed::deploy(&case.stores, &adapter(&case.cdr), &deployment, &module).await;
    let (base, _server) = serve_as(
        &case.stores,
        case.service.clone(),
        (adapter(&case.cdr), module.keyring.clone()),
        &case.log,
        Person::new("privacy-1", [Role::PrivacyOfficer]),
        Vec::new(),
    )
    .await;
    (base, hash, module.keyring)
}

/// Moves the stored module `hash` to `state`, as `set_lifecycle_state`
/// records it.
async fn moved(case: &Case, hash: &[u8; 32], state: LifecycleState) {
    let lane = case.stores.lane(&case.stores.application);
    let mut tx = case.stores.application.pool().begin().await.unwrap();
    lifecycle::set(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Move {
            artefact: hash,
            state: state.as_str(),
            set_by: "approver-1",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    lane.committed();
}

/// Posts a decision call of `module` for the case's EHR, `clinical` or
/// not, and answers its status and body.
async fn evaluate(case: &Case, base: &str, module: &str, clinical: bool) -> (StatusCode, Value) {
    let mut asked = request(module, &case.ehr_id);
    asked["clinical_use"] = json!(clinical);
    let (status, _, answer) = send(
        case,
        base,
        (Method::POST, "/evaluation"),
        (None, None),
        Some(&asked),
    )
    .await;
    (status, answer)
}

/// Whether the result `result` records the warning `code`.
fn warns(result: &Value, code: &str) -> bool {
    result["messages"]
        .as_array()
        .is_some_and(|messages| messages.iter().any(|message| message["code"] == code))
}

#[tokio::test]
async fn a_module_moved_to_deprecated_is_evaluated_with_its_warning() {
    const CASE: &str = "a_module_moved_to_deprecated_is_evaluated_with_its_warning";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, Box::pin(deprecated())).await;
}

async fn deprecated() {
    let case = Box::pin(case()).await;
    let (base, hash, keyring) = Box::pin(deployed(&case, MODULE_ID, |_| {})).await;
    let (status, result) = evaluate(&case, &base, MODULE_ID, true).await;
    assert_eq!(StatusCode::CREATED, status, "published: {result}");
    assert!(!warns(&result, "module_deprecated"), "{result}");

    moved(&case, &hash, LifecycleState::Deprecated).await;
    let (status, result) = evaluate(&case, &base, MODULE_ID, true).await;
    assert_eq!(StatusCode::CREATED, status, "deprecated: {result}");
    assert!(warns(&result, "module_deprecated"), "{result}");

    let catalog = StoreCatalog::new(case.stores.application.clone(), keyring);
    let services = catalog.services().await.unwrap();
    assert_eq!(1, services.len(), "the hook still serves the module");
    assert_eq!(LifecycleState::Deprecated, services[0].module.state());
    let deployed = catalog.deployed().await.unwrap();
    assert_eq!(1, deployed.len(), "re-evaluation still reads the module");
    assert_eq!(LifecycleState::Deprecated, deployed[0].module.state());
}

#[tokio::test]
async fn a_module_moved_to_rejected_is_never_evaluated() {
    const CASE: &str = "a_module_moved_to_rejected_is_never_evaluated";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, Box::pin(rejected())).await;
}

async fn rejected() {
    let case = Box::pin(case()).await;
    let (base, hash, keyring) = Box::pin(deployed(&case, DEVELOPMENT_ID, |module| {
        module["id"]["value"] = json!(DEVELOPMENT_ID);
        module["description"]["lifecycle_state"] = json!("development");
    }))
    .await;
    let catalog = StoreCatalog::new(case.stores.application.clone(), keyring);
    assert_eq!(
        1,
        catalog.services().await.unwrap().len(),
        "before the move"
    );
    let (status, result) = evaluate(&case, &base, DEVELOPMENT_ID, false).await;
    assert!(status.is_success(), "development: {status} {result}");

    moved(&case, &hash, LifecycleState::Rejected).await;
    let (status, refused) = evaluate(&case, &base, DEVELOPMENT_ID, false).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("R-MODULE", code(&refused), "{refused}");
    assert!(
        catalog.services().await.unwrap().is_empty(),
        "no hook serves a rejected module"
    );
    assert!(
        catalog.deployed().await.unwrap().is_empty(),
        "re-evaluation reads no rejected module"
    );
}
