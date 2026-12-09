// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[decision_record]` section: the value snapshot opt-in and the keys
//! the input digests are made with.
//!
//! Snapshots are off by default; turned on, the store keeps each input's
//! canonical JSON beside its digest, priority-category data, so the server
//! says so at start and in its health document (`docs/architecture.md`
//! section 8.4). Each `[[decision_record.keys]]` entry is one HMAC key by
//! id, read from its `secret` or `secret_file`; `current_key` names the one
//! that digests, and every other stays to verify the digests it made
//! (section 25.9). No specification governs this: our own design.

use std::path::PathBuf;

use ferrohealth_secret::file::require_secret;
use ferrohealth_secret::secret::Secret;
use ferrotask_engine::decision::Snapshots;
use ferrotask_engine::decision::digest::{DigestKey, KeyError, KeyRing};
use serde::{Deserialize, Serialize};

use crate::config::Profile;
use crate::config::error::Error;

/// The `[decision_record]` section as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DecisionRecordSection {
    /// Whether each input's canonical JSON is stored beside its digest.
    pub value_snapshots: bool,
    /// The id of the key that makes new digests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_key: Option<String>,
    /// Every digest key, current and retired.
    pub keys: Vec<DigestKeySection>,
}

/// One `[[decision_record.keys]]` entry.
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

/// The `[decision_record]` section, resolved.
#[derive(Debug)]
pub struct DecisionRecordSettings {
    /// Whether value snapshots are on.
    pub snapshots: Snapshots,
    /// The digest keys, when any are configured.
    pub keys: Option<KeyRing>,
}

impl DecisionRecordSection {
    /// Resolves the section under `profile`, reading every key's secret.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] for a `current_key` that names no key, keys
    /// without a `current_key`, a key id used twice or a key shorter than 32
    /// bytes; [`Error::InlineSecret`] for a secret set inline under
    /// production; and [`Error::Secret`] for a secret set twice, missing or
    /// unreadable.
    pub fn resolve(&self, profile: Profile) -> Result<DecisionRecordSettings, Error> {
        let snapshots = if self.value_snapshots {
            Snapshots::On
        } else {
            Snapshots::Off
        };
        let mut keys = Vec::with_capacity(self.keys.len());
        for (index, entry) in self.keys.iter().enumerate() {
            let key = format!("decision_record.keys.{index}.secret");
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
                    Error::Value {
                        key: format!("decision_record.keys.{index}"),
                        rule: match error {
                            KeyError::EmptyId => "every key has an id",
                            _ => "a digest key is at least 32 bytes",
                        },
                    }
                })?,
            );
        }
        let ring = match (&self.current_key, keys.is_empty()) {
            (None, true) => None,
            (None, false) => {
                return Err(value(
                    "decision_record.current_key",
                    "keys need a current_key",
                ));
            }
            (Some(current), _) => Some(ring(current, keys)?),
        };
        Ok(DecisionRecordSettings {
            snapshots,
            keys: ring,
        })
    }
}

/// Builds the ring whose current key is `current` from `keys`.
fn ring(current: &str, keys: Vec<DigestKey>) -> Result<KeyRing, Error> {
    let (mut found, retired): (Vec<_>, Vec<_>) =
        keys.into_iter().partition(|key| key.id() == current);
    let Some(current) = found.pop() else {
        return Err(value(
            "decision_record.current_key",
            "it names no key of decision_record.keys",
        ));
    };
    if !found.is_empty() {
        return Err(value("decision_record.keys", "every key id is used once"));
    }
    retired
        .into_iter()
        .try_fold(KeyRing::new(current), |ring, key| {
            ring.with_retired(key)
                .map_err(|_duplicate| value("decision_record.keys", "every key id is used once"))
        })
}

fn value(key: &str, rule: &'static str) -> Error {
    Error::Value {
        key: key.to_owned(),
        rule,
    }
}
