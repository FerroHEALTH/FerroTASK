// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact sign`: a release candidate work plan, task
//! definition and decision module signed as its published version, with an
//! ML-DSA-65+Ed25519 `OpenPGP` key and with an ML-DSA JWS key, loads as
//! `published` under the keyring `[[keys.artefact_trust]]` resolves to
//! (PROC 2.0.0 draft, "Approval and publication"; CDS 3.0.0 draft master12,
//! "Digests and signatures"). Every refusal is its own case. Every key is
//! generated when the case runs.

#![expect(
    clippy::disallowed_types,
    reason = "the suite builds and reads artefacts on their JSON form"
)]

mod command;
mod keys;
mod made;
mod signing;

use std::path::PathBuf;

use aws_lc_rs::signature::{KeyPair as _, PqdsaKeyPair, PqdsaSigningAlgorithm};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ferrohealth_openpgp_pq::certificate::encode_all;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::Keyring;
use ferrotask_server::artefact::{Finding, Sets, Templates};
use ferrotask_server::config::Profile;
use ferrotask_server::config::keys::{ArtefactTrustSection, KeysSection};
use ferrotask_server::publication::{Publication, PublicationKey, sign};
use ferrotask_testkit::seed::TEMPLATE;
use ferrotask_tp::canonical::{DigestAlgorithm, artefact_bytes};
use serde_json::{Value, json};
use tempfile::TempDir;

/// The namespace the case signer publishes under.
const SIGNER: &str = "org.example.content";

/// The approver the cases name, no author of any fixture.
const APPROVER: &str = "Case content approver";

/// The author every fixture names.
const AUTHOR: &str = "Case content author";

/// The JWS `kid` of the JWS keys.
const KID: &str = "case-publication-key";

/// The `description` of a fixture in `state`.
fn description(state: &str) -> Value {
    json!({
        "_type": "RESOURCE_DESCRIPTION",
        "original_author": {"name": AUTHOR},
        "lifecycle_state": state,
        "details": [{
            "_type": "RESOURCE_DESCRIPTION_ITEM",
            "language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
            "purpose": "Synthetic case content."
        }]
    })
}

/// A release candidate work plan of two performable tasks.
fn work_plan() -> Value {
    let task = |id: &str| {
        json!({
            "_type": "PERFORMABLE_TASK", "id": id, "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": id}, "required": true
        })
    };
    json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.content::openEHR-PROC-WORK_PLAN.ward_round.v1.0.0-rc.1"},
        "name": {"_type": "DV_TEXT", "value": "Ward round"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "description": description("release_candidate"),
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "parallel", "join": "all",
                "members": [task("t1"), task("t2")]
            }
        }]
    })
}

/// A release candidate task definition.
fn task_definition() -> Value {
    json!({
        "_type": "TASK_DEFINITION",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.content::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.2.0-rc.3"},
        "archetype_node_id": "id1",
        "name": {"_type": "DV_TEXT", "value": "Take blood cultures"},
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "description": description("release_candidate"),
        "task_kind": "PERFORMABLE_TASK"
    })
}

/// The testkit's decision module as a release candidate, with its one
/// passing test case.
fn module() -> Value {
    let mut module = ferrotask_testkit::module::note_card(TEMPLATE.as_bytes());
    module["id"]["value"] = "org.example.content::case_note_card.v1.0.0-rc.1".into();
    module["description"] = description("release_candidate");
    module
}

/// The testkit's OPT, keyed by its template id.
fn templates() -> Templates {
    Templates::new(vec![("seed.opt".to_owned(), TEMPLATE.to_owned())]).unwrap()
}

/// Empty sets over the testkit's OPT, trusting no key.
fn sets() -> Sets {
    Sets::new(&templates(), Keyring::default()).unwrap()
}

/// The SHA-256 digest of `artefact`'s canonical form, as the server stores
/// it: a definition's as the reader writes it back, a module's as the
/// module loader keeps it.
fn digest(artefact: &Value) -> String {
    let text = artefact.to_string();
    if artefact["_type"] == "DECISION_MODULE" {
        let artefacts = Artefacts::new([TEMPLATE.as_bytes().to_vec()]).unwrap();
        let definitions = ferrotask_tp::library::Library::default();
        let context = LoadContext {
            keyring: &Keyring::default(),
            artefacts: &artefacts,
            definitions: &definitions,
        };
        let loaded = ModuleSet::default().load(&text, &context).unwrap();
        return hex::encode(loaded.content_hash());
    }
    let definition = ferrotask_tp::read::read(text.as_bytes()).unwrap();
    DigestAlgorithm::Sha256
        .hex(&artefact_bytes(&serde_json::to_value(definition).unwrap()).unwrap())
}

/// The case's publication of content whose digest is `digest`.
fn publication(digest: &str) -> Publication<'_> {
    Publication {
        signer: SIGNER,
        approver: APPROVER,
        digest,
        at: "2026-12-16T09:30:00Z".parse().unwrap(),
    }
}

/// A key of each format, with the trusted key file `[[keys.artefact_trust]]`
/// names for it.
struct CaseKey {
    key: PublicationKey,
    trust: String,
}

/// A fresh ML-DSA-65+Ed25519 `OpenPGP` key and its certificate.
fn openpgp(dir: &TempDir) -> CaseKey {
    let generated = Key::generate(&["Case publication signer"]).unwrap();
    let path = dir.path().join("signer.asc");
    std::fs::write(
        &path,
        encode(&[generated.signed().clone()], Encoding::Armored).unwrap(),
    )
    .unwrap();
    let certificate = encode_all(&[generated.certificate().clone()], Encoding::Armored).unwrap();
    CaseKey {
        key: PublicationKey::openpgp(&path, None).unwrap(),
        trust: String::from_utf8(certificate).unwrap(),
    }
}

/// `der` as a PKCS#8 PEM document.
fn pem(der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect();
    format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        lines.join("\n")
    )
}

/// A fresh ML-DSA key of `parameters`, named `alg`, in PKCS#8 PEM and its
/// public `AKP` JSON Web Key.
fn jws(dir: &TempDir, parameters: &'static PqdsaSigningAlgorithm, alg: &str) -> CaseKey {
    let pair = PqdsaKeyPair::generate(parameters).unwrap();
    let path = dir.path().join(format!("{alg}.pem"));
    std::fs::write(&path, pem(pair.to_pkcs8v1().unwrap().as_ref())).unwrap();
    let trust = json!({
        "kty": "AKP",
        "alg": alg,
        "kid": KID,
        "pub": URL_SAFE_NO_PAD.encode(pair.public_key().as_ref())
    })
    .to_string();
    CaseKey {
        key: PublicationKey::jws(&path, KID.to_owned()).unwrap(),
        trust,
    }
}

/// The keyring `[[keys.artefact_trust]]` resolves to when it trusts `trust`
/// for [`SIGNER`].
fn configured(dir: &TempDir, trust: &str) -> Keyring {
    let file: PathBuf = dir.path().join("trusted.key");
    std::fs::write(&file, trust).unwrap();
    KeysSection {
        artefact_trust: vec![ArtefactTrustSection {
            namespace: SIGNER.to_owned(),
            file,
        }],
        ..KeysSection::default()
    }
    .resolve(Profile::Development)
    .unwrap()
    .artefact_trust
}

/// Signs `artefact` with `key` and loads the result in fresh sets under the
/// keyring the configuration trusts `key` in, returning the published text
/// and its finding.
async fn round_trip(dir: &TempDir, artefact: &Value, key: &CaseKey) -> (String, Finding) {
    let digest = digest(artefact);
    let published = sign(
        &mut sets(),
        &artefact.to_string(),
        &key.key,
        &publication(&digest),
    )
    .await
    .unwrap();
    let mut server = Sets::new(&templates(), configured(dir, &key.trust)).unwrap();
    let finding = server.load(&published);
    (published, finding)
}

/// Asserts `published` is the published form of `artefact`: the identifier
/// with no modifier, the state `published`, and an authentication whose
/// digest is that of its canonical form, approved by [`APPROVER`].
fn assert_published(artefact: &Value, published: &str, id_member: &str, released: &str) {
    let form: Value = serde_json::from_str(published).unwrap();
    assert_eq!(
        released, form[id_member]["value"],
        "the published identifier"
    );
    assert_eq!("published", form["description"]["lifecycle_state"]);
    let canonical = artefact_bytes(&form).unwrap();
    let authentication = &form["authentication"];
    assert_eq!(
        DigestAlgorithm::Sha256.hex(&canonical),
        authentication["digest"]["value"],
        "the digest is the loader's digest of the published form"
    );
    assert_ne!(
        digest(artefact),
        authentication["digest"]["value"],
        "the published form's digest is not the release candidate's"
    );
    assert_eq!(
        authentication["digest"],
        authentication["approvals"][0]["digest"]
    );
    assert_eq!(APPROVER, authentication["approvals"][0]["approver"]);
    assert_eq!(SIGNER, authentication["signatures"][0]["signer"]);
}
