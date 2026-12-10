// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[keys]` section: every key source, bootstrap and never in the store
//! (`docs/architecture.md` sections 25.9 and 25.11).
//!
//! `[[keys.digest]]` lists the HMAC keys of the decision record's input
//! digests, each by id, and `current_digest` names the one that digests;
//! every other key verifies only. `journal_file` is the journal key of the
//! process's role, an RFC 9980 ML-DSA-65+Ed25519 `OpenPGP` secret key
//! (section 26.4), with `journal_password_file` when the key is locked: the
//! application's for `serve` and `migrate`, the signer's for `journal
//! resolve-fork`. `anchor_file` is the signer role's anchor key of the
//! same algorithm, with `anchor_password_file`, and
//! `anchor_certificate_files` the retired anchor keys' certificates, which
//! verify and never sign. A classical key or certificate in any of them is
//! refused, so it stops `config check` and the start. `[[keys.lookup]]`
//! lists the retained lookup keys and `[keys.kek]` names the
//! key-encryption key, each 256 bits written as 64 hexadecimal digits. No specification
//! governs this: our own design.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::{Key, Signer};
use ferrohealth_openpgp_pq::mode::Mode;
use ferrohealth_secret::file::{read_secret_file, require_secret};
use ferrohealth_secret::secret::Secret;
use ferrotask_engine::decision::digest::{DigestKey, KeyRing};
use ferrotask_store::anchor::RecordSigner;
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
    /// Every digest key, current and retired.
    pub digest: Vec<SecretKeySection>,
    /// The id of the digest key that makes new digests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_digest: Option<String>,
    /// The file holding the journal key of the process's role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_file: Option<PathBuf>,
    /// The file holding the journal key's password, when it is locked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_password_file: Option<PathBuf>,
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
}

/// One keyed secret: a `[[keys.digest]]` or `[[keys.lookup]]` entry, or
/// the `[keys.kek]` table.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecretKeySection {
    /// The key id every digest it makes records.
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
    /// The digest keys, when any are configured.
    pub digest: Option<KeyRing>,
    /// The journal key of the process's role, signing as the application
    /// until [`JournalKey::into_role`] names another role.
    pub journal: Option<JournalKey>,
    /// The anchor key, when it is configured.
    pub anchor: Option<Arc<AnchorKey>>,
    /// The certificates the anchor records verify under: the anchor key's
    /// own and every retired one.
    pub anchor_certificates: AnchorCertificates,
    /// Every retained lookup key.
    pub lookup: LookupKeys,
    /// The key-encryption key, when it is configured.
    pub kek: Option<Kek>,
}

impl KeysSection {
    /// Resolves the section under `profile`, reading every key.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] for a `current_digest` that names no key or
    /// keys without one; [`Error::DigestKey`] for a digest key without an
    /// id, shorter than 32 bytes or with an id used twice;
    /// [`Error::JournalKey`] for a journal key that is no
    /// ML-DSA-65+Ed25519 key or does not unlock; [`Error::InlineSecret`]
    /// for a digest key set inline under production; and [`Error::Secret`]
    /// for a secret file that does not read.
    pub fn resolve(&self, profile: Profile) -> Result<KeySettings, Error> {
        let mut keys = Vec::with_capacity(self.digest.len());
        for (index, entry) in self.digest.iter().enumerate() {
            let key = format!("keys.digest.{index}.secret");
            if entry.secret.is_some()
                && entry.secret_file.is_none()
                && profile == Profile::Production
            {
                return Err(Error::InlineSecret { key });
            }
            let secret: Secret =
                require_secret(&key, entry.secret.clone(), entry.secret_file.as_deref())?;
            keys.push(
                DigestKey::new(entry.id.clone(), secret.expose().as_bytes()).map_err(|source| {
                    Error::DigestKey {
                        key: format!("keys.digest.{index}"),
                        source,
                    }
                })?,
            );
        }
        let digest = match (&self.current_digest, keys.is_empty()) {
            (None, true) => None,
            (None, false) => {
                return Err(value(
                    "keys.current_digest",
                    "digest keys need a current_digest",
                ));
            }
            (Some(current), _) => Some(ring(current, keys)?),
        };
        let journal = self
            .journal_file
            .as_deref()
            .map(|path| JournalKey::read(path, self.journal_password_file.as_deref()))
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
                    Kek::new(id, bytes.as_slice()).map_err(|source| Error::SymmetricKey {
                        key: "keys.kek".to_owned(),
                        source,
                    })
                })
            })
            .transpose()?;
        Ok(KeySettings {
            digest,
            journal,
            anchor,
            anchor_certificates: AnchorCertificates(certificates),
            lookup,
            kek,
        })
    }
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

/// Builds the ring whose current key is `current` from `keys`.
fn ring(current: &str, keys: Vec<DigestKey>) -> Result<KeyRing, Error> {
    let (mut found, retired): (Vec<_>, Vec<_>) =
        keys.into_iter().partition(|key| key.id() == current);
    let Some(current) = found.pop() else {
        return Err(value(
            "keys.current_digest",
            "it names no key of keys.digest",
        ));
    };
    if !found.is_empty() {
        return Err(value("keys.digest", "every key id is used once"));
    }
    retired
        .into_iter()
        .try_fold(KeyRing::new(current), |ring, key| {
            ring.with_retired(key).map_err(|source| Error::DigestKey {
                key: "keys.digest".to_owned(),
                source,
            })
        })
}

fn value(key: &str, rule: &'static str) -> Error {
    Error::Value {
        key: key.to_owned(),
        rule,
    }
}
