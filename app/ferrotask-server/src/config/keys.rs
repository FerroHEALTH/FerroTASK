// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[keys]` section: every key source, bootstrap and never in the store
//! (`docs/architecture.md` sections 25.9 and 25.11).
//!
//! `[[keys.digest]]` lists the HMAC keys of the decision record's input
//! digests, each by id, and `current_digest` names the one that digests;
//! every other key verifies only. `journal_file` is the application role's
//! journal key, an RFC 9980 ML-DSA-65+Ed25519 `OpenPGP` secret key (section
//! 26.4), with `journal_password_file` when the key is locked. No
//! specification governs this: our own design.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::{Key, Signer};
use ferrohealth_openpgp_pq::mode::Mode;
use ferrohealth_secret::file::{read_secret_file, require_secret};
use ferrohealth_secret::secret::Secret;
use ferrotask_engine::decision::digest::{DigestKey, KeyError, KeyRing};
use ferrotask_store::journal::{JournalSigner, SigningRole};
use pgp::types::Password;
use serde::{Deserialize, Serialize};

use crate::config::Profile;
use crate::config::error::Error;

/// The `[keys]` section as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct KeysSection {
    /// Every digest key, current and retired.
    pub digest: Vec<DigestKeySection>,
    /// The id of the digest key that makes new digests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_digest: Option<String>,
    /// The file holding the application role's journal key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_file: Option<PathBuf>,
    /// The file holding the journal key's password, when it is locked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_password_file: Option<PathBuf>,
}

/// One `[[keys.digest]]` entry.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DigestKeySection {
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
    /// The application role's journal key, when it is configured.
    pub journal: Option<Arc<JournalKey>>,
}

impl KeysSection {
    /// Resolves the section under `profile`, reading every key.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] for a `current_digest` that names no key,
    /// keys without one, a key id used twice, a digest key shorter than 32
    /// bytes or a journal key that is no ML-DSA-65+Ed25519 key or does not
    /// unlock; [`Error::InlineSecret`] for a digest key set inline under
    /// production; and [`Error::Secret`] for a secret file that does not
    /// read.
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
                DigestKey::new(entry.id.clone(), secret.expose().as_bytes()).map_err(|error| {
                    value(
                        &format!("keys.digest.{index}"),
                        match error {
                            KeyError::EmptyId => "every key has an id",
                            _ => "a digest key is at least 32 bytes",
                        },
                    )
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
            .map(|path| JournalKey::read(path, self.journal_password_file.as_deref()).map(Arc::new))
            .transpose()?;
        Ok(KeySettings { digest, journal })
    }
}

/// The application role's journal key, unlocked.
pub struct JournalKey {
    signer: Signer,
    fingerprint: [u8; 32],
}

impl std::fmt::Debug for JournalKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JournalKey").finish_non_exhaustive()
    }
}

impl JournalKey {
    /// Reads and unlocks the key at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] naming `keys.journal_file` when the file
    /// holds no single ML-DSA-65+Ed25519 key, or the key does not unlock
    /// with the password, and [`Error::Secret`] for a file that does not
    /// read.
    pub fn read(path: &Path, password_file: Option<&Path>) -> Result<Self, Error> {
        let bytes = std::fs::read(path).map_err(|_unreadable| {
            value(
                "keys.journal_file",
                "the file must hold one ML-DSA-65+Ed25519 OpenPGP secret key",
            )
        })?;
        let key = Key::read(&bytes).map_err(|_refused| {
            value(
                "keys.journal_file",
                "the file must hold one ML-DSA-65+Ed25519 OpenPGP secret key",
            )
        })?;
        let password = match password_file {
            Some(file) => Password::from(
                Secret::from(read_secret_file("keys.journal_password_file", file)?).expose(),
            ),
            None => Password::empty(),
        };
        let fingerprint: [u8; 32] = key
            .fingerprint()
            .as_bytes()
            .try_into()
            .map_err(|_short| value("keys.journal_file", "the key must be a version 6 key"))?;
        let signer = key.unlock(&password).map_err(|_locked| {
            value(
                "keys.journal_password_file",
                "the password must unlock the journal key",
            )
        })?;
        Ok(Self {
            signer,
            fingerprint,
        })
    }

    /// Creates a journal key from a key already read, for a test or a job.
    ///
    /// # Errors
    ///
    /// As [`JournalKey::read`].
    pub fn from_key(key: &Key) -> Result<Self, Error> {
        let fingerprint: [u8; 32] = key
            .fingerprint()
            .as_bytes()
            .try_into()
            .map_err(|_short| value("keys.journal_file", "the key must be a version 6 key"))?;
        let signer = key.unlock(&Password::empty()).map_err(|_locked| {
            value(
                "keys.journal_password_file",
                "the password must unlock the journal key",
            )
        })?;
        Ok(Self {
            signer,
            fingerprint,
        })
    }
}

impl JournalSigner for JournalKey {
    fn role(&self) -> SigningRole {
        SigningRole::Application
    }

    fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    fn sign(&self, entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        let signature = self.signer.sign(entry, Mode::Binary)?;
        Ok(encode(&[signature], Encoding::Binary)?)
    }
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
            ring.with_retired(key)
                .map_err(|_duplicate| value("keys.digest", "every key id is used once"))
        })
}

fn value(key: &str, rule: &'static str) -> Error {
    Error::Value {
        key: key.to_owned(),
        rule,
    }
}
