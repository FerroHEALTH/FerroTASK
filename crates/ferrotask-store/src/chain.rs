// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The history's hash chain (`docs/architecture.md` sections 8.4 and 26).
//!
//! Each instance's history rows form one chain. A row's `chain_hash` is the
//! hash, under the algorithm the row names, of its frame: the fields below,
//! in this order, integers big-endian, a string as its `u32` byte length and
//! its UTF-8 bytes, an optional field as one byte 0 when absent or 1 and the
//! value when present.
//!
//! 1. the hash algorithm id, a string;
//! 2. the instance id, its 16 bytes in RFC 9562 order;
//! 3. the sequence number, an `i64`;
//! 4. the previous row's chain hash, 32 bytes, all zero at [`ORIGIN`];
//! 5. the event kind, a string;
//! 6. the recording instant, an `i64` of microseconds since the Unix epoch;
//! 7. the artefact kind, a string;
//! 8. the data category, a string;
//! 9. the key id, optional, 16 bytes;
//! 10. the seal algorithm, an optional string;
//! 11. the body as stored, its `u64` byte length and its bytes.
//!
//! The body is hashed as stored, the ciphertext for a sealed row, so a row
//! whose key an erasure destroyed still verifies. Every writer and verifier
//! of the history uses [`hash`] and [`verify`]. No specification governs
//! the frame: our own design.

use sha2::{Digest as _, Sha256};

/// The length of a chain hash in bytes.
pub const HASH_LEN: usize = 32;

/// The sequence number of a chain's first row, which is the `sequence` of
/// the first event of a PROC 2.0.0 history.
// NOTE: PROC 2.0.0 draft, "History model, Rules" rule 1: the sequence starts at 1 with no gap.
pub const ORIGIN: i64 = 1;

/// A hash algorithm a chain row may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlgorithm {
    /// SHA-256, `sha-256`.
    Sha256,
}

impl HashAlgorithm {
    /// Returns the id a row stores.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Sha256 => "sha-256",
        }
    }

    /// Returns the algorithm `id` names, or `None` when this build does not
    /// accept it.
    #[must_use]
    pub fn named(id: &str) -> Option<Self> {
        [Self::Sha256]
            .into_iter()
            .find(|algorithm| algorithm.id() == id)
    }
}

/// One row of a chain, as hashed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Link<'a> {
    /// The hash algorithm id the row names.
    pub hash_algorithm: &'a str,
    /// The instance whose chain the row belongs to.
    pub instance_id: [u8; 16],
    /// The row's sequence number, [`ORIGIN`] for the first row.
    pub seq: i64,
    /// The previous row's chain hash, none at [`ORIGIN`].
    pub prev_hash: Option<[u8; HASH_LEN]>,
    /// The event kind.
    pub event_kind: &'a str,
    /// The recording instant, in microseconds since the Unix epoch.
    pub recorded_at_micros: i64,
    /// The kind of the artefact whose event it records (`gdl2`, `tp`).
    pub artefact_kind: &'a str,
    /// The data category its retention follows.
    pub data_category: &'a str,
    /// The id of the EHR key the body is sealed under.
    pub key_id: Option<[u8; 16]>,
    /// The algorithm the body is sealed with.
    pub seal_algorithm: Option<&'a str>,
    /// The body as stored.
    pub body: &'a [u8],
}

impl std::fmt::Debug for Link<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("hash_algorithm", &self.hash_algorithm)
            .field("seq", &self.seq)
            .field("event_kind", &self.event_kind)
            .finish_non_exhaustive()
    }
}

/// A chain that does not verify, or a row that cannot be hashed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChainError {
    /// The row names a hash algorithm this build does not accept.
    #[error("history row {seq} names a hash algorithm this build does not accept")]
    UnknownAlgorithm {
        /// The row's sequence number.
        seq: i64,
    },
    /// A string or the body is longer than its length field holds.
    #[error("history row {seq} has a field too long to frame")]
    TooLong {
        /// The row's sequence number.
        seq: i64,
        /// The length that does not fit.
        #[source]
        source: std::num::TryFromIntError,
    },
    /// The row's sequence does not follow the one before it, or the chain
    /// does not start where it should: a row was removed.
    #[error("history row {found} is where row {expected} belongs")]
    Gap {
        /// The sequence number the chain needs here.
        expected: i64,
        /// The sequence number found.
        found: i64,
    },
    /// The row's previous hash is not the chain hash before it.
    #[error("history row {seq} does not name the hash of the row before it")]
    Broken {
        /// The row's sequence number.
        seq: i64,
    },
    /// The row's stored hash is not the hash of its frame: it was altered.
    #[error("history row {seq} was altered")]
    Altered {
        /// The row's sequence number.
        seq: i64,
    },
    /// No row follows the anchor the chain starts after.
    #[error("no history row follows the anchor")]
    Empty,
}

fn put_str(frame: &mut Vec<u8>, value: &str, seq: i64) -> Result<(), ChainError> {
    let length =
        u32::try_from(value.len()).map_err(|source| ChainError::TooLong { seq, source })?;
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(value.as_bytes());
    Ok(())
}

/// Returns the frame of `link` that [`hash`] hashes.
///
/// # Errors
///
/// Returns [`ChainError::TooLong`] when a string or the body does not fit
/// its length field.
pub fn frame(link: &Link<'_>) -> Result<Vec<u8>, ChainError> {
    let seq = link.seq;
    let mut frame = Vec::with_capacity(link.body.len().saturating_add(160));
    put_str(&mut frame, link.hash_algorithm, seq)?;
    frame.extend_from_slice(&link.instance_id);
    frame.extend_from_slice(&seq.to_be_bytes());
    frame.extend_from_slice(&link.prev_hash.unwrap_or([0; HASH_LEN]));
    put_str(&mut frame, link.event_kind, seq)?;
    frame.extend_from_slice(&link.recorded_at_micros.to_be_bytes());
    put_str(&mut frame, link.artefact_kind, seq)?;
    put_str(&mut frame, link.data_category, seq)?;
    match link.key_id {
        Some(key_id) => {
            frame.push(1);
            frame.extend_from_slice(&key_id);
        }
        None => frame.push(0),
    }
    match link.seal_algorithm {
        Some(seal) => {
            frame.push(1);
            put_str(&mut frame, seal, seq)?;
        }
        None => frame.push(0),
    }
    let length =
        u64::try_from(link.body.len()).map_err(|source| ChainError::TooLong { seq, source })?;
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(link.body);
    Ok(frame)
}

/// Returns the chain hash of `link` under the algorithm it names.
///
/// # Errors
///
/// Returns [`ChainError::UnknownAlgorithm`] when this build does not accept
/// the algorithm, and [`ChainError::TooLong`] when the row cannot be framed.
pub fn hash(link: &Link<'_>) -> Result<[u8; HASH_LEN], ChainError> {
    let algorithm = HashAlgorithm::named(link.hash_algorithm)
        .ok_or(ChainError::UnknownAlgorithm { seq: link.seq })?;
    let frame = frame(link)?;
    Ok(match algorithm {
        HashAlgorithm::Sha256 => Sha256::digest(&frame).into(),
    })
}

/// Where a chain starts: at [`ORIGIN`], or after the signed anchor of a
/// deleted segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// The chain is whole and starts at [`ORIGIN`].
    Origin,
    /// The chain starts right after an anchor's range.
    After {
        /// The last sequence number the anchor covers.
        last_seq: i64,
        /// The chain hash at the cut, the anchor's head hash.
        head_hash: [u8; HASH_LEN],
    },
}

/// A row as stored, with the hash it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredLink<'a> {
    /// The row's fields.
    pub link: Link<'a>,
    /// The chain hash the row stores.
    pub chain_hash: [u8; HASH_LEN],
}

/// Verifies `rows`, one instance's chain in sequence order, from `start`,
/// and returns the head: the last row's sequence number and chain hash.
///
/// # Errors
///
/// Returns [`ChainError::UnknownAlgorithm`] for a row whose algorithm this
/// build does not accept, [`ChainError::Gap`] for a missing row,
/// [`ChainError::Broken`] for a previous hash that is not the one before,
/// [`ChainError::Altered`] for a row whose hash is not its own, and
/// [`ChainError::Empty`] when no row follows an anchor.
pub fn verify(
    rows: &[StoredLink<'_>],
    start: Start,
) -> Result<Option<(i64, [u8; HASH_LEN])>, ChainError> {
    let (mut expected, mut prev) = match start {
        Start::Origin => (ORIGIN, None),
        Start::After {
            last_seq,
            head_hash,
        } => (
            last_seq.checked_add(1).ok_or(ChainError::Empty)?,
            Some(head_hash),
        ),
    };
    if rows.is_empty() {
        return match start {
            Start::Origin => Ok(None),
            Start::After { .. } => Err(ChainError::Empty),
        };
    }
    let mut head = None;
    for row in rows {
        let seq = row.link.seq;
        if seq != expected {
            return Err(ChainError::Gap {
                expected,
                found: seq,
            });
        }
        if row.link.prev_hash != prev {
            return Err(ChainError::Broken { seq });
        }
        if hash(&row.link)? != row.chain_hash {
            return Err(ChainError::Altered { seq });
        }
        prev = Some(row.chain_hash);
        head = Some((seq, row.chain_hash));
        expected = seq.checked_add(1).ok_or(ChainError::Gap {
            expected: seq,
            found: seq,
        })?;
    }
    Ok(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(seq: i64, prev: Option<[u8; 32]>, body: &'static [u8]) -> Link<'static> {
        Link {
            hash_algorithm: "sha-256",
            instance_id: [7; 16],
            seq,
            prev_hash: prev,
            event_kind: "task",
            recorded_at_micros: 1_765_000_000_000_000 + seq,
            artefact_kind: "tp",
            data_category: "default",
            key_id: None,
            seal_algorithm: None,
            body,
        }
    }

    fn chain(bodies: &[&'static [u8]]) -> Vec<StoredLink<'static>> {
        let mut rows: Vec<StoredLink<'static>> = Vec::new();
        for (seq, body) in bodies.iter().enumerate() {
            let prev = rows.last().map(|row| row.chain_hash);
            let link = link(i64::try_from(seq).unwrap() + ORIGIN, prev, body);
            rows.push(StoredLink {
                link,
                chain_hash: hash(&link).unwrap(),
            });
        }
        rows
    }

    #[test]
    fn the_frame_is_the_documented_byte_layout() {
        let link = Link {
            key_id: Some([9; 16]),
            seal_algorithm: Some("aes-256-gcm"),
            ..link(1, None, b"{}")
        };
        let mut expected = Vec::new();
        expected.extend_from_slice(&7u32.to_be_bytes());
        expected.extend_from_slice(b"sha-256");
        expected.extend_from_slice(&[7; 16]);
        expected.extend_from_slice(&1i64.to_be_bytes());
        expected.extend_from_slice(&[0; 32]);
        expected.extend_from_slice(&4u32.to_be_bytes());
        expected.extend_from_slice(b"task");
        expected.extend_from_slice(&1_765_000_000_000_001i64.to_be_bytes());
        expected.extend_from_slice(&2u32.to_be_bytes());
        expected.extend_from_slice(b"tp");
        expected.extend_from_slice(&7u32.to_be_bytes());
        expected.extend_from_slice(b"default");
        expected.push(1);
        expected.extend_from_slice(&[9; 16]);
        expected.push(1);
        expected.extend_from_slice(&11u32.to_be_bytes());
        expected.extend_from_slice(b"aes-256-gcm");
        expected.extend_from_slice(&2u64.to_be_bytes());
        expected.extend_from_slice(b"{}");
        assert_eq!(expected, frame(&link).unwrap());
        let digest: [u8; 32] = Sha256::digest(&expected).into();
        assert_eq!(digest, hash(&link).unwrap());
    }

    #[test]
    fn a_whole_chain_verifies_to_its_head() {
        let rows = chain(&[b"a", b"b", b"c"]);
        let head = verify(&rows, Start::Origin).unwrap();
        assert_eq!(Some((3, rows[2].chain_hash)), head);
        assert_eq!(None, verify(&[], Start::Origin).unwrap());
    }

    #[test]
    fn an_altered_row_is_detected() {
        let mut rows = chain(&[b"a", b"b", b"c"]);
        rows[1].link.body = b"B";
        assert_eq!(
            Err(ChainError::Altered { seq: 2 }),
            verify(&rows, Start::Origin)
        );
        let mut rows = chain(&[b"a", b"b"]);
        rows[0].link.recorded_at_micros += 1;
        assert_eq!(
            Err(ChainError::Altered { seq: 1 }),
            verify(&rows, Start::Origin)
        );
    }

    #[test]
    fn a_removed_row_is_detected() {
        let mut rows = chain(&[b"a", b"b", b"c"]);
        rows.remove(1);
        assert_eq!(
            Err(ChainError::Gap {
                expected: 2,
                found: 3
            }),
            verify(&rows, Start::Origin)
        );
        let mut rows = chain(&[b"a", b"b"]);
        rows.remove(0);
        assert_eq!(
            Err(ChainError::Gap {
                expected: 1,
                found: 2
            }),
            verify(&rows, Start::Origin)
        );
    }

    #[test]
    fn a_row_spliced_from_another_chain_is_detected() {
        let mut rows = chain(&[b"a", b"b", b"c"]);
        let other = chain(&[b"x", b"y"]);
        rows[1] = other[1];
        assert_eq!(
            Err(ChainError::Broken { seq: 2 }),
            verify(&rows, Start::Origin)
        );
    }

    #[test]
    fn a_chain_after_an_anchor_verifies_from_its_head_hash() {
        let rows = chain(&[b"a", b"b", b"c", b"d"]);
        let kept = &rows[2..];
        let start = Start::After {
            last_seq: 2,
            head_hash: rows[1].chain_hash,
        };
        assert_eq!(Some((4, rows[3].chain_hash)), verify(kept, start).unwrap());
        let wrong = Start::After {
            last_seq: 2,
            head_hash: rows[0].chain_hash,
        };
        assert_eq!(Err(ChainError::Broken { seq: 3 }), verify(kept, wrong));
        let short = Start::After {
            last_seq: 1,
            head_hash: rows[0].chain_hash,
        };
        assert_eq!(
            Err(ChainError::Gap {
                expected: 2,
                found: 3
            }),
            verify(kept, short)
        );
        assert_eq!(Err(ChainError::Empty), verify(&[], start));
    }

    #[test]
    fn the_verifier_refuses_an_algorithm_it_does_not_accept() {
        let mut rows = chain(&[b"a", b"b"]);
        rows[1].link.hash_algorithm = "sha-384";
        assert_eq!(
            Err(ChainError::UnknownAlgorithm { seq: 2 }),
            verify(&rows, Start::Origin)
        );
        assert_eq!(
            Err(ChainError::UnknownAlgorithm { seq: 1 }),
            hash(&Link {
                hash_algorithm: "sha-1",
                ..link(1, None, b"a")
            })
        );
    }
}
