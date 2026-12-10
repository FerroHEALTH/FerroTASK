// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The keyed input digests of a decision record.
//!
//! A plain digest of a low-entropy value, such as a boolean, could be
//! reversed by trying every value, so every digest is an HMAC-SHA-256 under a
//! deployment key, and records its algorithm and the id of the key that made
//! it. A rotation adds a new current key; a retired key stays for
//! verification only and never makes a digest, and a digest naming an
//! algorithm the build does not accept is refused (`docs/architecture.md`
//! sections 8.4, 25.9 and 26.6). Our own design.

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

/// The shortest digest key accepted, the HMAC-SHA-256 block of security.
pub const MIN_KEY_BYTES: usize = 32;

type HmacSha256 = Hmac<Sha256>;

/// A digest key could not be taken or named.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyError {
    /// The key id is empty.
    #[error("a digest key needs an id")]
    EmptyId,
    /// The key material is shorter than [`MIN_KEY_BYTES`].
    #[error("the digest key {id:?} is shorter than {MIN_KEY_BYTES} bytes")]
    Short {
        /// The key id.
        id: String,
    },
    /// Two keys carry one id.
    #[error("the digest key id {id:?} is used twice")]
    Duplicate {
        /// The key id.
        id: String,
    },
    /// A digest names a key the ring does not hold.
    #[error("no digest key {id:?} is held")]
    Unknown {
        /// The key id.
        id: String,
    },
}

/// One HMAC key with its id; its material never renders.
pub struct DigestKey {
    id: String,
    secret: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for DigestKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DigestKey")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl DigestKey {
    /// Takes the key `id` with its material `secret`.
    ///
    /// # Errors
    ///
    /// Returns [`KeyError::EmptyId`] for an empty id and [`KeyError::Short`]
    /// for material shorter than [`MIN_KEY_BYTES`].
    pub fn new(id: impl Into<String>, secret: &[u8]) -> Result<Self, KeyError> {
        let id = id.into();
        if id.is_empty() {
            return Err(KeyError::EmptyId);
        }
        if secret.len() < MIN_KEY_BYTES {
            return Err(KeyError::Short { id });
        }
        Ok(Self {
            id,
            secret: Zeroizing::new(secret.to_vec()),
        })
    }

    /// Returns the key id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[expect(
        clippy::expect_used,
        reason = "HMAC takes a key of any length (RFC 2104 section 2), so new_from_slice never fails"
    )]
    fn mac(&self) -> HmacSha256 {
        <HmacSha256 as KeyInit>::new_from_slice(&self.secret)
            .expect("an HMAC key of any length should be accepted")
    }
}

/// The keyed hash a digest was made with, named in every digest so a later
/// algorithm adds a key and a new id and rewrites no record (section 26.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DigestAlgorithm {
    /// HMAC (RFC 2104) over SHA-256 with a 256-bit key.
    #[serde(rename = "hmac-sha-256")]
    HmacSha256,
}

impl DigestAlgorithm {
    /// Returns the algorithm id as the record and the store name it.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::HmacSha256 => "hmac-sha-256",
        }
    }
}

impl fmt::Display for DigestAlgorithm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// A keyed digest with its algorithm and the id of the key that made it.
///
/// Two digests compare equal when they name one algorithm and one key and
/// their bytes match, compared in constant time. Its serialised form takes
/// exactly its three fields, so a digest naming no algorithm or one the
/// build does not accept does not read.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Digest {
    algorithm: DigestAlgorithm,
    key_id: String,
    #[serde(with = "hex_bytes")]
    mac: [u8; 32],
}

impl PartialEq for Digest {
    fn eq(&self, other: &Self) -> bool {
        let same_mac: bool = self.mac.ct_eq(&other.mac).into();
        same_mac && self.algorithm == other.algorithm && self.key_id == other.key_id
    }
}

impl Eq for Digest {}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Digest({}:{}:{})",
            self.algorithm,
            self.key_id,
            self.hex()
        )
    }
}

impl Digest {
    /// Returns the algorithm the digest was made with.
    #[must_use]
    pub fn algorithm(&self) -> DigestAlgorithm {
        self.algorithm
    }

    /// Returns the id of the key that made the digest.
    #[must_use]
    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    /// Returns the digest bytes.
    #[must_use]
    pub fn mac(&self) -> &[u8; 32] {
        &self.mac
    }

    /// Returns the digest as lower-case hexadecimal.
    #[must_use]
    pub fn hex(&self) -> String {
        hex::encode(self.mac)
    }
}

/// The deployment's digest keys: the current one, which digests, and the
/// retired ones, which only verify.
#[derive(Debug)]
pub struct KeyRing {
    current: DigestKey,
    retired: Vec<DigestKey>,
}

impl KeyRing {
    /// Creates a ring whose current key is `current`.
    #[must_use]
    pub fn new(current: DigestKey) -> Self {
        Self {
            current,
            retired: Vec::new(),
        }
    }

    /// Adds a retired key, kept to verify the digests it made.
    ///
    /// # Errors
    ///
    /// Returns [`KeyError::Duplicate`] when the ring already holds its id.
    pub fn with_retired(mut self, key: DigestKey) -> Result<Self, KeyError> {
        if self.find(key.id()).is_some() {
            return Err(KeyError::Duplicate { id: key.id });
        }
        self.retired.push(key);
        Ok(self)
    }

    /// Returns the id of the key that digests.
    #[must_use]
    pub fn current_id(&self) -> &str {
        self.current.id()
    }

    /// Digests `canonical`, the canonical JSON of a value read, under the
    /// current key.
    #[must_use]
    pub fn digest(&self, canonical: &[u8]) -> Digest {
        let mut mac = self.current.mac();
        mac.update(canonical);
        Digest {
            algorithm: DigestAlgorithm::HmacSha256,
            key_id: self.current.id.clone(),
            mac: mac.finalize().into_bytes().into(),
        }
    }

    /// Checks `digest` against `canonical` under the algorithm and the key it
    /// names, current or retired, in constant time. A digest naming an
    /// algorithm the build does not accept never reaches here: it does not
    /// read.
    ///
    /// # Errors
    ///
    /// Returns [`KeyError::Unknown`] when the ring holds no key of that id.
    pub fn verify(&self, canonical: &[u8], digest: &Digest) -> Result<bool, KeyError> {
        let key = self.find(&digest.key_id).ok_or_else(|| KeyError::Unknown {
            id: digest.key_id.clone(),
        })?;
        match digest.algorithm {
            DigestAlgorithm::HmacSha256 => {
                let mut mac = key.mac();
                mac.update(canonical);
                Ok(mac.verify_slice(&digest.mac).is_ok())
            }
        }
    }

    fn find(&self, id: &str) -> Option<&DigestKey> {
        std::iter::once(&self.current)
            .chain(&self.retired)
            .find(|key| key.id == id)
    }
}

/// The digest bytes as lower-case hexadecimal in serialised form.
mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        bytes: &[u8; 32],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[u8; 32], D::Error> {
        let text = String::deserialize(deserializer)?;
        if text.bytes().any(|c| c.is_ascii_uppercase()) {
            return Err(serde::de::Error::custom(
                "a digest is 64 lower-case hexadecimal digits, not upper case",
            ));
        }
        let mut bytes = [0u8; 32];
        hex::decode_to_slice(&text, &mut bytes).map_err(|error| {
            serde::de::Error::custom(format_args!(
                "a digest is 64 lower-case hexadecimal digits: {error}"
            ))
        })?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest as _, Sha256};

    use super::{Digest, DigestAlgorithm, DigestKey, KeyError, KeyRing};

    const K1: &[u8] = b"k1-0123456789abcdef0123456789abcdef";
    const K2: &[u8] = b"k2-0123456789abcdef0123456789abcdef";

    #[test]
    fn a_digest_is_keyed_and_names_its_key() {
        let ring = KeyRing::new(DigestKey::new("k1", K1).unwrap());
        let digest = ring.digest(b"true");
        assert_eq!("k1", digest.key_id(), "the key id is recorded");
        assert_eq!(
            DigestAlgorithm::HmacSha256,
            digest.algorithm(),
            "the algorithm is recorded"
        );
        let plain: [u8; 32] = Sha256::digest(b"true").into();
        assert_ne!(&plain, digest.mac(), "never a plain SHA-256 of the value");
        let other = KeyRing::new(DigestKey::new("k2", K2).unwrap()).digest(b"true");
        assert_ne!(
            digest.mac(),
            other.mac(),
            "another key gives another digest"
        );
    }

    #[test]
    fn a_retired_key_verifies_and_never_digests() {
        let old = KeyRing::new(DigestKey::new("k1", K1).unwrap()).digest(b"42");
        let ring = KeyRing::new(DigestKey::new("k2", K2).unwrap())
            .with_retired(DigestKey::new("k1", K1).unwrap())
            .unwrap();
        assert_eq!(
            Ok(true),
            ring.verify(b"42", &old),
            "the retired key verifies"
        );
        assert_eq!(
            Ok(false),
            ring.verify(b"43", &old),
            "another value does not"
        );
        assert_eq!(
            "k2",
            ring.digest(b"42").key_id(),
            "only the current key digests"
        );
    }

    #[test]
    fn an_unknown_short_or_duplicate_key_is_refused() {
        let foreign = KeyRing::new(DigestKey::new("k9", K1).unwrap()).digest(b"1");
        let ring = KeyRing::new(DigestKey::new("k2", K2).unwrap());
        assert!(
            matches!(ring.verify(b"1", &foreign), Err(KeyError::Unknown { .. })),
            "unknown"
        );
        assert!(
            matches!(DigestKey::new("k3", b"short"), Err(KeyError::Short { .. })),
            "short"
        );
        assert!(
            matches!(DigestKey::new("", K1), Err(KeyError::EmptyId)),
            "no id"
        );
        let duplicate = ring.with_retired(DigestKey::new("k2", K1).unwrap());
        assert!(
            matches!(duplicate, Err(KeyError::Duplicate { .. })),
            "duplicate"
        );
    }

    #[test]
    fn neither_the_key_nor_the_value_renders() {
        let key = DigestKey::new("k1", K1).unwrap();
        let rendered = format!("{key:?}");
        assert!(!rendered.contains("0123456789"), "{rendered}");
    }

    #[test]
    fn a_digest_serialises_with_its_algorithm_and_key_and_reads_back() {
        let digest = KeyRing::new(DigestKey::new("k1", K1).unwrap()).digest(b"x");
        let json = serde_json::to_string(&digest).unwrap();
        assert_eq!(
            format!(
                r#"{{"algorithm":"hmac-sha-256","key_id":"k1","mac":"{}"}}"#,
                digest.hex()
            ),
            json,
            "the serialised form names the algorithm and the key"
        );
        assert_eq!(digest, serde_json::from_str(&json).unwrap(), "round trip");
        assert!(
            format!("{digest:?}").starts_with("Digest(hmac-sha-256:k1:"),
            "{digest:?}"
        );
    }

    #[test]
    fn a_digest_naming_an_unknown_algorithm_or_none_is_refused() {
        let ring = KeyRing::new(DigestKey::new("k1", K1).unwrap());
        let json = serde_json::to_string(&ring.digest(b"x")).unwrap();
        for algorithm in ["hmac-sha-512", "sha-256", "HMAC-SHA-256", ""] {
            let foreign = json.replace("hmac-sha-256", algorithm);
            assert!(
                serde_json::from_str::<Digest>(&foreign).is_err(),
                "{algorithm:?} is refused"
            );
        }
        let none = json.replace(r#""algorithm":"hmac-sha-256","#, "");
        assert!(
            serde_json::from_str::<Digest>(&none).is_err(),
            "a digest naming no algorithm is refused"
        );
        let extra = json.replace('}', r#","salt":"00"}"#);
        assert!(
            serde_json::from_str::<Digest>(&extra).is_err(),
            "one serialised form"
        );
    }

    #[test]
    fn an_upper_case_or_short_digest_does_not_read() {
        let digest = KeyRing::new(DigestKey::new("k1", K1).unwrap()).digest(b"x");
        let json = serde_json::to_string(&digest).unwrap();
        let upper = json.replace(&digest.hex(), &digest.hex().to_uppercase());
        assert!(
            serde_json::from_str::<Digest>(&upper).is_err(),
            "upper case"
        );
        let short = json.replace(&digest.hex(), digest.hex().get(..62).unwrap());
        assert!(serde_json::from_str::<Digest>(&short).is_err(), "short");
    }

    #[test]
    fn digests_are_equal_only_under_one_key_and_one_value() {
        let k1 = KeyRing::new(DigestKey::new("k1", K1).unwrap());
        let k2 = KeyRing::new(DigestKey::new("k2", K1).unwrap());
        assert_eq!(k1.digest(b"x"), k1.digest(b"x"), "one key, one value");
        assert_ne!(k1.digest(b"x"), k1.digest(b"y"), "another value");
        assert_ne!(k1.digest(b"x"), k2.digest(b"x"), "another key id");
    }
}
