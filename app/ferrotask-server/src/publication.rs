// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact sign`: a signer turns a `release_candidate` work
//! plan, task definition or decision module into its `published` version
//! (`docs/architecture.md` section 12).
//!
//! The input loads through the same loaders the server runs. Its canonical
//! digest must be the one the console showed, the approver must be no author
//! its `description` names (section 10.2), and a module's test cases must
//! exist and pass (CDS 3.0.0 draft master03, "Approval and publication",
//! `Inv_published_complete`). The published form takes the identifier with
//! no version modifier and the state `published` (PROC 2.0.0 draft,
//! "Versioning"), and its `authentication` carries the digest of that form,
//! one signature over its canonical bytes and the approval of that digest
//! (PROC 2.0.0 draft, "Approval and publication"; CDS master12, "Digests and
//! signatures"). The result is loaded once more under the signing key before
//! it is written, so what is written loads as `published`. Where the
//! signature is made is FerroTASK's own design.

use std::fmt;
use std::path::Path;

use aws_lc_rs::signature::{ML_DSA_65_SIGNING, PqdsaKeyPair};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ferrohealth_openpgp_pq::certificate::encode_all;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::{Key, Signer};
use ferrohealth_openpgp_pq::mode::Mode;
use ferrohealth_secret::file::read_secret_file;
use ferrohealth_secret::secret::Secret;
use ferrohealth_smart::jws::key::{PrivateKey, SigningKey};
use ferrotask_cds::evaluate::Engine;
use ferrotask_cds::set::LoadFailure;
use ferrotask_cds::trust::{JwkError, TrustedKey};
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_tp::canonical::{DigestAlgorithm, NotCanonicalisable, artefact_bytes};
use ferrotask_tp::id::IdError;
use ferrotask_tp::library::LoadError;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_base::v1_3::resource::resource_description::ResourceDescription;
use openehr_cds::draft::cds_3_0::module::artefact_approval::ArtefactApproval;
use openehr_cds::draft::cds_3_0::module::artefact_authentication::ArtefactAuthentication;
use openehr_cds::draft::cds_3_0::module::artefact_signature::ArtefactSignature;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_cds::draft::cds_3_0::module::signature_format::SignatureFormat;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use pgp::types::Password;
use zeroize::Zeroizing;

use crate::artefact::{Head, Sets};

/// Why `artefact sign` refuses or fails. No variant carries key material,
/// a password or a signature.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SignError {
    /// The key file or the password file does not read.
    #[error("the key file or its password file does not read")]
    KeyFile(#[source] ferrohealth_secret::file::SecretError),
    /// The key file holds no one RFC 9980 ML-DSA-65+Ed25519 secret key.
    #[error("the key file holds no one ML-DSA-65+Ed25519 OpenPGP secret key")]
    OpenPgpKey(#[source] Box<ferrohealth_openpgp_pq::error::Error>),
    /// The password does not unlock the key.
    #[error("the password does not unlock the key")]
    Locked(#[source] Box<ferrohealth_openpgp_pq::error::Error>),
    /// The key file holds no private key in PKCS#8 PEM.
    #[error("the key file holds no private key in PEM form")]
    JwsKey(#[source] ferrohealth_smart::jws::key::KeyError),
    /// The private key is no ML-DSA key.
    #[error("the private key is no ML-DSA key")]
    NotMlDsa,
    /// The key's public half does not read as a trusted key.
    #[error("the key's public half is no ML-DSA JSON Web Key")]
    PublicKey(#[source] JwkError),
    /// The input is no JSON object with a `_type`.
    #[error("the input is no JSON object with a `_type`")]
    NoClass(#[source] Option<serde_json::Error>),
    /// The input's `_type` names no artefact class.
    #[error("`_type` {0:?} is no WORK_PLAN, TASK_DEFINITION or DECISION_MODULE")]
    UnknownClass(String),
    /// The Task Planning definition does not load.
    #[error("the definition does not load")]
    DefinitionRefused(#[source] LoadError),
    /// The decision module does not load.
    #[error("the decision module does not load")]
    ModuleRefused(#[source] LoadFailure),
    /// The input is in another lifecycle state than `release_candidate`.
    #[error("the input is {}, not release_candidate", .0.as_deref().unwrap_or("in no lifecycle state"))]
    NotReleaseCandidate(Option<String>),
    /// The identifier does not read, or carries no `rc` modifier.
    #[error("the identifier carries no release candidate's version")]
    Identifier(#[source] Option<IdError>),
    /// The input's canonical digest is not the digest given.
    #[error("the input's SHA-256 digest is {found}, not the {given} given")]
    Digest {
        /// The digest `--digest` gives.
        given: String,
        /// The digest of the input's canonical form.
        found: String,
    },
    /// No approver is named.
    #[error("no approver is named")]
    NoApprover,
    /// The approver is an author the `description` names.
    #[error("the approver is an author the artefact's description names")]
    ApproverIsAuthor,
    /// The decision module carries no test case.
    #[error("the decision module carries no test case")]
    NoTestCase,
    /// Test cases of the decision module fail.
    #[error("the test cases {} fail", .0.join(", "))]
    TestCasesFail(Vec<String>),
    /// The form does not canonicalise.
    #[error("the published form does not canonicalise")]
    Canonical(#[source] NotCanonicalisable),
    /// The form does not write as JSON.
    #[error("the published form does not write as JSON")]
    Json(#[source] serde_json::Error),
    /// The signer fails.
    #[error("the signature could not be made")]
    Signing(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The published definition does not load under the signing key.
    #[error("the published definition does not load under the signing key")]
    PublishedDefinitionRefused(#[source] LoadError),
    /// The published module does not load under the signing key.
    #[error("the published module does not load under the signing key")]
    PublishedModuleRefused(#[source] LoadFailure),
    /// A new key could not be made or written.
    #[error("the publication key could not be made")]
    KeyGeneration(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// The signer's private key, unlocked; `Debug` shows its format alone.
pub enum PublicationKey {
    /// An RFC 9980 ML-DSA-65+Ed25519 `OpenPGP` key, signing `openpgp`.
    OpenPgp(Box<Signer>),
    /// An ML-DSA key signing `jws` under the `kid` the trusted key names.
    Jws {
        /// The key.
        key: SigningKey,
        /// The JWS `kid`.
        kid: String,
    },
}

impl fmt::Debug for PublicationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let format = match self {
            Self::OpenPgp(_) => "openpgp",
            Self::Jws { .. } => "jws",
        };
        f.debug_struct("PublicationKey")
            .field("format", &format)
            .finish_non_exhaustive()
    }
}

impl PublicationKey {
    /// Reads and unlocks the ASCII-armored ML-DSA-65+Ed25519 key at `path`,
    /// with the password `password_file` holds when it is locked.
    ///
    /// # Errors
    ///
    /// Returns [`SignError::KeyFile`] for a file that does not read,
    /// [`SignError::OpenPgpKey`] for one that holds no such key and
    /// [`SignError::Locked`] when the password does not unlock it.
    pub fn openpgp(path: &Path, password_file: Option<&Path>) -> Result<Self, SignError> {
        let armored = Secret::from(read_secret_file("--key", path).map_err(SignError::KeyFile)?);
        let key = Key::read(armored.expose().as_bytes())
            .map_err(|source| SignError::OpenPgpKey(Box::new(source)))?;
        let password = match password_file {
            Some(file) => Password::from(
                Secret::from(
                    read_secret_file("--password-file", file).map_err(SignError::KeyFile)?,
                )
                .expose(),
            ),
            None => Password::empty(),
        };
        let signer = key
            .unlock(&password)
            .map_err(|source| SignError::Locked(Box::new(source)))?;
        Ok(Self::OpenPgp(Box::new(signer)))
    }

    /// Reads the ML-DSA private key in PKCS#8 PEM (RFC 9881) at `path`,
    /// signing under the JWS `kid`.
    ///
    /// # Errors
    ///
    /// Returns [`SignError::KeyFile`] for a file that does not read,
    /// [`SignError::JwsKey`] for one that holds no private key and
    /// [`SignError::NotMlDsa`] for a key of another type.
    pub fn jws(path: &Path, kid: String) -> Result<Self, SignError> {
        let pem = Secret::from(read_secret_file("--key", path).map_err(SignError::KeyFile)?);
        let private = PrivateKey::from_pem(pem.expose().as_bytes()).map_err(SignError::JwsKey)?;
        let algorithm = private
            .algorithm()
            .filter(|algorithm| algorithm.is_ml_dsa())
            .ok_or(SignError::NotMlDsa)?;
        let key = SigningKey::new(private, algorithm).map_err(SignError::JwsKey)?;
        Ok(Self::Jws { key, kid })
    }

    /// Returns the key's public half as the deployment trusts it.
    ///
    /// # Errors
    ///
    /// Returns [`SignError::PublicKey`] when the public half of a JWS key
    /// does not read as an `AKP` JSON Web Key.
    pub fn trusted(&self) -> Result<TrustedKey, SignError> {
        match self {
            Self::OpenPgp(signer) => {
                Ok(TrustedKey::OpenPgp(Box::new(signer.certificate().clone())))
            }
            Self::Jws { key, kid } => TrustedKey::from_jwk(
                &key.public_jwk()
                    .clone()
                    .with_kid(kid.clone())
                    .to_value()
                    .to_string(),
            )
            .map_err(SignError::PublicKey),
        }
    }

    /// Returns the signature's format, the key's id in that format and the
    /// signature's value over `canonical` (CDS 3.0.0 draft master12).
    fn sign(&self, canonical: &[u8]) -> Result<(SignatureFormat, String, String), SignError> {
        let failed = |error: Box<dyn std::error::Error + Send + Sync>| SignError::Signing(error);
        match self {
            Self::OpenPgp(signer) => {
                let signature = signer
                    .sign(canonical, Mode::Binary)
                    .map_err(|error| failed(Box::new(error)))?;
                let packet = encode(&[signature], Encoding::Binary)
                    .map_err(|error| failed(Box::new(error)))?;
                Ok((
                    SignatureFormat::Openpgp,
                    hex::encode(signer.certificate().fingerprint().as_bytes()),
                    STANDARD.encode(packet),
                ))
            }
            Self::Jws { key, kid } => {
                // NOTE: CDS 3.0.0 draft master12, "Digests and signatures": a JWS with a detached, unencoded payload (RFC 7797).
                let header = serde_json::to_vec(&Protected {
                    alg: key.algorithm().name(),
                    kid,
                    b64: false,
                    crit: ["b64"],
                })
                .map_err(SignError::Json)?;
                let header = URL_SAFE_NO_PAD.encode(header);
                let mut input = header.as_bytes().to_vec();
                input.push(b'.');
                input.extend_from_slice(canonical);
                let signature = key.sign(&input).map_err(|error| failed(Box::new(error)))?;
                Ok((
                    SignatureFormat::Jws,
                    kid.clone(),
                    format!("{header}..{}", URL_SAFE_NO_PAD.encode(signature)),
                ))
            }
        }
    }
}

/// The protected header of an artefact's JWS signature.
#[derive(serde::Serialize)]
struct Protected<'a> {
    alg: &'static str,
    kid: &'a str,
    b64: bool,
    crit: [&'static str; 1],
}

/// A publication key `keys publication-key` made: the secret key file's
/// text, the public file's text and the key id a signature names; `Debug`
/// shows the key id alone.
pub struct MadeKey {
    secret: Zeroizing<String>,
    public: String,
    key_id: String,
}

impl fmt::Debug for MadeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MadeKey")
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

impl MadeKey {
    /// Makes a new key that signs `format` for the namespace `signer`
    /// (CDS 3.0.0 draft master12, "Digests and signatures"): an RFC 9980
    /// ML-DSA-65+Ed25519 `OpenPGP` key with its certificate, or an ML-DSA-65
    /// key in PKCS#8 PEM with its `AKP` JSON Web Key, whose `kid` is its
    /// RFC 7638 thumbprint.
    ///
    /// # Errors
    ///
    /// Returns [`SignError::KeyGeneration`] when the key cannot be made or
    /// written, and [`SignError::JwsKey`] when the PEM made does not read
    /// back as an ML-DSA key.
    pub fn new(format: crate::cli::SignatureFormat, signer: &str) -> Result<Self, SignError> {
        let failed =
            |error: Box<dyn std::error::Error + Send + Sync>| SignError::KeyGeneration(error);
        match format {
            crate::cli::SignatureFormat::Openpgp => {
                let key = Key::generate(&[&format!("{signer} publication key")])
                    .map_err(|error| failed(Box::new(error)))?;
                let secret = encode(&[key.signed().clone()], Encoding::Armored)
                    .map_err(|error| failed(Box::new(error)))?;
                let public = encode_all(&[key.certificate().clone()], Encoding::Armored)
                    .map_err(|error| failed(Box::new(error)))?;
                Ok(Self {
                    secret: Zeroizing::new(
                        String::from_utf8(secret).map_err(|error| failed(Box::new(error)))?,
                    ),
                    public: String::from_utf8(public).map_err(|error| failed(Box::new(error)))?,
                    key_id: hex::encode(key.fingerprint().as_bytes()),
                })
            }
            crate::cli::SignatureFormat::Jws => {
                let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING)
                    .map_err(|error| failed(Box::new(error)))?;
                let der = Zeroizing::new(
                    pair.to_pkcs8v1()
                        .map_err(|error| failed(Box::new(error)))?
                        .as_ref()
                        .to_vec(),
                );
                let secret = Zeroizing::new(pem(&der));
                let private = PrivateKey::from_pem(secret.as_bytes()).map_err(SignError::JwsKey)?;
                let key_id = private.public_jwk().thumbprint();
                let public = private
                    .public_jwk()
                    .clone()
                    .with_kid(key_id.clone())
                    .to_value()
                    .to_string();
                Ok(Self {
                    secret,
                    public,
                    key_id,
                })
            }
        }
    }

    /// Returns the secret key file's text.
    #[must_use]
    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// Returns the public file's text, as `[[keys.artefact_trust]]` reads it.
    #[must_use]
    pub fn public(&self) -> &str {
        &self.public
    }

    /// Returns the key id a signature by the key names: the `OpenPGP`
    /// fingerprint in hexadecimal or the JWS `kid`.
    #[must_use]
    pub fn key_id(&self) -> &str {
        &self.key_id
    }
}

/// The PEM document of the PKCS#8 `der` (RFC 7468 §10), base64 in lines of
/// 64 characters.
fn pem(der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let mut text = String::from("-----BEGIN PRIVATE KEY-----\n");
    for line in body.as_bytes().chunks(64) {
        text.extend(line.iter().map(|byte| char::from(*byte)));
        text.push('\n');
    }
    text.push_str("-----END PRIVATE KEY-----\n");
    text
}

/// What the signer states of a publication.
#[derive(Debug, Clone, Copy)]
pub struct Publication<'a> {
    /// The namespace the signer publishes under.
    pub signer: &'a str,
    /// The approving person.
    pub approver: &'a str,
    /// The release candidate's SHA-256 digest the console showed.
    pub digest: &'a str,
    /// When the approval and the signature are made.
    pub at: jiff::Timestamp,
}

/// An artefact `artefact sign` publishes: a definition or a module.
trait Artefact: serde::Serialize {
    /// The `description`.
    fn description(&mut self) -> Option<&mut ResourceDescription>;
    /// The complete identifier and its version modifier, if it carries one.
    fn identifier(&mut self) -> Result<(&mut String, Option<String>), IdError>;
    /// The `authentication` member.
    fn authentication(&mut self) -> &mut Option<Box<ArtefactAuthentication>>;
}

impl Artefact for ProcDefinition {
    fn description(&mut self) -> Option<&mut ResourceDescription> {
        match self {
            Self::WorkPlan(plan) => plan.description.as_deref_mut(),
            Self::TaskDefinition(task) => task.description.as_deref_mut(),
        }
    }

    fn identifier(&mut self) -> Result<(&mut String, Option<String>), IdError> {
        let value = match self {
            Self::WorkPlan(plan) => &mut plan.definition_id.value,
            Self::TaskDefinition(task) => &mut task.definition_id.value,
        };
        let modifier = ferrotask_tp::id::definition_id(value)?.version.modifier;
        Ok((value, modifier))
    }

    fn authentication(&mut self) -> &mut Option<Box<ArtefactAuthentication>> {
        match self {
            Self::WorkPlan(plan) => &mut plan.authentication,
            Self::TaskDefinition(task) => &mut task.authentication,
        }
    }
}

impl Artefact for DecisionModule {
    fn description(&mut self) -> Option<&mut ResourceDescription> {
        self.description.as_deref_mut()
    }

    fn identifier(&mut self) -> Result<(&mut String, Option<String>), IdError> {
        let modifier = ferrotask_tp::id::module_id(&self.id.value)?
            .version
            .modifier;
        Ok((&mut self.id.value, modifier))
    }

    fn authentication(&mut self) -> &mut Option<Box<ArtefactAuthentication>> {
        &mut self.authentication
    }
}

/// The canonical bytes of `artefact`'s JSON form (CDS 3.0.0 draft
/// master12, "Canonical form").
fn canonical(artefact: &impl serde::Serialize) -> Result<Vec<u8>, SignError> {
    artefact_bytes(&serde_json::to_value(artefact).map_err(SignError::Json)?)
        .map_err(SignError::Canonical)
}

/// Refuses an `artefact` that is no release candidate, whose digest is not
/// the one given, or whose approver is one of its authors.
fn admit(artefact: &mut impl Artefact, publication: &Publication<'_>) -> Result<(), SignError> {
    let description = artefact.description();
    let state = description.as_ref().map(|d| d.lifecycle_state.clone());
    if state.as_deref() != Some(LifecycleState::ReleaseCandidate.as_str()) {
        return Err(SignError::NotReleaseCandidate(state));
    }
    if publication.approver.is_empty() {
        return Err(SignError::NoApprover);
    }
    // NOTE: docs/architecture.md section 10.2: the approver of a published artefact is no author its description names.
    let authors = crate::approval::authors(description.as_deref());
    if authors.iter().any(|author| author == publication.approver) {
        return Err(SignError::ApproverIsAuthor);
    }
    let found = DigestAlgorithm::Sha256.hex(&canonical(artefact)?);
    if found != publication.digest {
        return Err(SignError::Digest {
            given: publication.digest.to_owned(),
            found,
        });
    }
    Ok(())
}

/// Turns the admitted `artefact` into its published form, signed with
/// `key` and approved, and returns its JSON text.
fn publish(
    artefact: &mut impl Artefact,
    key: &PublicationKey,
    publication: &Publication<'_>,
) -> Result<String, SignError> {
    let (identifier, modifier) = artefact
        .identifier()
        .map_err(|error| SignError::Identifier(Some(error)))?;
    // NOTE: PROC 2.0.0 draft, "Versioning": a published version carries no version modifier, a release candidate `rc`.
    let released = modifier
        .filter(|modifier| modifier.starts_with("rc"))
        .and_then(|modifier| identifier.strip_suffix(&format!("-{modifier}")))
        .map(str::to_owned)
        .ok_or(SignError::Identifier(None))?;
    *identifier = released;
    if let Some(description) = artefact.description() {
        LifecycleState::Published
            .as_str()
            .clone_into(&mut description.lifecycle_state);
    }
    *artefact.authentication() = None;
    let bytes = canonical(artefact)?;
    let (format, key_id, value) = key.sign(&bytes)?;
    let at = Iso8601DateTime {
        value: publication.at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    };
    let digest = ContentDigest {
        algorithm: DigestAlgorithm::Sha256.name().to_owned(),
        value: DigestAlgorithm::Sha256.hex(&bytes),
    };
    *artefact.authentication() = Some(Box::new(ArtefactAuthentication {
        digest: digest.clone(),
        signatures: Some(vec![ArtefactSignature {
            format,
            signer: publication.signer.to_owned(),
            key_id,
            created: at.clone(),
            value,
        }]),
        approvals: Some(vec![ArtefactApproval {
            approver: publication.approver.to_owned(),
            approved: at,
            digest,
        }]),
    }));
    serde_json::to_string_pretty(artefact).map_err(SignError::Json)
}

/// Signs the release candidate `text` as its published version with `key`
/// and returns the published JSON text, loaded first into `sets` under the
/// signing key.
///
/// `sets` holds every artefact the input depends on.
///
/// # Errors
///
/// Returns the [`SignError`] of the first check the input fails, and of a
/// signer or a self-check that fails.
pub async fn sign(
    sets: &mut Sets,
    text: &str,
    key: &PublicationKey,
    publication: &Publication<'_>,
) -> Result<String, SignError> {
    let class = match serde_json::from_str::<Head>(text) {
        Ok(Head { class: Some(class) }) => class,
        Ok(Head { class: None }) => return Err(SignError::NoClass(None)),
        Err(error) => return Err(SignError::NoClass(Some(error))),
    };
    let trusted = key.trusted()?;
    let published = match class.as_str() {
        "WORK_PLAN" | "TASK_DEFINITION" => {
            let mut definition = sets
                .load_definition(text)
                .map_err(SignError::DefinitionRefused)?
                .definition()
                .clone();
            admit(&mut definition, publication)?;
            publish(&mut definition, key, publication)?
        }
        "DECISION_MODULE" => {
            let loaded = sets.load_module(text).map_err(SignError::ModuleRefused)?;
            let mut module = loaded.module().clone();
            admit(&mut module, publication)?;
            // NOTE: CDS 3.0.0 draft master03, "Approval and publication": a module's test cases SHALL pass before it is published.
            if module.test_cases.as_deref().unwrap_or_default().is_empty() {
                return Err(SignError::NoTestCase);
            }
            let engine = Engine {
                uid: uuid::Uuid::now_v7(),
                name: format!("ferrotask {}", env!("CARGO_PKG_VERSION")),
                tzdb_version: jiff_tzdb::VERSION.to_owned(),
            };
            let failing: Vec<String> = ferrotask_cds::suite::run(&loaded, &engine)
                .await
                .into_iter()
                .filter(|report| !report.passed())
                .map(|report| report.case)
                .collect();
            if !failing.is_empty() {
                return Err(SignError::TestCasesFail(failing));
            }
            publish(&mut module, key, publication)?
        }
        _ => return Err(SignError::UnknownClass(class)),
    };
    sets.keyring = std::mem::take(&mut sets.keyring).with_key(publication.signer, trusted);
    if class == "DECISION_MODULE" {
        sets.load_module(&published)
            .map_err(SignError::PublishedModuleRefused)?;
    } else {
        sets.load_definition(&published)
            .map_err(SignError::PublishedDefinitionRefused)?;
    }
    Ok(published)
}
