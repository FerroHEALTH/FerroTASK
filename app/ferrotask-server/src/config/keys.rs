// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[keys]` section: every key source, bootstrap and never in the store
//! (`docs/architecture.md` sections 25.9 and 25.11).
//!
//! `journal_file` is the journal key of the
//! process's role, an RFC 9980 ML-DSA-65+Ed25519 `OpenPGP` secret key
//! (section 26.4), with `journal_password_file` when the key is locked: the
//! application's for `serve` and `migrate`, the signer's for `journal
//! resolve-fork`. `anchor_file` is the signer role's anchor key of the
//! same algorithm, with `anchor_password_file`, and
//! `anchor_certificate_files` the retired anchor keys' certificates, which
//! verify and never sign. A classical key or certificate in any of them is
//! refused, so it stops `config check` and the start.
//! `journal_certificates_file` names one file holding the journal
//! certificates of the three roles, each naming its role in a user ID
//! (`FerroTASK <role> journal key`), the retired ones beside the one in
//! use, which the replay of a restore's window
//! verifies every entry against (section 25.1, step 2); they are public
//! halves, so the file is no secret. `[[keys.lookup]]`
//! lists the retained lookup keys and `[keys.kek]` names the
//! key-encryption key, each 256 bits written as 64 hexadecimal digits.
//! `[[keys.artefact_trust]]` names each key the signature of a `published`
//! decision module or Task Planning definition verifies under, by signer
//! namespace, an ML-DSA public key in a
//! JSON Web Key of key type `AKP` (RFC 9964) or an RFC 9980
//! ML-DSA-65+Ed25519 `OpenPGP` certificate, as `artefact check --trust`
//! reads it (CDS 3.0.0 draft master12, "Digests and signatures"; PROC 2.0.0
//! draft, "Approval and publication"). No
//! specification governs this: our own design.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::{Key, Signer};
use ferrohealth_openpgp_pq::mode::Mode;
use ferrohealth_secret::file::{read_secret_file, require_secret};
use ferrohealth_secret::secret::Secret;
use ferrotask_store::anchor::RecordSigner;
use ferrotask_store::journal::replay::Keyring;
use ferrotask_store::journal::{JournalSigner, SigningRole};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::verify::RecordVerifier;
use pgp::types::Password;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::config::Profile;
use crate::config::error::Error;

/// The `[keys]` section as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct KeysSection {
    /// The file holding the journal key of the process's role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_file: Option<PathBuf>,
    /// The file holding the journal key's password, when it is locked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_password_file: Option<PathBuf>,
    /// The file holding the journal certificates of the application, the
    /// privacy and the signer role, one each.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_certificates_file: Option<PathBuf>,
    /// The file holding the anchor key, which signs the signer role's
    /// anchors and head checkpoints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_file: Option<PathBuf>,
    /// The file holding the anchor key's password, when it is locked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_password_file: Option<PathBuf>,
    /// The certificates of the anchor keys a verifier accepts besides the
    /// current one: the retired keys, which verify and never sign.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anchor_certificate_files: Vec<PathBuf>,
    /// Every retained lookup key, each 256 bits written as 64 hexadecimal
    /// digits; the store's `lookup_key` row names the current one.
    pub lookup: Vec<SecretKeySection>,
    /// The key-encryption key, 256 bits written as 64 hexadecimal digits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kek: Option<SecretKeySection>,
    /// The keys the deployment trusts for the decision modules and Task
    /// Planning definitions each signer namespace publishes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub artefact_trust: Vec<ArtefactTrustSection>,
}

/// One `[[keys.artefact_trust]]` entry: a signer namespace and the public key
/// file trusted for it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArtefactTrustSection {
    /// The signer namespace, such as `org.example`.
    pub namespace: String,
    /// The file holding the public key, a JSON Web Key of key type `AKP` or
    /// an ML-DSA-65+Ed25519 `OpenPGP` certificate.
    pub file: PathBuf,
}

/// One keyed secret: a `[[keys.lookup]]` entry or the `[keys.kek]` table.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecretKeySection {
    /// The key's id, which every value it keys records.
    pub id: String,
    /// The key material; refused under production, where `secret_file`
    /// names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<Secret>,
    /// The file holding the key material.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_file: Option<PathBuf>,
}

/// The `[keys]` section, resolved.
#[derive(Debug, Default)]
pub struct KeySettings {
    /// The journal key of the process's role, signing as the application
    /// until [`JournalKey::into_role`] names another role.
    pub journal: Option<JournalKey>,
    /// The journal certificates of the three roles, when they are
    /// configured.
    pub journal_certificates: Option<Box<Keyring>>,
    /// The anchor key, when it is configured.
    pub anchor: Option<Arc<AnchorKey>>,
    /// The certificates the anchor records verify under: the anchor key's
    /// own and every retired one.
    pub anchor_certificates: AnchorCertificates,
    /// Every retained lookup key.
    pub lookup: LookupKeys,
    /// The key-encryption key, when it is configured, shared by the lanes
    /// that open subject keys.
    pub kek: Option<Arc<Kek>>,
    /// The keys a `published` decision module's or definition's signature
    /// verifies under.
    pub artefact_trust: ferrotask_cds::trust::Keyring,
}

impl KeysSection {
    /// Resolves the section under `profile`, reading every key.
    ///
    /// # Errors
    ///
    /// Returns [`Error::JournalKey`] for a journal key that is no
    /// ML-DSA-65+Ed25519 key or does not unlock;
    /// [`Error::JournalCertificates`] for a certificate file that does not
    /// read or does not hold one certificate of each role; [`Error::InlineSecret`]
    /// for a lookup key or the key-encryption key set inline under
    /// production; [`Error::SymmetricKey`] or [`Error::Value`] for one that
    /// is refused; and [`Error::Secret`] for a secret file that does not
    /// read.
    pub fn resolve(&self, profile: Profile) -> Result<KeySettings, Error> {
        let journal = self
            .journal_file
            .as_deref()
            .map(|path| JournalKey::read(path, self.journal_password_file.as_deref()))
            .transpose()?;
        let journal_certificates = self
            .journal_certificates_file
            .as_deref()
            .map(|path| {
                journal_certificates(path)
                    .map(Box::new)
                    .map_err(Error::JournalCertificates)
            })
            .transpose()?;
        let anchor = self
            .anchor_file
            .as_deref()
            .map(|path| AnchorKey::read(path, self.anchor_password_file.as_deref()).map(Arc::new))
            .transpose()?;
        let mut certificates = Vec::with_capacity(self.anchor_certificate_files.len() + 1);
        if let Some(anchor) = &anchor {
            certificates.push(anchor.certificate().clone());
        }
        for (index, path) in self.anchor_certificate_files.iter().enumerate() {
            let key = format!("keys.anchor_certificate_files.{index}");
            let text = std::fs::read(path).map_err(|_unreadable| Error::Value {
                key: key.clone(),
                rule: "it must name a readable certificate file",
            })?;
            certificates.push(Certificate::read(&text).map_err(|source| Error::AnchorKey {
                key,
                rule: "the file must hold one ML-DSA-65+Ed25519 OpenPGP certificate",
                source: Box::new(source),
            })?);
        }
        let lookup = self
            .lookup
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                symmetric(entry, &format!("keys.lookup.{index}"), profile).and_then(
                    |(id, bytes)| {
                        LookupKey::new(id, bytes.as_slice()).map_err(|source| Error::SymmetricKey {
                            key: format!("keys.lookup.{index}"),
                            source,
                        })
                    },
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let lookup = LookupKeys::new(lookup).map_err(|source| Error::SymmetricKey {
            key: "keys.lookup".to_owned(),
            source,
        })?;
        let kek = self
            .kek
            .as_ref()
            .map(|entry| {
                symmetric(entry, "keys.kek", profile).and_then(|(id, bytes)| {
                    Kek::new(id, bytes.as_slice())
                        .map(Arc::new)
                        .map_err(|source| Error::SymmetricKey {
                            key: "keys.kek".to_owned(),
                            source,
                        })
                })
            })
            .transpose()?;
        let mut artefact_trust = ferrotask_cds::trust::Keyring::default();
        for (index, entry) in self.artefact_trust.iter().enumerate() {
            let key = format!("keys.artefact_trust.{index}");
            if entry.namespace.is_empty() {
                return Err(Error::Value {
                    key,
                    rule: "it must name a signer namespace",
                });
            }
            let file = std::fs::read(&entry.file).map_err(|_unreadable| Error::Value {
                key: key.clone(),
                rule: "it must name a readable key file",
            })?;
            let trusted =
                ferrotask_cds::trust::TrustedKey::read(&file).map_err(|_refused| Error::Value {
                    key,
                    rule: "the file must hold an ML-DSA public key as a JSON Web Key of key type AKP or one ML-DSA-65+Ed25519 OpenPGP certificate",
                })?;
            artefact_trust = artefact_trust.with_key(entry.namespace.clone(), trusted);
        }
        Ok(KeySettings {
            journal,
            journal_certificates,
            anchor,
            anchor_certificates: AnchorCertificates(certificates),
            lookup,
            kek,
            artefact_trust,
        })
    }
}

/// The user ID a role's journal key carries, which `keys journal-key
/// --role` writes and the certificate file is read by.
#[must_use]
pub fn journal_user_id(role: SigningRole) -> String {
    format!("FerroTASK {} journal key", role.name())
}

/// Why `keys.journal_certificates_file` is refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CertificatesError {
    /// The file does not read.
    #[error("the file does not read")]
    Unreadable(#[source] std::io::Error),
    /// The file holds something other than ML-DSA-65+Ed25519 certificates.
    #[error("the file must hold ML-DSA-65+Ed25519 OpenPGP certificates")]
    Certificates(#[source] Box<ferrohealth_openpgp_pq::error::Error>),
    /// A certificate names no role in a `FerroTASK <role> journal key`
    /// user ID, or more than one.
    #[error("certificate {index} of the file names no one journal role")]
    NoRole {
        /// Its place in the file, from 0.
        index: usize,
    },
    /// No certificate names the role.
    #[error("no certificate names the {} role", .0.name())]
    Missing(SigningRole),
    /// One certificate of the role stands in the file twice.
    #[error("the file holds one certificate of the {} role twice", .0.name())]
    Duplicate(SigningRole),
}

/// The one role the user IDs of `certificate` name, if exactly one.
fn role_of(certificate: &Certificate) -> Option<SigningRole> {
    let mut roles = certificate
        .signed()
        .details
        .users
        .iter()
        .filter_map(|user| {
            [
                SigningRole::Application,
                SigningRole::Privacy,
                SigningRole::Signer,
            ]
            .into_iter()
            .find(|role| {
                let id = journal_user_id(*role);
                let named = user.id.id();
                named == id.as_bytes()
                    || named
                        .strip_prefix(id.as_bytes())
                        .is_some_and(|rest| rest.starts_with(b" <") && rest.ends_with(b">"))
            })
        })
        .collect::<Vec<_>>();
    roles.dedup();
    match roles.as_slice() {
        [role] => Some(*role),
        _ => None,
    }
}

/// The ASCII-armored blocks of `input`, each from its `-----BEGIN PGP`
/// line to the next, so files written one after another read whole; input
/// with no armor is one binary block.
#[must_use]
pub fn armored_blocks(input: &[u8]) -> Vec<&[u8]> {
    const BEGIN: &[u8] = b"-----BEGIN PGP ";
    let starts: Vec<usize> = input
        .windows(BEGIN.len())
        .enumerate()
        .filter(|(at, window)| *window == BEGIN && (*at == 0 || input.get(at - 1) == Some(&b'\n')))
        .map(|(at, _)| at)
        .collect();
    if starts.is_empty() {
        return vec![input];
    }
    starts
        .iter()
        .zip(starts.iter().skip(1).copied().chain([input.len()]))
        .filter_map(|(start, end)| input.get(*start..end))
        .collect()
}

/// Reads the journal certificates of the three roles from `path`.
///
/// # Errors
///
/// Returns a [`CertificatesError`] for a file that does not read, holds no
/// certificates of the algorithm, holds one that names no one role, or
/// lacks a role, or holds one certificate twice. A role may have more than
/// one: the key in use and its retired ones.
pub fn journal_certificates(path: &Path) -> Result<Keyring, CertificatesError> {
    let text = std::fs::read(path).map_err(CertificatesError::Unreadable)?;
    let mut certificates = Vec::new();
    for block in armored_blocks(&text) {
        certificates.extend(
            Certificate::read_all(block)
                .map_err(|source| CertificatesError::Certificates(Box::new(source)))?,
        );
    }
    let mut held: Vec<(SigningRole, Certificate)> = Vec::with_capacity(certificates.len());
    for (index, certificate) in certificates.into_iter().enumerate() {
        let role = role_of(&certificate).ok_or(CertificatesError::NoRole { index })?;
        if held
            .iter()
            .any(|(_, other)| other.fingerprint() == certificate.fingerprint())
        {
            return Err(CertificatesError::Duplicate(role));
        }
        held.push((role, certificate));
    }
    let mut take = |role| {
        held.iter()
            .position(|(of, _)| *of == role)
            .map(|index| held.remove(index).1)
            .ok_or(CertificatesError::Missing(role))
    };
    let (application, privacy, signer) = (
        take(SigningRole::Application)?,
        take(SigningRole::Privacy)?,
        take(SigningRole::Signer)?,
    );
    Ok(held.into_iter().fold(
        Keyring::new(application, privacy, signer),
        |keyring, (role, certificate)| keyring.with_retired(role, certificate),
    ))
}

/// A role's journal key, unlocked.
pub struct JournalKey {
    signer: Signer,
    fingerprint: [u8; 32],
    role: SigningRole,
}

impl std::fmt::Debug for JournalKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JournalKey").finish_non_exhaustive()
    }
}

impl JournalKey {
    /// Reads and unlocks the key at `path`, through the secret file reader,
    /// which zeroes the text it read.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Secret`] for a file that does not read,
    /// [`Error::JournalKey`] naming `keys.journal_file` when the file holds
    /// no single ML-DSA-65+Ed25519 key and naming
    /// `keys.journal_password_file` when the key does not unlock, and
    /// [`Error::Value`] for a key that is not a version 6 key.
    pub fn read(path: &Path, password_file: Option<&Path>) -> Result<Self, Error> {
        let armored = Secret::from(read_secret_file("keys.journal_file", path)?);
        let key = Key::read(armored.expose().as_bytes()).map_err(|source| Error::JournalKey {
            key: "keys.journal_file".to_owned(),
            rule: "the file must hold one ML-DSA-65+Ed25519 OpenPGP secret key",
            source: Box::new(source),
        })?;
        let password = match password_file {
            Some(file) => Password::from(
                Secret::from(read_secret_file("keys.journal_password_file", file)?).expose(),
            ),
            None => Password::empty(),
        };
        Self::unlock(&key, &password)
    }

    /// Creates a journal key from a key already read, for a test or a job.
    ///
    /// # Errors
    ///
    /// As [`JournalKey::read`].
    pub fn from_key(key: &Key) -> Result<Self, Error> {
        Self::unlock(key, &Password::empty())
    }

    fn unlock(key: &Key, password: &Password) -> Result<Self, Error> {
        let fingerprint: [u8; 32] =
            key.fingerprint()
                .as_bytes()
                .try_into()
                .map_err(|_not_32_bytes| {
                    value("keys.journal_file", "the key must be a version 6 key")
                })?;
        let signer = key.unlock(password).map_err(|source| Error::JournalKey {
            key: "keys.journal_password_file".to_owned(),
            rule: "the password must unlock the journal key",
            source: Box::new(source),
        })?;
        Ok(Self {
            signer,
            fingerprint,
            role: SigningRole::Application,
        })
    }

    /// Returns the key signing for `role`, the role of the process that
    /// holds it.
    #[must_use]
    pub fn into_role(self, role: SigningRole) -> Self {
        Self { role, ..self }
    }
}

impl JournalSigner for JournalKey {
    fn role(&self) -> SigningRole {
        self.role
    }

    fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    fn sign(&self, entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        let signature = self.signer.sign(entry, Mode::Binary)?;
        Ok(encode(&[signature], Encoding::Binary)?)
    }
}

/// The anchor key, unlocked: the signer role's ML-DSA-65+Ed25519 key.
pub struct AnchorKey {
    signer: Signer,
    fingerprint: [u8; 32],
}

impl std::fmt::Debug for AnchorKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnchorKey").finish_non_exhaustive()
    }
}

impl AnchorKey {
    /// Reads and unlocks the anchor key at `path`, through the secret file
    /// reader, which zeroes the text it read.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Secret`] for a file that does not read,
    /// [`Error::AnchorKey`] naming `keys.anchor_file` when the file holds no
    /// single ML-DSA-65+Ed25519 key and naming `keys.anchor_password_file`
    /// when the key does not unlock, and [`Error::Value`] for a key that is
    /// not a version 6 key.
    pub fn read(path: &Path, password_file: Option<&Path>) -> Result<Self, Error> {
        let armored = Secret::from(read_secret_file("keys.anchor_file", path)?);
        let key = Key::read(armored.expose().as_bytes()).map_err(|source| Error::AnchorKey {
            key: "keys.anchor_file".to_owned(),
            rule: "the file must hold one ML-DSA-65+Ed25519 OpenPGP secret key",
            source: Box::new(source),
        })?;
        let password = match password_file {
            Some(file) => Password::from(
                Secret::from(read_secret_file("keys.anchor_password_file", file)?).expose(),
            ),
            None => Password::empty(),
        };
        Self::unlock(&key, &password)
    }

    /// Creates an anchor key from a key already read, for a test or a job.
    ///
    /// # Errors
    ///
    /// As [`AnchorKey::read`].
    pub fn from_key(key: &Key) -> Result<Self, Error> {
        Self::unlock(key, &Password::empty())
    }

    fn unlock(key: &Key, password: &Password) -> Result<Self, Error> {
        let fingerprint: [u8; 32] =
            key.fingerprint()
                .as_bytes()
                .try_into()
                .map_err(|_not_32_bytes| {
                    value("keys.anchor_file", "the key must be a version 6 key")
                })?;
        let signer = key.unlock(password).map_err(|source| Error::AnchorKey {
            key: "keys.anchor_password_file".to_owned(),
            rule: "the password must unlock the anchor key",
            source: Box::new(source),
        })?;
        Ok(Self {
            signer,
            fingerprint,
        })
    }

    /// Returns the key's certificate.
    #[must_use]
    pub fn certificate(&self) -> &Certificate {
        self.signer.certificate()
    }
}

impl RecordSigner for AnchorKey {
    fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    fn sign(&self, frame: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        let signature = self.signer.sign(frame, Mode::Binary)?;
        Ok(encode(&[signature], Encoding::Binary)?)
    }
}

/// The certificates the anchor records verify under. Each accepts only an
/// RFC 9980 algorithm ID 30 signature (`docs/architecture.md` section 26.4).
#[derive(Debug, Clone, Default)]
pub struct AnchorCertificates(Vec<Certificate>);

impl AnchorCertificates {
    /// Returns the set of `certificates`.
    #[must_use]
    pub fn new(certificates: Vec<Certificate>) -> Self {
        Self(certificates)
    }

    /// Returns whether the set holds no certificate.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl RecordVerifier for AnchorCertificates {
    fn verifies(&self, key_id: &[u8], frame: &[u8], signature: &[u8]) -> bool {
        let Some(certificate) = self
            .0
            .iter()
            .find(|certificate| certificate.fingerprint().as_bytes() == key_id)
        else {
            return false;
        };
        // NOTE: docs/architecture.md section 26.4; a packet that does not read, or of another algorithm, does not verify.
        ferrohealth_openpgp_pq::signature::read_all(signature).is_ok_and(|signatures| {
            matches!(signatures.as_slice(), [one] if certificate.verify(&one.signature, frame).is_ok())
        })
    }
}

/// Reads the 256-bit key `entry` names under `key`, written as 64
/// hexadecimal digits, with its id.
fn symmetric(
    entry: &SecretKeySection,
    key: &str,
    profile: Profile,
) -> Result<(String, Zeroizing<Vec<u8>>), Error> {
    let secret_key = format!("{key}.secret");
    if entry.secret.is_some() && entry.secret_file.is_none() && profile == Profile::Production {
        return Err(Error::InlineSecret { key: secret_key });
    }
    let secret: Secret = require_secret(
        &secret_key,
        entry.secret.clone(),
        entry.secret_file.as_deref(),
    )?;
    let bytes = hex::decode(secret.expose().trim()).map_err(|_not_hex| Error::Value {
        key: secret_key,
        rule: "a key is 256 bits written as 64 hexadecimal digits",
    })?;
    Ok((entry.id.clone(), Zeroizing::new(bytes)))
}

fn value(key: &str, rule: &'static str) -> Error {
    Error::Value {
        key: key.to_owned(),
        rule,
    }
}
