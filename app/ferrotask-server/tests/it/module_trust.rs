// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The deployment's trusted module signing keys, `[[keys.module_trust]]`
//! (`docs/architecture.md` sections 6.8 and 25.11): a `published` decision
//! module loads only when its signature verifies under a key the keyring
//! the section resolves to trusts for its signer's namespace, and is
//! refused with `L-SIGNATURE` under any other key or namespace (CDS 3.0.0
//! draft master12, "Digests and signatures"; master13). The store's catalog
//! serves a deployed module's hooks only under such a key. The catalog case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::path::PathBuf;

use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::refusal::LoadCode;
use ferrotask_cds::set::{LoadFailure, ModuleSet};
use ferrotask_cds::trust::Keyring;
use ferrotask_server::config::Profile;
use ferrotask_server::config::keys::{KeysSection, ModuleTrustSection};
use ferrotask_server::hooks::catalog::{Catalog as _, StoreCatalog};
use ferrotask_testkit::seed::TEMPLATE;
use ferrotask_tp::source::DefinitionSource;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use tempfile::TempDir;
use uuid::Uuid;

use crate::deploy_e2e::run;
use crate::hooks_e2e::binding;
use crate::hooks_module::uploaded;
use crate::hooks_module::{MODULE_ID, SIGNER, Signed, signed};
use crate::settings_e2e::{admitted, stores};

struct NoPlans;

impl DefinitionSource for NoPlans {
    fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
        None
    }
}

/// The keyring `[[keys.module_trust]]` resolves to when it trusts each
/// `(namespace, jwk)` of `entries`, each key written to a file in `dir`.
fn configured(dir: &TempDir, entries: &[(&str, &str)]) -> Keyring {
    let module_trust = entries
        .iter()
        .enumerate()
        .map(|(index, (namespace, jwk))| {
            let file: PathBuf = dir.path().join(format!("trusted-{index}.jwk.json"));
            std::fs::write(&file, jwk).unwrap();
            ModuleTrustSection {
                namespace: (*namespace).to_owned(),
                file,
            }
        })
        .collect();
    KeysSection {
        module_trust,
        ..KeysSection::default()
    }
    .resolve(Profile::Development)
    .unwrap()
    .module_trust
}

/// The codes of every refusal of `module` under `keyring`; none when it
/// loads.
fn refused(module: &Signed, keyring: &Keyring) -> Vec<LoadCode> {
    let artefacts = Artefacts::new([TEMPLATE.as_bytes().to_vec()]).unwrap();
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &NoPlans,
    };
    match ModuleSet::default().load(&module.text, &context) {
        Ok(_) => Vec::new(),
        Err(LoadFailure::Refused(error)) => error.refusals().iter().map(|r| r.code).collect(),
        Err(other) => panic!("unexpected failure: {other}"),
    }
}

// NOTE: CDS 3.0.0 draft master12, "Digests and signatures": a published module's signature verifies under a key trusted for its signer's namespace.
#[test]
fn a_published_module_loads_under_a_key_the_section_trusts_for_its_signer() {
    let dir = TempDir::new().unwrap();
    let module = signed(TEMPLATE.as_bytes(), |_| {});
    let keyring = configured(&dir, &[(SIGNER, &module.jwk)]);
    assert_eq!(Vec::<LoadCode>::new(), refused(&module, &keyring));
}

#[test]
fn a_published_module_under_another_key_is_refused_with_l_signature() {
    let dir = TempDir::new().unwrap();
    let module = signed(TEMPLATE.as_bytes(), |_| {});
    let other = signed(TEMPLATE.as_bytes(), |_| {});
    let keyring = configured(&dir, &[(SIGNER, &other.jwk)]);
    assert_eq!(vec![LoadCode::Signature], refused(&module, &keyring));
}

#[test]
fn a_key_the_section_trusts_for_another_namespace_does_not_verify() {
    let dir = TempDir::new().unwrap();
    let module = signed(TEMPLATE.as_bytes(), |_| {});
    let keyring = configured(&dir, &[("org.other", &module.jwk)]);
    assert_eq!(vec![LoadCode::Signature], refused(&module, &keyring));
}

#[test]
fn with_no_trusted_key_a_published_module_is_refused() {
    let dir = TempDir::new().unwrap();
    let module = signed(TEMPLATE.as_bytes(), |_| {});
    assert_eq!(
        vec![LoadCode::Signature],
        refused(&module, &configured(&dir, &[]))
    );
}

#[tokio::test]
async fn the_catalog_serves_a_deployed_published_module_only_under_a_trusted_key() {
    const CASE: &str = "the_catalog_serves_a_deployed_published_module_only_under_a_trusted_key";
    if !admitted(CASE) {
        return;
    }
    let stores = stores().await;
    let dir = TempDir::new().unwrap();
    let module = signed(TEMPLATE.as_bytes(), |_| {});
    let other = signed(TEMPLATE.as_bytes(), |_| {});
    let (artefact, _template) = uploaded(
        &stores,
        (&module.text, MODULE_ID),
        &module.keyring,
        TEMPLATE.as_bytes(),
    )
    .await;
    run(
        &stores.owner,
        format!(
            "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
             VALUES ('{}', 1, decode('{}', 'hex'), '{}', 'deployer', decode(repeat('ee', 32), 'hex'))",
            Uuid::new_v4(),
            hex::encode(artefact),
            binding().get()
        ),
    )
    .await;
    let serving = |keyring: Keyring| {
        let catalog = StoreCatalog::new(stores.application.clone(), keyring);
        async move { catalog.services().await.unwrap().len() }
    };
    assert_eq!(
        1,
        serving(configured(&dir, &[(SIGNER, &module.jwk)])).await,
        "the module's one hook is served under its trusted key"
    );
    assert_eq!(
        0,
        serving(configured(&dir, &[(SIGNER, &other.jwk)])).await,
        "a module whose signature no trusted key verifies serves no hook"
    );
}
