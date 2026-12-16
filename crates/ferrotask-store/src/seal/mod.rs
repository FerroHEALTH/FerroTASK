// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The keys that pseudonymise the subject (`docs/architecture.md` sections
//! 8.5, 25.9, 26.5 and 26.6).
//!
//! Every identifier that resolves to the subject is sealed with AES-256-GCM
//! under its EHR's own 256-bit key, and the stored form is the 12-byte
//! nonce, the ciphertext and the 16-byte tag. The additional data binds a
//! sealed value to its key id and to the column it belongs in, so a value
//! moved to another row or column does not open. A per-EHR key is stored
//! wrapped under the key-encryption key, which is never in the database,
//! through `ferrohealth-secret`'s `KeyWrap`: AES-256 key wrap with padding
//! (RFC 5649) over the key id followed by the key, so a wrapped key moved
//! to another row does not unwrap. The `subject_key` row is found by an
//! HMAC-SHA-256 of the EHR id under a lookup key. Every key is 256 bits, a
//! shorter one is refused, and key material is zeroed when it is dropped.
//! Every key, key id and nonce comes from the operating system's random
//! source, and a failure of that source is an error. AES-256 is Category 5
//! and HMAC-SHA-256 with a 256-bit key Category 1 or above (NIST IR 8547
//! section 4.1.3), so these stay post-quantum safe. No specification
//! governs this: our own design.

use aes_gcm::aead::common::getrandom;
use aes_gcm::aead::{Aead as _, Generate as _, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use ferrohealth_secret::key_wrap::{KeyWrapError, LocalKeyWrap};
use hmac::{Hmac, KeyInit, Mac as _};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

mod keys;

/// The length of every key: 256 bits.
pub const KEY_BYTES: usize = 32;

/// The algorithm id of a sealed value.
pub const SEAL_ALGORITHM: &str = "aes-256-gcm";

/// The algorithm id of a wrapped key: AES-256 key wrap with padding
/// (RFC 5649, NIST SP 800-38F KWP).
pub const WRAP_ALGORITHM: &str = "aes-256-kwp";

/// The one version of a key-encryption key: a rotation is a new key id
/// (`docs/architecture.md` section 25.9).
const KEK_VERSION: u32 = 1;

/// The algorithm id of an EHR index and of a keyed worklist index.
pub const INDEX_ALGORITHM: &str = "hmac-sha-256";

/// The algorithm id of a worklist index of a record kept in the clear.
pub const CLEAR_INDEX_ALGORITHM: &str = "sha-256";

/// The label the worklist index key is derived from the key-encryption key
/// under.
const WORKLIST_INDEX_LABEL: &[u8] = b"ferrotask worklist index";

/// The nonce length of AES-GCM.
const NONCE_BYTES: usize = 12;

/// The tag length of AES-GCM.
const TAG_BYTES: usize = 16;

/// A key or sealed value that is refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SealError {
    /// A key is not 256 bits.
    #[error("key {id} is {found} bytes; every key is {KEY_BYTES}")]
    KeyLength {
        /// The key's id.
        id: String,
        /// Its length.
        found: usize,
    },
    /// A key id is empty.
    #[error("a key id is empty")]
    EmptyId,
    /// Two keys share an id.
    #[error("key id {id} is used twice")]
    DuplicateId {
        /// The id.
        id: String,
    },
    /// A sealed value or wrapped key names an algorithm this build does not
    /// accept.
    #[error("the algorithm {found} is not accepted")]
    Algorithm {
        /// The algorithm the row names.
        found: String,
    },
    /// No configured key has the id a row names.
    #[error("no configured key has the id {id}")]
    UnknownKey {
        /// The id.
        id: String,
    },
    /// A sealed value or wrapped key does not open: altered, under another
    /// key, or moved from another row or column.
    #[error("a sealed value does not open")]
    Open,
    /// AES-GCM refused to seal.
    #[error("a value could not be sealed")]
    Seal,
    /// The key-encryption key refused to wrap or unwrap a key.
    #[error("the key-encryption key refused")]
    Wrap(#[source] KeyWrapError),
    /// The operating system's random source failed, so no key, key id or
    /// nonce could be drawn.
    #[error("the operating system's random source failed")]
    Random(#[source] getrandom::Error),
}

/// A secret of [`KEY_BYTES`], zeroed on drop.
type KeyBytes = Zeroizing<[u8; KEY_BYTES]>;

/// Reads `bytes` as a 256-bit key with the id `id`.
fn key_bytes(id: &str, bytes: &[u8]) -> Result<KeyBytes, SealError> {
    if id.is_empty() {
        return Err(SealError::EmptyId);
    }
    let array: [u8; KEY_BYTES] =
        bytes
            .try_into()
            .map_err(|_wrong_length| SealError::KeyLength {
                id: id.to_owned(),
                found: bytes.len(),
            })?;
    Ok(Zeroizing::new(array))
}

/// Seals `plaintext` under `key` with the additional data `aad`, under a
/// fresh random nonce.
fn seal_with(key: &KeyBytes, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
    let cipher =
        Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_bad_length| SealError::Seal)?;
    let nonce = Nonce::try_generate().map_err(SealError::Random)?;
    let sealed = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_refused| SealError::Seal)?;
    let mut stored = Vec::with_capacity(NONCE_BYTES + sealed.len());
    stored.extend_from_slice(&nonce);
    stored.extend(sealed);
    Ok(stored)
}

/// Opens `stored` under `key` with the additional data `aad`.
fn open_with(key: &KeyBytes, aad: &[u8], stored: &[u8]) -> Result<Zeroizing<Vec<u8>>, SealError> {
    if stored.len() < NONCE_BYTES + TAG_BYTES {
        return Err(SealError::Open);
    }
    let (nonce, sealed) = stored.split_at(NONCE_BYTES);
    let nonce = Nonce::try_from(nonce).map_err(|_bad_length| SealError::Open)?;
    let cipher =
        Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_bad_length| SealError::Open)?;
    cipher
        .decrypt(&nonce, Payload { msg: sealed, aad })
        .map(Zeroizing::new)
        .map_err(|_does_not_open| SealError::Open)
}

/// Checks that a row names the algorithm `expected`.
fn check_algorithm(expected: &str, found: &str) -> Result<(), SealError> {
    if found == expected {
        Ok(())
    } else {
        Err(SealError::Algorithm {
            found: found.to_owned(),
        })
    }
}

/// The column a sealed value belongs to, with the parts of its row that
/// bind it there: `table.column`, then each part after a `/`.
#[derive(Debug, Clone, Copy)]
pub struct Column<'a> {
    name: &'a str,
    parts: [Option<Part<'a>>; 2],
}

/// One part of the row a sealed value is bound to.
#[derive(Debug, Clone, Copy)]
enum Part<'a> {
    /// A row id, written as its hyphenated lowercase text.
    Id(Uuid),
    /// A name, such as a context variable's.
    Text(&'a str),
}

impl<'a> Column<'a> {
    /// The column `name` itself.
    #[must_use]
    pub const fn new(name: &'a str) -> Self {
        Self {
            name,
            parts: [None, None],
        }
    }

    /// The column `name` of the row `id`.
    #[must_use]
    pub const fn row(name: &'a str, id: Uuid) -> Self {
        Self {
            name,
            parts: [Some(Part::Id(id)), None],
        }
    }

    /// The column `name` of the value `text` in the row `id`.
    #[must_use]
    pub const fn named(name: &'a str, text: &'a str, id: Uuid) -> Self {
        Self {
            name,
            parts: [Some(Part::Text(text)), Some(Part::Id(id))],
        }
    }
}

impl<'a> From<&'a str> for Column<'a> {
    fn from(name: &'a str) -> Self {
        Self::new(name)
    }
}

/// The additional data most sealed values fit in without a heap buffer.
const AAD_STACK: usize = 160;

/// Calls `f` with the additional data of a value sealed under `key_id` for
/// `column`: the key id's bytes, the column name and each part after a
/// `/`, built on the stack when it fits.
fn with_aad<R>(key_id: Uuid, column: Column<'_>, f: impl FnOnce(&[u8]) -> R) -> R {
    let mut ids = [[0_u8; uuid::fmt::Hyphenated::LENGTH]; 2];
    let mut pieces: [&[u8]; 6] = [
        key_id.as_bytes(),
        column.name.as_bytes(),
        &[],
        &[],
        &[],
        &[],
    ];
    for ((part, id), slots) in column
        .parts
        .iter()
        .zip(&mut ids)
        .zip(pieces.get_mut(2..).unwrap_or_default().chunks_mut(2))
    {
        let text: &[u8] = match part {
            Some(Part::Id(uuid)) => uuid.hyphenated().encode_lower(id).as_bytes(),
            Some(Part::Text(text)) => text.as_bytes(),
            None => continue,
        };
        if let [separator, value] = slots {
            *separator = b"/";
            *value = text;
        }
    }
    let length: usize = pieces.iter().map(|piece| piece.len()).sum();
    let mut stack = [0_u8; AAD_STACK];
    match stack.get_mut(..length) {
        Some(buffer) => {
            let mut rest: &mut [u8] = &mut *buffer;
            for piece in pieces {
                if let Some((head, tail)) =
                    std::mem::take(&mut rest).split_at_mut_checked(piece.len())
                {
                    head.copy_from_slice(piece);
                    rest = tail;
                }
            }
            f(buffer)
        }
        None => f(&pieces.concat()),
    }
}

/// Returns a random version 4 UUID from the operating system's random
/// source, the form of every id the store mints.
///
/// # Errors
///
/// Returns [`SealError::Random`] when the operating system's random source
/// fails.
pub fn random_id() -> Result<Uuid, SealError> {
    let id = <[u8; 16]>::try_generate().map_err(SealError::Random)?;
    Ok(uuid::Builder::from_random_bytes(id).into_uuid())
}

/// Mints the random version 4 UUIDs of one step from one 256-bit seed drawn
/// from the operating system's random source, so only that draw can fail.
pub struct IdSource {
    seed: KeyBytes,
    counter: u64,
}

impl std::fmt::Debug for IdSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdSource")
            .field("counter", &self.counter)
            .finish_non_exhaustive()
    }
}

impl IdSource {
    /// Returns a source over a fresh random seed.
    ///
    /// # Errors
    ///
    /// Returns [`SealError::Random`] when the operating system's random
    /// source fails.
    pub fn new() -> Result<Self, SealError> {
        Ok(Self {
            seed: Zeroizing::new(<[u8; KEY_BYTES]>::try_generate().map_err(SealError::Random)?),
            counter: 0,
        })
    }

    /// Returns the next id, the HMAC-SHA-256 of the next counter value under
    /// the seed.
    ///
    /// # Panics
    ///
    /// Never: HMAC takes a key of any length.
    // NOTE: NIST SP 800-108r1 section 4.1, HMAC-SHA-256 as the PRF in counter mode.
    #[expect(
        clippy::expect_used,
        reason = "HMAC takes a key of any length (RFC 2104 section 2), so new_from_slice never fails"
    )]
    pub fn next_id(&mut self) -> Uuid {
        self.counter = self.counter.wrapping_add(1);
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(self.seed.as_slice())
            .expect("an HMAC key of any length should be accepted");
        mac.update(&self.counter.to_be_bytes());
        let mut id = [0_u8; 16];
        for (byte, drawn) in id.iter_mut().zip(mac.finalize().into_bytes()) {
            *byte = drawn;
        }
        uuid::Builder::from_random_bytes(id).into_uuid()
    }
}

/// HMAC-SHA-256 under `key` of `column`, a zero byte and `value`.
#[expect(
    clippy::expect_used,
    reason = "HMAC takes a key of any length (RFC 2104 section 2), so new_from_slice never fails"
)]
fn keyed_index(key: &[u8], column: &str, value: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key)
        .expect("an HMAC key of any length should be accepted");
    mac.update(column.as_bytes());
    mac.update(&[0]);
    mac.update(value);
    mac.finalize().into_bytes().into()
}

/// Returns the worklist index of `value` for `column` in a record kept in
/// the clear: SHA-256 of the column, a zero byte and the value, which hides
/// nothing the clear record does not show.
#[must_use]
pub fn clear_index(column: &str, value: &[u8]) -> [u8; 32] {
    use sha2::Digest as _;
    let mut digest = Sha256::new();
    digest.update(column.as_bytes());
    digest.update([0]);
    digest.update(value);
    digest.finalize().into()
}

/// One EHR's key, which seals every identifier that resolves to it, with
/// the deployment's worklist index key it was opened beside.
pub struct SubjectKey {
    key_id: Uuid,
    key: KeyBytes,
    worklist: KeyBytes,
}

impl std::fmt::Debug for SubjectKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubjectKey")
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

/// The length of a subject key's id at the head of its wrapped plaintext.
const KEY_ID_BYTES: usize = 16;

/// A key-encryption key, held outside the store and its backups, which
/// wraps the subject keys through `ferrohealth-secret`'s [`LocalKeyWrap`].
pub struct Kek {
    id: String,
    key: KeyBytes,
    wrap: LocalKeyWrap,
}

impl std::fmt::Debug for Kek {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kek")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// A lookup key: the HMAC key an EHR id is indexed under.
pub struct LookupKey {
    id: String,
    key: KeyBytes,
}

impl std::fmt::Debug for LookupKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LookupKey")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Every retained lookup key; the store's `lookup_key` row names the
/// current one.
#[derive(Debug, Default)]
pub struct LookupKeys {
    keys: Vec<LookupKey>,
}

#[cfg(test)]
mod tests {
    use super::{
        Column, IdSource, Kek, LookupKey, LookupKeys, SealError, SubjectKey, clear_index, with_aad,
    };
    use uuid::Uuid;

    /// The additional data as the key id's bytes and `text`.
    fn joined(key_id: Uuid, text: &str) -> Vec<u8> {
        [key_id.as_bytes().as_slice(), text.as_bytes()].concat()
    }

    #[test]
    fn a_column_s_additional_data_is_its_name_and_row_after_the_key_id() {
        let (key_id, row) = (Uuid::from_u128(0xa1), Uuid::from_u128(0xb2));
        let variable = "lactate".repeat(30);
        let cases = [
            (
                Column::new("subject_key.wrapped_key"),
                "subject_key.wrapped_key".to_owned(),
            ),
            (
                Column::row("item_execution.record", row),
                format!("item_execution.record/{row}"),
            ),
            (
                Column::named("context_value.record", "lactate", row),
                format!("context_value.record/lactate/{row}"),
            ),
            (
                Column::named("context_value.record", &variable, row),
                format!("context_value.record/{variable}/{row}"),
            ),
        ];
        for (column, text) in cases {
            assert_eq!(
                joined(key_id, &text),
                with_aad(key_id, column, <[u8]>::to_vec),
                "{text}"
            );
        }
    }

    fn test_kek() -> Kek {
        Kek::new("kek-test", &[0x4b; 32]).unwrap()
    }

    #[test]
    fn a_worklist_index_is_one_per_deployment_and_a_subject_index_one_per_key() {
        let kek = test_kek();
        let (one, two) = (kek.generate_key().unwrap(), kek.generate_key().unwrap());
        assert_eq!(kek.index("c", b"v"), one.deployment_index("c", b"v"));
        assert_eq!(
            one.deployment_index("c", b"v"),
            two.deployment_index("c", b"v")
        );
        assert_ne!(kek.index("c", b"v"), kek.index("d", b"v"));
        assert_ne!(one.index("c", b"v"), two.index("c", b"v"));
        assert_ne!(one.index("c", b"v"), one.deployment_index("c", b"v"));
        let other = Kek::new("kek-other", &[0x4c; 32]).unwrap();
        assert_ne!(kek.index("c", b"v"), other.index("c", b"v"));
        assert_ne!(clear_index("c", b"v"), kek.index("c", b"v"));
        assert_eq!(clear_index("c", b"v"), clear_index("c", b"v"));
    }

    #[test]
    fn a_sealed_value_opens_under_its_key_and_column_only() {
        let key = test_kek().generate_key().unwrap();
        let sealed = key
            .seal("work_plan_execution.record_sealed", b"ehr-1")
            .unwrap();
        assert!(sealed.len() > 28, "the nonce, the ciphertext and the tag");
        assert_eq!(
            b"ehr-1".as_slice(),
            key.open("work_plan_execution.record_sealed", "aes-256-gcm", &sealed)
                .unwrap()
                .as_slice()
        );
        assert!(matches!(
            key.open(
                "commit_point.composition_uid_sealed",
                "aes-256-gcm",
                &sealed
            ),
            Err(SealError::Open)
        ));
        assert!(matches!(
            test_kek().generate_key().unwrap().open(
                "work_plan_execution.record_sealed",
                "aes-256-gcm",
                &sealed
            ),
            Err(SealError::Open)
        ));
        assert!(matches!(
            key.open("work_plan_execution.record_sealed", "aes-128-gcm", &sealed),
            Err(SealError::Algorithm { .. })
        ));
    }

    #[test]
    fn a_wrapped_key_unwraps_under_its_key_id_only() {
        let kek = Kek::new("kek-1", &[7; 32]).unwrap();
        let subject = test_kek().generate_key().unwrap();
        let wrapped = kek.wrap(&subject).unwrap();
        let sealed = subject.seal("subject_key.ehr_id_sealed", b"ehr-2").unwrap();
        let unwrapped = kek
            .unwrap_key(subject.key_id(), "aes-256-kwp", &wrapped)
            .unwrap();
        assert_eq!(
            b"ehr-2".as_slice(),
            unwrapped
                .open("subject_key.ehr_id_sealed", "aes-256-gcm", &sealed)
                .unwrap()
                .as_slice()
        );
        let other = test_kek().generate_key().unwrap();
        assert!(matches!(
            kek.unwrap_key(other.key_id(), "aes-256-kwp", &wrapped),
            Err(SealError::Open)
        ));
        assert!(matches!(
            Kek::new("kek-2", &[8; 32]).unwrap().unwrap_key(
                subject.key_id(),
                "aes-256-kwp",
                &wrapped
            ),
            Err(SealError::Open)
        ));
    }

    /// The wrapped form of [`known_subject`] under the key `[7; 32]`.
    const PINNED_WRAP: &str = "bbf4e740ae983e5d44e293d53b886ed3d898a7871b06a8f7f9316efa1857ff2d\
                               521cad5a8db20426bebfc68a251137d2270e983aa196ebb9";

    /// The subject key both known-answer cases hold.
    fn known_subject() -> SubjectKey {
        SubjectKey {
            key_id: Uuid::from_bytes([0x22; 16]),
            key: zeroize::Zeroizing::new([0x11; 32]),
            worklist: zeroize::Zeroizing::new([0x33; 32]),
        }
    }

    // The value was written by the aes-gcm 0.10.3 build.
    #[test]
    fn a_value_sealed_by_the_aes_gcm_0_10_build_still_opens() {
        let subject = known_subject();
        let sealed =
            hex::decode("235fc98c2aebc11f310d3f138ef9811677a1c11942f6b1bb984082cd16c4af32edef88")
                .unwrap();
        assert_eq!(
            b"ehr-kat".as_slice(),
            subject
                .open("plan_instance.ehr_id_sealed", "aes-256-gcm", &sealed)
                .unwrap()
                .as_slice()
        );
    }

    // RFC 5649 key wrap is deterministic, so the stored form of one key under
    // one key-encryption key is fixed.
    #[test]
    fn a_wrapped_key_has_its_pinned_rfc_5649_form_and_unwraps_from_it() {
        let subject = known_subject();
        let kek = Kek::new("kek-1", &[7; 32]).unwrap();
        let wrapped = kek.wrap(&subject).unwrap();
        assert_eq!(hex::decode(PINNED_WRAP).unwrap(), wrapped);
        let unwrapped = kek
            .unwrap_key(subject.key_id(), "aes-256-kwp", &wrapped)
            .unwrap();
        assert_eq!([0x11; 32], *unwrapped.key);
    }

    #[test]
    fn a_key_wrapped_under_one_key_encryption_key_does_not_unwrap_under_another() {
        let subject = known_subject();
        let wrapped = Kek::new("kek-1", &[7; 32]).unwrap().wrap(&subject).unwrap();
        assert!(matches!(
            Kek::new("kek-1", &[8; 32]).unwrap().unwrap_key(
                subject.key_id(),
                "aes-256-kwp",
                &wrapped
            ),
            Err(SealError::Open)
        ));
    }

    #[test]
    fn a_wrapped_key_under_another_algorithm_id_is_refused() {
        let subject = known_subject();
        let kek = Kek::new("kek-1", &[7; 32]).unwrap();
        let wrapped = kek.wrap(&subject).unwrap();
        assert!(matches!(
            kek.unwrap_key(subject.key_id(), "aes-256-gcm", &wrapped),
            Err(SealError::Algorithm { .. })
        ));
    }

    #[test]
    fn every_seal_draws_a_fresh_nonce_and_every_key_a_fresh_id() {
        let key = test_kek().generate_key().unwrap();
        let first = key
            .seal("work_plan_execution.record_sealed", b"ehr-1")
            .unwrap();
        let second = key
            .seal("work_plan_execution.record_sealed", b"ehr-1")
            .unwrap();
        assert_ne!(first[..12], second[..12], "a nonce is never reused");
        let other = test_kek().generate_key().unwrap();
        assert_ne!(key.key_id(), other.key_id());
        assert_ne!(*key.key, *other.key);
    }

    #[test]
    fn an_id_source_mints_distinct_version_4_ids_and_another_seed_others() {
        let mut ids = IdSource::new().unwrap();
        let first = ids.next_id();
        let second = ids.next_id();
        assert_ne!(first, second);
        assert_eq!(Some(uuid::Version::Random), first.get_version());
        assert_eq!(uuid::Variant::RFC4122, first.get_variant());
        assert_ne!(first, IdSource::new().unwrap().next_id());
    }

    #[test]
    fn a_key_shorter_than_256_bits_is_refused() {
        assert!(matches!(
            Kek::new("kek", &[1; 31]),
            Err(SealError::KeyLength { found: 31, .. })
        ));
        assert!(matches!(
            LookupKey::new("lookup", &[1; 16]),
            Err(SealError::KeyLength { found: 16, .. })
        ));
        assert!(matches!(Kek::new("", &[1; 32]), Err(SealError::EmptyId)));
    }

    #[test]
    fn an_ehr_is_indexed_under_every_retained_lookup_key() {
        let ring = LookupKeys::new(vec![
            LookupKey::new("old", &[1; 32]).unwrap(),
            LookupKey::new("new", &[2; 32]).unwrap(),
        ])
        .unwrap();
        let indexes = ring.indexes("ehr-3");
        assert_eq!(2, indexes.len(), "one index per key");
        assert_ne!(indexes[0], indexes[1], "the keys index differently");
        assert_eq!(
            indexes[1],
            ring.get("new").unwrap().index("ehr-3").to_vec(),
            "an index is stable"
        );
        assert!(matches!(
            ring.get("gone"),
            Err(SealError::UnknownKey { .. })
        ));
        assert!(matches!(
            LookupKeys::new(vec![
                LookupKey::new("a", &[1; 32]).unwrap(),
                LookupKey::new("a", &[2; 32]).unwrap()
            ]),
            Err(SealError::DuplicateId { .. })
        ));
    }
}
