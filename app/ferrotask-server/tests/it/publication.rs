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

use std::path::PathBuf;

use aws_lc_rs::signature::{
    Ed25519KeyPair, KeyPair as _, ML_DSA_44_SIGNING, ML_DSA_65_SIGNING, ML_DSA_87_SIGNING,
    PqdsaKeyPair, PqdsaSigningAlgorithm,
};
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
use ferrotask_server::publication::{MadeKey, Publication, PublicationKey, SignError, sign};
use ferrotask_testkit::seed::TEMPLATE;
use ferrotask_tp::canonical::{DigestAlgorithm, artefact_bytes};
use pgp::types::Password;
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

// NOTE: PROC 2.0.0 draft, "Approval and publication": a published definition loads when its signature verifies under a trusted key.
#[tokio::test]
async fn a_work_plan_signed_with_an_openpgp_key_loads_as_published() {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    let (published, finding) = round_trip(&dir, &work_plan(), &key).await;
    assert!(finding.loaded(), "{finding}");
    assert_published(
        &work_plan(),
        &published,
        "definition_id",
        "org.example.content::openEHR-PROC-WORK_PLAN.ward_round.v1.0.0",
    );
    let form: Value = serde_json::from_str(&published).unwrap();
    assert_eq!("openpgp", form["authentication"]["signatures"][0]["format"]);
}

#[tokio::test]
async fn a_task_definition_signed_with_each_ml_dsa_jws_key_loads_as_published() {
    let parameters: [(&'static PqdsaSigningAlgorithm, &str); 3] = [
        (&ML_DSA_44_SIGNING, "ML-DSA-44"),
        (&ML_DSA_65_SIGNING, "ML-DSA-65"),
        (&ML_DSA_87_SIGNING, "ML-DSA-87"),
    ];
    for (parameters, alg) in parameters {
        let dir = TempDir::new().unwrap();
        let key = jws(&dir, parameters, alg);
        let (published, finding) = round_trip(&dir, &task_definition(), &key).await;
        assert!(finding.loaded(), "{alg}: {finding}");
        assert_published(
            &task_definition(),
            &published,
            "definition_id",
            "org.example.content::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.2.0",
        );
    }
}

// NOTE: CDS 3.0.0 draft master12, "Digests and signatures": a published module loads when one signature verifies under a trusted key.
#[tokio::test]
async fn a_decision_module_signed_with_either_format_loads_as_published() {
    let dir = TempDir::new().unwrap();
    for key in [openpgp(&dir), jws(&dir, &ML_DSA_65_SIGNING, "ML-DSA-65")] {
        let (published, finding) = round_trip(&dir, &module(), &key).await;
        assert!(
            matches!(&finding, Finding::Module { id } if id == "org.example.content::case_note_card.v1.0.0"),
            "{finding}"
        );
        assert_published(
            &module(),
            &published,
            "id",
            "org.example.content::case_note_card.v1.0.0",
        );
    }
}

// NOTE: PROC 2.0.0 draft, "Approval and publication": the digest covers the content, so a byte changed after signing refuses the load.
#[tokio::test]
async fn a_byte_changed_after_signing_refuses_the_load() {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    let (published, _) = round_trip(&dir, &work_plan(), &key).await;
    let changed = published.replacen("Ward round", "Ward rounds", 1);
    let mut server = Sets::new(&templates(), configured(&dir, &key.trust)).unwrap();
    assert!(!server.load(&changed).loaded(), "a changed plan is refused");
    let key = jws(&dir, &ML_DSA_65_SIGNING, "ML-DSA-65");
    let (published, _) = round_trip(&dir, &module(), &key).await;
    let changed = published.replacen("Seeded notes", "Seeded note", 1);
    let mut server = Sets::new(&templates(), configured(&dir, &key.trust)).unwrap();
    assert!(
        !server.load(&changed).loaded(),
        "a changed module is refused"
    );
}

#[tokio::test]
async fn another_key_than_the_trusted_one_refuses_the_load() {
    let dir = TempDir::new().unwrap();
    let signing = openpgp(&dir);
    let other = openpgp(&dir);
    let digest = digest(&work_plan());
    let published = sign(
        &mut sets(),
        &work_plan().to_string(),
        &signing.key,
        &publication(&digest),
    )
    .await
    .unwrap();
    let mut server = Sets::new(&templates(), configured(&dir, &other.trust)).unwrap();
    assert!(!server.load(&published).loaded());
}

/// Signs `artefact` with a fresh `OpenPGP` key under `publication` and
/// returns the refusal.
async fn refused(artefact: &Value, digest: &str, approver: &str) -> SignError {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    let mut publication = publication(digest);
    publication.approver = approver;
    sign(&mut sets(), &artefact.to_string(), &key.key, &publication)
        .await
        .unwrap_err()
}

#[tokio::test]
async fn an_input_in_development_is_refused() {
    let mut definition = task_definition();
    definition["definition_id"]["value"] =
        "org.example.content::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.2.0-beta.1".into();
    definition["description"] = description("development");
    let digest = digest(&definition);
    assert!(matches!(
        refused(&definition, &digest, APPROVER).await,
        SignError::NotReleaseCandidate(Some(state)) if state == "development"
    ));
}

#[tokio::test]
async fn an_input_already_published_is_refused() {
    let mut definition = task_definition();
    definition["definition_id"]["value"] =
        "org.example.content::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.2.0".into();
    definition["description"] = description("published");
    let error = refused(&definition, &"0".repeat(64), APPROVER).await;
    assert!(
        matches!(error, SignError::DefinitionRefused(_)),
        "a published input with no authentication does not load: {error}"
    );
}

#[tokio::test]
async fn an_input_with_no_lifecycle_state_is_refused() {
    let mut definition = task_definition();
    definition
        .as_object_mut()
        .unwrap()
        .remove("description")
        .unwrap();
    let digest = digest(&definition);
    assert!(matches!(
        refused(&definition, &digest, APPROVER).await,
        SignError::NotReleaseCandidate(None)
    ));
}

#[tokio::test]
async fn an_input_whose_digest_is_not_the_one_given_is_refused() {
    let given = "0".repeat(64);
    match refused(&work_plan(), &given, APPROVER).await {
        SignError::Digest {
            given: named,
            found,
        } => {
            assert_eq!(given, named);
            assert_eq!(digest(&work_plan()), found);
        }
        other => panic!("expected the digest refusal, got {other}"),
    }
}

// NOTE: docs/architecture.md section 10.2: the approver of a published artefact is no author its description names.
#[tokio::test]
async fn an_approver_the_description_names_as_author_is_refused() {
    let digest = digest(&work_plan());
    assert!(matches!(
        refused(&work_plan(), &digest, AUTHOR).await,
        SignError::ApproverIsAuthor
    ));
    let mut plan = work_plan();
    plan["description"]["other_contributors"] = json!(["Case contributor"]);
    let digest = self::digest(&plan);
    assert!(matches!(
        refused(&plan, &digest, "Case contributor").await,
        SignError::ApproverIsAuthor
    ));
}

#[tokio::test]
async fn an_empty_approver_is_refused() {
    let digest = digest(&work_plan());
    assert!(matches!(
        refused(&work_plan(), &digest, "").await,
        SignError::NoApprover
    ));
}

// NOTE: CDS 3.0.0 draft master03, `Inv_published_complete`: a published module carries at least one test case.
#[tokio::test]
async fn a_module_with_no_test_case_is_refused() {
    let mut module = module();
    module
        .as_object_mut()
        .unwrap()
        .remove("test_cases")
        .unwrap();
    let digest = digest(&module);
    assert!(matches!(
        refused(&module, &digest, APPROVER).await,
        SignError::NoTestCase
    ));
}

// NOTE: CDS 3.0.0 draft master03, "Approval and publication": a module's test cases SHALL pass before it is published.
#[tokio::test]
async fn a_module_with_a_failing_test_case_is_refused() {
    let mut module = module();
    module["test_cases"][0]["expected_status"] = "failed".into();
    let digest = digest(&module);
    match refused(&module, &digest, APPROVER).await {
        SignError::TestCasesFail(cases) => assert_eq!(vec!["no_notes".to_owned()], cases),
        other => panic!("expected the failing case, got {other}"),
    }
}

#[tokio::test]
async fn an_input_that_is_no_artefact_is_refused() {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    let at = publication("");
    assert!(matches!(
        sign(&mut sets(), "[]", &key.key, &at).await,
        Err(SignError::NoClass(Some(_)))
    ));
    assert!(matches!(
        sign(&mut sets(), r#"{"_type":"COMPOSITION"}"#, &key.key, &at).await,
        Err(SignError::UnknownClass(class)) if class == "COMPOSITION"
    ));
}

/// The text of `error` and every cause, with its `Debug` form.
fn rendered(error: &SignError) -> String {
    let mut text = format!("{error:?}");
    let mut cause: Option<&dyn std::error::Error> = Some(error);
    while let Some(error) = cause {
        text.push_str(&error.to_string());
        cause = error.source();
    }
    text
}

#[test]
fn a_key_file_that_does_not_read_is_refused() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("absent.asc");
    assert!(matches!(
        PublicationKey::openpgp(&missing, None),
        Err(SignError::KeyFile(_))
    ));
    assert!(matches!(
        PublicationKey::jws(&missing, KID.to_owned()),
        Err(SignError::KeyFile(_))
    ));
}

#[test]
fn a_key_file_holding_no_key_is_refused_without_its_content() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("garbage.key");
    let content = "case-key-material-7f3a9c";
    std::fs::write(&path, content).unwrap();
    let error = PublicationKey::openpgp(&path, None).unwrap_err();
    assert!(matches!(error, SignError::OpenPgpKey(_)), "{error}");
    assert!(!rendered(&error).contains(content), "{}", rendered(&error));
    let error = PublicationKey::jws(&path, KID.to_owned()).unwrap_err();
    assert!(matches!(error, SignError::JwsKey(_)), "{error}");
    assert!(!rendered(&error).contains(content));
}

#[test]
fn a_locked_key_with_another_password_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut generated = Key::generate(&["Case publication signer"]).unwrap();
    generated
        .lock(&Password::from("case-password-one"))
        .unwrap();
    let path = dir.path().join("locked.asc");
    std::fs::write(
        &path,
        encode(&[generated.signed().clone()], Encoding::Armored).unwrap(),
    )
    .unwrap();
    let password = dir.path().join("password");
    std::fs::write(&password, "case-password-two").unwrap();
    let error = PublicationKey::openpgp(&path, Some(&password)).unwrap_err();
    assert!(matches!(error, SignError::Locked(_)), "{error}");
    assert!(!rendered(&error).contains("case-password"));
    std::fs::write(&password, "case-password-one\n").unwrap();
    assert!(PublicationKey::openpgp(&path, Some(&password)).is_ok());
}

// NOTE: docs/architecture.md section 26.4: an artefact signature is ML-DSA, so a classical key is refused.
#[test]
fn a_classical_jws_key_is_refused() {
    let dir = TempDir::new().unwrap();
    let rng = aws_lc_rs::rand::SystemRandom::new();
    let der = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let path = dir.path().join("ed25519.pem");
    std::fs::write(&path, pem(der.as_ref())).unwrap();
    assert!(matches!(
        PublicationKey::jws(&path, KID.to_owned()),
        Err(SignError::NotMlDsa)
    ));
}

#[test]
fn the_key_debug_form_names_its_format_alone() {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    assert_eq!(
        "PublicationKey { format: \"openpgp\", .. }",
        format!("{:?}", key.key)
    );
}

#[test]
fn a_trust_file_that_is_no_key_stops_the_configuration() {
    let dir = TempDir::new().unwrap();
    let file: PathBuf = dir.path().join("trusted.key");
    std::fs::write(&file, "no key").unwrap();
    let resolved = KeysSection {
        artefact_trust: vec![ArtefactTrustSection {
            namespace: SIGNER.to_owned(),
            file,
        }],
        ..KeysSection::default()
    }
    .resolve(Profile::Development);
    assert!(resolved.is_err());
}

/// Runs `ferrotask artefact sign` with `args` and no configuration file.
fn run_sign(args: &[&std::ffi::OsStr]) -> std::process::Output {
    std::process::Command::new(crate::support::BINARY)
        .args(["artefact", "sign"])
        .args(args)
        .env_remove("RUST_LOG")
        .env_remove("FERROTASK_CONFIG")
        .output()
        .unwrap()
}

#[test]
fn the_command_writes_the_published_module_to_standard_output() {
    let dir = TempDir::new().unwrap();
    let generated = Key::generate(&["Case publication signer"]).unwrap();
    let key = dir.path().join("signer.asc");
    std::fs::write(
        &key,
        encode(&[generated.signed().clone()], Encoding::Armored).unwrap(),
    )
    .unwrap();
    let certificate = encode_all(&[generated.certificate().clone()], Encoding::Armored).unwrap();
    let input = dir.path().join("module.json");
    std::fs::write(&input, module().to_string()).unwrap();
    let opt = dir.path().join("seed.opt");
    std::fs::write(&opt, TEMPLATE).unwrap();
    let digest = digest(&module());
    let output = run_sign(&[
        "--format".as_ref(),
        "openpgp".as_ref(),
        "--key".as_ref(),
        key.as_os_str(),
        "--signer".as_ref(),
        SIGNER.as_ref(),
        "--approver".as_ref(),
        APPROVER.as_ref(),
        "--digest".as_ref(),
        digest.as_ref(),
        "--template".as_ref(),
        opt.as_os_str(),
        input.as_os_str(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(0), output.status.code(), "{stderr}");
    let published = String::from_utf8(output.stdout).unwrap();
    let trust = String::from_utf8(certificate).unwrap();
    let mut server = Sets::new(&templates(), configured(&dir, &trust)).unwrap();
    let finding = server.load(&published);
    assert!(finding.loaded(), "{finding}");
}

#[test]
fn the_command_refuses_another_digest_and_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let generated = Key::generate(&["Case publication signer"]).unwrap();
    let key = dir.path().join("signer.asc");
    std::fs::write(
        &key,
        encode(&[generated.signed().clone()], Encoding::Armored).unwrap(),
    )
    .unwrap();
    let input = dir.path().join("plan.json");
    std::fs::write(&input, work_plan().to_string()).unwrap();
    let given = "0".repeat(64);
    let output = run_sign(&[
        "--format".as_ref(),
        "openpgp".as_ref(),
        "--key".as_ref(),
        key.as_os_str(),
        "--signer".as_ref(),
        SIGNER.as_ref(),
        "--approver".as_ref(),
        APPROVER.as_ref(),
        "--digest".as_ref(),
        given.as_ref(),
        input.as_os_str(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(1), output.status.code(), "{stderr}");
    assert_eq!(String::new(), String::from_utf8(output.stdout).unwrap());
    assert!(stderr.contains("is not signed"), "{stderr}");
    assert!(!stderr.contains("BEGIN PGP"), "{stderr}");
}

#[test]
fn a_jws_key_with_no_key_id_is_a_usage_error() {
    let output = run_sign(&[
        "--format".as_ref(),
        "jws".as_ref(),
        "--key".as_ref(),
        "key.pem".as_ref(),
        "--signer".as_ref(),
        SIGNER.as_ref(),
        "--approver".as_ref(),
        APPROVER.as_ref(),
        "--digest".as_ref(),
        "00".as_ref(),
        "plan.json".as_ref(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(2), output.status.code(), "{stderr}");
    assert!(stderr.contains("--key-id"), "{stderr}");
}

/// A key `keys publication-key` makes in `format`, written to `dir`, read
/// back as `artefact sign` reads it.
fn made(dir: &TempDir, format: ferrotask_server::cli::SignatureFormat) -> CaseKey {
    let made = MadeKey::new(format, SIGNER).unwrap();
    let path = dir.path().join("made.key");
    std::fs::write(&path, made.secret()).unwrap();
    let key = match format {
        ferrotask_server::cli::SignatureFormat::Openpgp => {
            PublicationKey::openpgp(&path, None).unwrap()
        }
        ferrotask_server::cli::SignatureFormat::Jws => {
            PublicationKey::jws(&path, made.key_id().to_owned()).unwrap()
        }
    };
    CaseKey {
        key,
        trust: made.public().to_owned(),
    }
}

#[tokio::test]
async fn a_made_key_of_each_format_signs_an_artefact_its_public_file_verifies() {
    for format in [
        ferrotask_server::cli::SignatureFormat::Openpgp,
        ferrotask_server::cli::SignatureFormat::Jws,
    ] {
        let dir = TempDir::new().unwrap();
        let key = made(&dir, format);
        let (_, finding) = round_trip(&dir, &work_plan(), &key).await;
        assert!(finding.loaded(), "{format:?}: {finding}");
        let (_, finding) = round_trip(&dir, &module(), &key).await;
        assert!(finding.loaded(), "{format:?}: {finding}");
    }
}

#[test]
fn a_made_jws_key_is_named_by_its_thumbprint_in_its_public_key() {
    let made = MadeKey::new(ferrotask_server::cli::SignatureFormat::Jws, SIGNER).unwrap();
    let public: Value = serde_json::from_str(made.public()).unwrap();
    assert_eq!(made.key_id(), public["kid"]);
    assert_eq!("ML-DSA-65", public["alg"]);
    assert!(
        public.get("priv").is_none(),
        "the public file holds no private part"
    );
}

#[test]
fn the_made_key_debug_form_names_its_key_id_alone() {
    let made = MadeKey::new(ferrotask_server::cli::SignatureFormat::Openpgp, SIGNER).unwrap();
    let rendered = format!("{made:?}");
    assert!(rendered.contains(made.key_id()));
    assert!(!rendered.contains("BEGIN PGP"), "{rendered}");
}

/// Runs `ferrotask keys publication-key` with `args` and no configuration.
fn run_make(args: &[&std::ffi::OsStr]) -> std::process::Output {
    std::process::Command::new(crate::support::BINARY)
        .args(["keys", "publication-key"])
        .args(args)
        .env_remove("RUST_LOG")
        .env_remove("FERROTASK_CONFIG")
        .output()
        .unwrap()
}

#[test]
fn the_key_command_writes_two_new_files_and_prints_no_key_text() {
    let dir = TempDir::new().unwrap();
    let secret = dir.path().join("signer.pem");
    let public = dir.path().join("signer.jwk.json");
    let args = [
        "--format".as_ref(),
        "jws".as_ref(),
        "--signer".as_ref(),
        SIGNER.as_ref(),
        "--secret".as_ref(),
        secret.as_os_str(),
        "--public".as_ref(),
        public.as_os_str(),
    ];
    let output = run_make(&args);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(0), output.status.code(), "{stderr}");
    let jwk: Value = serde_json::from_str(&std::fs::read_to_string(&public).unwrap()).unwrap();
    let kid = jwk["kid"].as_str().unwrap();
    assert_eq!(format!("ferrotask: key id {kid}\n"), stdout);
    assert!(PublicationKey::jws(&secret, kid.to_owned()).is_ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&secret).unwrap().permissions().mode();
        assert_eq!(0o600, mode & 0o777, "the secret file is its owner's alone");
    }
    let again = run_make(&args);
    let stderr = String::from_utf8(again.stderr).unwrap();
    assert_eq!(
        Some(1),
        again.status.code(),
        "an existing file is refused: {stderr}"
    );
    assert!(!stderr.contains("PRIVATE KEY"), "{stderr}");
}
