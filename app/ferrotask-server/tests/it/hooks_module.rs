// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision module the CDS Hooks suites deploy: the testkit's module
//! over the end-to-end seed's notes, signed with an ML-DSA-65 detached JWS
//! (CDS 3.0.0 draft master12, "Digests and signatures"). [`uploaded`]
//! stores a module as the upload route stores it.

#![expect(
    clippy::disallowed_types,
    reason = "the suite builds the module on its JSON form"
)]

use aws_lc_rs::signature::{KeyPair as _, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::{Keyring, MlDsa, TrustedKey};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_testkit::module::{SIGNER, note_card, term};
use ferrotask_testkit::seed::{NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE_ID};
use ferrotask_tp::canonical::{DigestAlgorithm, artefact_bytes};
use ferrotask_tp::source::DefinitionSource;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde_json::{Value, json};

use crate::deploy_e2e::run_sql;
use crate::settings_e2e::Stores;

/// The key id of the module's signature.
const KID: &str = "e2e-content-1";

/// The complete identifier of the A2b variant of the module.
pub(crate) const SCORE_MODULE_ID: &str = "org.ferrotask::e2e_note_score.v1.0.0";

/// The variant's A2b `score` output, committed as the seed's note.
pub(crate) const SCORE_OUTPUT: &str = "note_summary";

/// The text the variant's `score` output writes.
pub(crate) const SCORE_TEXT: &str = "notes held";

/// Makes `module` the A2b variant: a ceiling of `unattended_derived` and a
/// `score` output written as the text of a new note (CDS 3.0.0 draft
/// master03, master09).
pub(crate) fn a2b(module: &mut Value) {
    module["id"]["value"] = SCORE_MODULE_ID.into();
    module["automation_ceiling"] = "unattended_derived".into();
    module["outputs"].as_array_mut().unwrap().push(json!({
        "_type": "OUTPUT_DEFINITION",
        "name": SCORE_OUTPUT,
        "type": "String",
        "expression": format!("{SCORE_TEXT:?}"),
        "action_class": "score",
        "rm_class": "EVALUATION",
        "target_template_id": TEMPLATE_ID,
        "target_path": format!("/content[{NOTE_ARCHETYPE}]{NOTE_TEXT_PATH}")
    }));
    module["terminology"]["term_definitions"][0]["terms"]
        .as_array_mut()
        .unwrap()
        .push(term(SCORE_OUTPUT, "Note summary"));
}

/// A published module and the keyring that trusts its signature.
pub(crate) struct Signed {
    /// The module's JSON text.
    pub(crate) text: String,
    /// The keys that verify its signature.
    pub(crate) keyring: Keyring,
    /// The signing key's public half as the JSON Web Key of key type `AKP`
    /// a `[[keys.artefact_trust]]` file holds (RFC 9964).
    pub(crate) jwk: String,
}

/// Returns the module pinned to `served`, signed with a fresh ML-DSA-65
/// key, and the keyring that trusts that key for [`SIGNER`].
pub(crate) fn signed(served: &[u8], change: impl FnOnce(&mut Value)) -> Signed {
    let mut module = note_card(served);
    change(&mut module);
    let canonical = artefact_bytes(&module).unwrap();
    let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
    let header = URL_SAFE_NO_PAD.encode(format!(
        r#"{{"alg":"ML-DSA-65","kid":"{KID}","b64":false,"crit":["b64"]}}"#
    ));
    let mut input = header.as_bytes().to_vec();
    input.push(b'.');
    input.extend_from_slice(&canonical);
    let mut raw = vec![0; ML_DSA_65_SIGNING.signature_len()];
    let length = pair.sign(&input, &mut raw).unwrap();
    raw.truncate(length);
    let digest = json!({"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": DigestAlgorithm::Sha256.hex(&canonical)});
    module["authentication"] = json!({
        "_type": "ARTEFACT_AUTHENTICATION",
        "digest": digest,
        "approvals": [{
            "_type": "ARTEFACT_APPROVAL",
            "approver": "FerroTASK test content board",
            "approved": {"_type": "Iso8601_date_time", "value": "2026-12-01T09:00:00Z"},
            "digest": digest
        }],
        "signatures": [{
            "_type": "ARTEFACT_SIGNATURE",
            "format": "jws",
            "signer": SIGNER,
            "key_id": KID,
            "created": {"_type": "Iso8601_date_time", "value": "2026-12-01T10:00:00Z"},
            "value": format!("{header}..{}", URL_SAFE_NO_PAD.encode(&raw))
        }]
    });
    let keyring = Keyring::default().with_key(
        SIGNER,
        TrustedKey::Jws {
            kid: KID.to_owned(),
            algorithm: MlDsa::MlDsa65,
            public: pair.public_key().as_ref().to_vec(),
        },
    );
    let jwk = json!({
        "kty": "AKP",
        "alg": "ML-DSA-65",
        "kid": KID,
        "pub": URL_SAFE_NO_PAD.encode(pair.public_key().as_ref())
    })
    .to_string();
    Signed {
        text: module.to_string(),
        keyring,
        jwk,
    }
}

/// No Task Planning definition: the module activates no plan.
pub(crate) struct NoPlans;

impl DefinitionSource for NoPlans {
    fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
        None
    }
}

/// Stores the module `text` with the OPT `template` it compiled against as
/// the upload route stores it, approved, and returns its content hash and
/// the template's.
pub(crate) async fn uploaded(
    stores: &Stores,
    (text, declared_id): (&str, &str),
    keyring: &Keyring,
    template: &[u8],
) -> ([u8; 32], [u8; 32]) {
    let artefacts = Artefacts::new([template.to_vec()]).unwrap();
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &NoPlans,
    };
    let module = ModuleSet::default().load(text, &context).unwrap();
    assert_eq!(declared_id, module.module().id.value);
    let (major, minor, patch) = module.id().version.release;
    let lane = stores.lane(&stores.application);
    let mut tx = stores.application.pool().begin().await.unwrap();
    let hash = upload(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Upload {
            kind: ArtefactKind::Cds,
            declared_id,
            version_label: &format!("{major}.{minor}.{patch}"),
            canonical: module.canonical(),
            authentication: module.authentication(),
            authors: &["author".to_owned()],
            uploader: "uploader",
            dependencies: &[],
            templates: &[UploadedTemplate {
                template_id: TEMPLATE_ID,
                format: TemplateFormat::Adl14,
                content: template,
            }],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(module.content_hash(), hash);
    let template_hash: [u8; 32] = hex::decode(DigestAlgorithm::Sha256.hex(template))
        .unwrap()
        .try_into()
        .unwrap();
    let (artefact, opt) = (hex::encode(hash), hex::encode(template_hash));
    let parsed: Value = serde_json::from_str(text).unwrap();
    let classes: serde_json::Map<String, Value> = ["outputs", "actions"]
        .into_iter()
        .flat_map(|list| parsed[list].as_array().cloned().unwrap_or_default())
        .map(|item| {
            (
                item["name"].as_str().unwrap().to_owned(),
                item["action_class"].clone(),
            )
        })
        .collect();
    let classes = Value::Object(classes).to_string().replace('\'', "''");
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{artefact}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{classes}', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{opt}', 'hex')])"
        ),
    )
    .await;
    (hash, template_hash)
}

#[cfg(test)]
mod tests {
    use ferrotask_cds::artefact::Artefacts;
    use ferrotask_cds::load::LoadContext;
    use ferrotask_cds::set::ModuleSet;
    use ferrotask_testkit::seed::TEMPLATE;
    use ferrotask_tp::source::DefinitionSource;
    use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

    use super::signed;

    struct NoPlans;

    impl DefinitionSource for NoPlans {
        fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
            None
        }
    }

    #[test]
    fn the_a2b_variant_loads_under_its_signature() {
        let module = signed(TEMPLATE.as_bytes(), super::a2b);
        let artefacts = Artefacts::new([TEMPLATE.as_bytes().to_vec()]).unwrap();
        let context = LoadContext {
            keyring: &module.keyring,
            artefacts: &artefacts,
            definitions: &NoPlans,
        };
        if let Err(failure) = ModuleSet::default().load(&module.text, &context) {
            panic!("{failure:?}");
        }
    }

    #[test]
    fn the_suites_module_loads_under_its_signature() {
        let module = signed(TEMPLATE.as_bytes(), |_| {});
        let artefacts = Artefacts::new([TEMPLATE.as_bytes().to_vec()]).unwrap();
        let context = LoadContext {
            keyring: &module.keyring,
            artefacts: &artefacts,
            definitions: &NoPlans,
        };
        if let Err(failure) = ModuleSet::default().load(&module.text, &context) {
            panic!("{failure:?}");
        }
    }
}
