// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The keys behind the seals: a subject's key, the key-encryption key and
//! the lookup keys, with the sealing, wrapping and indexing done under them
//! (`docs/architecture.md` section 8.5).

use super::{
    Column, KEK_VERSION, KEY_BYTES, KEY_ID_BYTES, Kek, KeyBytes, LookupKey, LookupKeys,
    SEAL_ALGORITHM, SealError, SubjectKey, WORKLIST_INDEX_LABEL, WRAP_ALGORITHM, check_algorithm,
    key_bytes, keyed_index, open_with, random_id, seal_with, with_aad,
};
use aes_gcm::aead::Generate as _;
use ferrohealth_secret::key_wrap::{DataKey, KeyWrap as _, KeyWrapError, LocalKeyWrap, Wrapped};
use hmac::{Hmac, KeyInit, Mac as _};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

impl LookupKeys {
    /// Returns the ring of `keys`.
    ///
    /// # Errors
    ///
    /// Returns [`SealError::DuplicateId`] for two keys with one id.
    pub fn new(keys: Vec<LookupKey>) -> Result<Self, SealError> {
        for (index, key) in keys.iter().enumerate() {
            if keys.iter().skip(index + 1).any(|other| other.id == key.id) {
                return Err(SealError::DuplicateId { id: key.id.clone() });
            }
        }
        Ok(Self { keys })
    }

    /// Returns the key with the id `id`.
    ///
    /// # Errors
    ///
    /// Returns [`SealError::UnknownKey`] when no key has it.
    pub fn get(&self, id: &str) -> Result<&LookupKey, SealError> {
        self.keys
            .iter()
            .find(|key| key.id == id)
            .ok_or_else(|| SealError::UnknownKey { id: id.to_owned() })
    }

    /// Returns the index of `ehr_id` under every retained key.
    #[must_use]
    pub fn indexes(&self, ehr_id: &str) -> Vec<Vec<u8>> {
        self.keys
            .iter()
            .map(|key| key.index(ehr_id).to_vec())
            .collect()
    }

    /// Returns the id of the one key the ring holds, or `None` when it holds
    /// none or several.
    #[must_use]
    pub fn only(&self) -> Option<&str> {
        match self.keys.as_slice() {
            [one] => Some(&one.id),
            _ => None,
        }
    }

    /// Returns whether the ring holds no key.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

impl LookupKey {
    /// Returns the lookup key `bytes` with the id `id`.
    ///
    /// # Errors
    ///
    /// As [`Kek::new`].
    pub fn new(id: impl Into<String>, bytes: &[u8]) -> Result<Self, SealError> {
        let id = id.into();
        let key = key_bytes(&id, bytes)?;
        Ok(Self { id, key })
    }

    /// Returns the key's id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the HMAC-SHA-256 index of `ehr_id` under this key.
    ///
    /// # Panics
    ///
    /// Never: HMAC takes a key of any length.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "HMAC takes a key of any length (RFC 2104 section 2), so new_from_slice never fails"
    )]
    pub fn index(&self, ehr_id: &str) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(self.key.as_slice())
            .expect("an HMAC key of any length should be accepted");
        mac.update(ehr_id.as_bytes());
        mac.finalize().into_bytes().into()
    }
}

impl Kek {
    /// Returns a fresh random subject key with a fresh random key id.
    ///
    /// # Errors
    ///
    /// Returns [`SealError::Random`] when the operating system's random
    /// source fails.
    pub fn generate_key(&self) -> Result<SubjectKey, SealError> {
        let key = Zeroizing::new(<[u8; KEY_BYTES]>::try_generate().map_err(SealError::Random)?);
        Ok(SubjectKey {
            key_id: random_id()?,
            key,
            worklist: self.worklist_key(),
        })
    }

    /// The worklist index key derived from this key.
    fn worklist_key(&self) -> KeyBytes {
        Zeroizing::new(keyed_index(self.key.as_slice(), "", WORKLIST_INDEX_LABEL))
    }

    /// Returns the index of `value` for `column` under the worklist index
    /// key derived from this key: the index a sealed record's
    /// [`SubjectKey::deployment_index`] wrote.
    #[must_use]
    pub fn index(&self, column: &str, value: &[u8]) -> [u8; 32] {
        keyed_index(self.worklist_key().as_slice(), column, value)
    }

    /// Returns the key-encryption key `bytes` with the id `id`.
    ///
    /// # Errors
    ///
    /// Returns [`SealError::KeyLength`] for a key that is not 256 bits and
    /// [`SealError::EmptyId`] for an empty id.
    pub fn new(id: impl Into<String>, bytes: &[u8]) -> Result<Self, SealError> {
        let id = id.into();
        let key = key_bytes(&id, bytes)?;
        let wrap = LocalKeyWrap::new(id.clone())
            .with_version(KEK_VERSION, key.as_slice())
            .map_err(SealError::Wrap)?;
        Ok(Self { id, key, wrap })
    }

    /// Returns the key's id, which every wrapped key names.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Wraps `subject` under this key, as [`WRAP_ALGORITHM`] over its key id
    /// followed by the key.
    ///
    /// # Errors
    ///
    /// Returns [`SealError::Wrap`] when the key wrap refuses.
    pub fn wrap(&self, subject: &SubjectKey) -> Result<Vec<u8>, SealError> {
        // NOTE: RFC 5649 section 4.1 takes no additional data, so the key id is wrapped with the key.
        let mut plaintext = Vec::with_capacity(KEY_ID_BYTES + KEY_BYTES);
        plaintext.extend_from_slice(subject.key_id.as_bytes());
        plaintext.extend_from_slice(subject.key.as_slice());
        let wrapped = self
            .wrap
            .wrap(&DataKey::new(plaintext))
            .map_err(SealError::Wrap)?;
        Ok(wrapped.bytes)
    }

    /// Unwraps the key of `key_id` from `wrapped`, whose row names
    /// `algorithm`.
    ///
    /// # Errors
    ///
    /// Returns [`SealError::Algorithm`] for another algorithm,
    /// [`SealError::Open`] for a wrapped key that fails its integrity check
    /// or names another key id, and [`SealError::Wrap`] when the key wrap
    /// refuses otherwise.
    pub fn unwrap_key(
        &self,
        key_id: Uuid,
        algorithm: &str,
        wrapped: &[u8],
    ) -> Result<SubjectKey, SealError> {
        check_algorithm(WRAP_ALGORITHM, algorithm)?;
        let opened = self
            .wrap
            .unwrap(&Wrapped {
                key_id: self.id.clone(),
                version: KEK_VERSION,
                bytes: wrapped.to_vec(),
            })
            .map_err(|refused| match refused {
                KeyWrapError::Unwrap { .. } => SealError::Open,
                other => SealError::Wrap(other),
            })?;
        let Some((wrapped_id, key)) = opened.expose().split_at_checked(KEY_ID_BYTES) else {
            return Err(SealError::Open);
        };
        if wrapped_id != key_id.as_bytes() {
            return Err(SealError::Open);
        }
        Ok(SubjectKey {
            key_id,
            key: key_bytes(&key_id.to_string(), key)?,
            worklist: self.worklist_key(),
        })
    }
}

impl SubjectKey {
    /// Returns the HMAC-SHA-256 index of `value` for `column` under a key
    /// derived from this one, so an erasure that destroys the key leaves
    /// the index matching nothing.
    #[must_use]
    pub fn index(&self, column: &str, value: &[u8]) -> [u8; 32] {
        let derived = keyed_index(self.key.as_slice(), "subject index key", &[]);
        keyed_index(&derived, column, value)
    }

    /// Returns the index of `value` for `column` under the deployment's
    /// worklist index key, the same under every subject key of one
    /// key-encryption key ([`Kek::index`]).
    #[must_use]
    pub fn deployment_index(&self, column: &str, value: &[u8]) -> [u8; 32] {
        keyed_index(self.worklist.as_slice(), column, value)
    }

    /// Returns the key's random id, which every row it seals names.
    #[must_use]
    pub fn key_id(&self) -> Uuid {
        self.key_id
    }

    /// Seals `plaintext` for `column` (a `table.column` name).
    ///
    /// # Errors
    ///
    /// Returns [`SealError::Seal`] when AES-GCM refuses and
    /// [`SealError::Random`] when no nonce can be drawn.
    pub fn seal<'c>(
        &self,
        column: impl Into<Column<'c>>,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, SealError> {
        with_aad(self.key_id, column.into(), |aad| {
            seal_with(&self.key, aad, plaintext)
        })
    }

    /// Opens a value sealed for `column` whose row names `algorithm`.
    ///
    /// # Errors
    ///
    /// Returns [`SealError::Algorithm`] for another algorithm and
    /// [`SealError::Open`] for a value that does not open.
    pub fn open<'c>(
        &self,
        column: impl Into<Column<'c>>,
        algorithm: &str,
        stored: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, SealError> {
        check_algorithm(SEAL_ALGORITHM, algorithm)?;
        with_aad(self.key_id, column.into(), |aad| {
            open_with(&self.key, aad, stored)
        })
    }
}
