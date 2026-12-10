// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The identity of a loaded artefact: its content hash and the hash of every
//! OPT it was loaded against (`docs/architecture.md` section 10.2), the key
//! an approval and a grant cover.

use std::collections::BTreeMap;

/// A SHA-256 content hash, as lower-case hexadecimal.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct ContentHash(String);

impl ContentHash {
    /// Hashes `bytes` with SHA-256.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        use sha2::Digest as _;
        let digest: [u8; 32] = sha2::Sha256::digest(bytes).into();
        Self(hex::encode(digest))
    }

    /// Returns the hash as lower-case hexadecimal.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The key of a loaded artefact: its content hash and the hash of every OPT
/// it was loaded against, by template id. An approval and a grant cover
/// exactly this key (section 10.2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ProgramKey {
    /// The SHA-256 of the artefact's canonical bytes.
    pub artefact: ContentHash,
    /// The SHA-256 of each OPT's bytes, by template id.
    pub templates: BTreeMap<String, ContentHash>,
}
