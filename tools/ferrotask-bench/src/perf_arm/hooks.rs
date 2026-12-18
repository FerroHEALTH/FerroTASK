// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS Service the arm serves to the plan's hook call (CDS Hooks
//! 2.0.1): the testkit's notes module, signed under a key made for the arm,
//! uploaded, approved and deployed for `patient-view`; the CDS client whose
//! key the arm makes and whose key set its token endpoint serves; and the
//! client's user mapped to a CDR subject by two administrators.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ferrohealth_smart::client::assertion::{AssertionKey, jwk_set};
use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::ModuleSet;
use ferrotask_engine::cdr::{CdrPort as _, Template, TemplateId};
use ferrotask_engine::governance::Deployment;
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_server::deploy::{Definition, Deployer};
use ferrotask_server::journal::Lane;
use ferrotask_server::settings::rights::Person;
use ferrotask_server::user_mapping::UserMappings;
use ferrotask_store::store::Store;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_testkit::module::{MODULE_ID, SIGNER, note_card};
use ferrotask_testkit::seed::TEMPLATE_ID;
use ferrotask_testkit::signer::Signer;
use ferrotask_tp::canonical::DigestAlgorithm;
use ferrotask_tp::source::DefinitionSource;
use openehr_its::rest::client::{Credentials, RetryPolicy};
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use super::ArmError;

/// The CDS client's `iss`, the plan's `client_assertion.client_id`.
pub(super) const CLIENT: &str = "https://perf-epd.example";

/// The `kid` of the CDS client's key, the plan's `client_assertion.kid`.
const KID: &str = "perf-epd-1";

/// The user the plan's hook call names, `context.userId`.
const USER: &str = "Practitioner/perf-1";

/// The CDR subject the user is mapped to.
const CLINICIAN: &str = "perf-clinician";

/// The deployment binding the module to `patient-view` as the service
/// `notes`, the plan's `/cds-services/notes` (the governance profile,
/// `DEPLOYMENT`).
const DEPLOYMENT: &str = r#"{
    "_type": "DEPLOYMENT",
    "definition": "org.ferrotask::e2e_note_card.v1.0.0",
    "data_category": {"terminology_id": "local", "code_string": "notes"},
    "triggers": [{"_type": "TRIGGER_BINDING", "kind": "cds_hook", "hook": "patient-view", "service_id": "notes"}]
}"#;

/// The action class of each output and action of the module, as its
/// approval records them.
const ACTION_CLASSES: &str =
    r#"{"note_count":"observation_note","follow_up_note":"observation_note"}"#;

fn refused(error: impl std::error::Error + Send + Sync + 'static) -> ArmError {
    ArmError::Hooks(Box::new(error))
}

/// No Task Planning definition: the module activates no plan.
struct NoPlans;

impl DefinitionSource for NoPlans {
    fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
        None
    }
}

/// Writes the CDS client's ML-DSA-65 key to `cds-client.pem` in `dir`, the
/// plan's `client_assertion.key_file`, and returns its JWK Set.
pub(super) fn client(dir: &Path) -> Result<String, ArmError> {
    let pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
        .map_err(refused)?
        .serialize_pem();
    let key =
        AssertionKey::from_pem(pem.as_bytes(), None, Some(KID.to_owned())).map_err(refused)?;
    std::fs::write(dir.join("cds-client.pem"), pem)?;
    Ok(jwk_set(&[&key]).to_string())
}

/// Uploads the notes module, pinned to the template `reference` serves and
/// signed under a key the arm makes, approves and deploys it, which
/// registers its stored queries on `reference`, and writes the key the
/// server trusts it by to `artefact-trust.json` in `dir`.
pub(super) async fn deploy(
    dir: &Path,
    (application, owner, lane): (&Store, &Store, &Arc<Lane>),
    reference: &str,
) -> Result<(), ArmError> {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).map_err(refused)?)
        .with_timeout(Duration::from_secs(30))
        .with_retry(RetryPolicy::default());
    let url = url::Url::parse(reference).map_err(refused)?;
    let cdr = ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unauthenticated"),
    )
    .map_err(refused)?;
    let served = match cdr
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
        .map_err(refused)?
    {
        Template::Adl14(xml) => xml.into_bytes(),
        Template::Adl2(_) => {
            return Err(ArmError::Hooks(
                "the CDR serves the seed's template as ADL2".into(),
            ));
        }
    };
    let signer = Signer::new(SIGNER).map_err(refused)?;
    let mut module = note_card(&served);
    signer.publish(&mut module).map_err(refused)?;
    std::fs::write(dir.join("artefact-trust.json"), signer.jwk())?;
    let keyring = signer.keyring();
    let artefacts = Artefacts::new([served.clone()]).map_err(refused)?;
    let loaded = ModuleSet::default()
        .load(
            &module.to_string(),
            &LoadContext {
                keyring: &keyring,
                artefacts: &artefacts,
                definitions: &NoPlans,
            },
        )
        .map_err(|failure| ArmError::Hooks(format!("{failure:?}").into()))?;
    let (major, minor, patch) = loaded.id().version.release;
    let mut tx = application.pool().begin().await?;
    let hash = upload(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Upload {
            kind: ArtefactKind::Cds,
            declared_id: MODULE_ID,
            version_label: &format!("{major}.{minor}.{patch}"),
            canonical: loaded.canonical(),
            authentication: loaded.authentication(),
            authors: &["perf-author".to_owned()],
            uploader: "perf-uploader",
            dependencies: &[],
            templates: &[UploadedTemplate {
                template_id: TEMPLATE_ID,
                format: TemplateFormat::Adl14,
                content: &served,
            }],
        },
    )
    .await
    .map_err(refused)?;
    tx.commit().await?;
    let template = hex::decode(DigestAlgorithm::Sha256.hex(&served)).map_err(refused)?;
    // NOTE: no specification governs this: our own design; the arm records the approval an approver's route would write.
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
         VALUES ($1, 'approved', 'perf-approver', 'clinical-approver', 'perf', 'perf-risk', $2::jsonb, decode(repeat('ee', 32), 'hex'), ARRAY[$3::bytea])",
    )
    .bind(hash.as_slice())
    .bind(ACTION_CLASSES)
    .bind(template)
    .execute(owner.pool())
    .await?;
    let deployment: Deployment = serde_json::from_str(DEPLOYMENT)?;
    Deployer::new(application.clone(), Arc::clone(lane))
        .deploy_definition(
            &cdr,
            &keyring,
            &Definition {
                deployment: &deployment,
                existing: None,
                set_by: "perf-deployer",
            },
        )
        .await
        .map_err(refused)?;
    Ok(())
}

/// Maps the plan's user of [`CLIENT`] to a CDR subject, proposed and
/// approved by two administrators.
pub(super) async fn map(application: &Store, lane: &Arc<Lane>) -> Result<(), ArmError> {
    let mappings = UserMappings::new(application.clone(), Arc::clone(lane), None);
    let admin = |subject: &str| Person::new(subject, [Role::Administrator]);
    let proposed = mappings
        .propose(&admin("perf-admin-a"), None, CLIENT, USER, CLINICIAN)
        .await
        .map_err(refused)?;
    mappings
        .approve(&admin("perf-admin-b"), proposed.mapping_id)
        .await
        .map_err(refused)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use ferrotask_engine::governance::Deployment;
    use ferrotask_testkit::module::MODULE_ID;

    use super::DEPLOYMENT;

    #[test]
    fn the_deployment_binds_the_testkits_module() {
        let deployment: Deployment = serde_json::from_str(DEPLOYMENT).unwrap();
        assert_eq!(MODULE_ID, deployment.definition);
    }

    #[test]
    fn the_client_key_is_written_and_published_under_its_kid() {
        let dir = std::env::temp_dir().join(format!("perf-arm-hooks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let set = super::client(&dir).unwrap();
        assert!(dir.join("cds-client.pem").exists());
        assert!(set.contains(r#""kid":"perf-epd-1""#), "{set}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
