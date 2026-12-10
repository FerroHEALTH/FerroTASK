// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The records the published-head sink holds, one JSON object per line.
//!
//! A record is a control-plane journal entry, a signed aggregate head (a
//! head checkpoint or a restore epoch), or the record that opens a segment.
//! Every byte field is lower-case hexadecimal and every time an integer
//! count of microseconds since the Unix epoch. No specification governs the
//! form: our own design (`docs/architecture.md` section 8.5).

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// One record of the sink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Record {
    /// A control-plane journal entry, as its outbox row holds it.
    Journal(JournalRecord),
    /// A signed aggregate head.
    Head(HeadRecord),
    /// The first record of a segment.
    Segment(SegmentRecord),
}

/// A control-plane journal entry, as `journal_outbox` holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JournalRecord {
    /// The gap-free sequence number.
    pub seq: i64,
    /// The previous entry's hash; none for the first entry.
    #[serde(with = "optional_hash")]
    pub prev_hash: Option<[u8; 32]>,
    /// The hash of `entry`.
    #[serde(with = "hex")]
    pub entry_hash: [u8; 32],
    /// The signed frame.
    #[serde(with = "hex")]
    pub entry: Vec<u8>,
    /// The `OpenPGP` v6 signature packet over `entry`.
    #[serde(with = "hex")]
    pub signature: Vec<u8>,
    /// The signing key's v6 fingerprint.
    #[serde(with = "hex")]
    pub key_id: [u8; 32],
    /// The signature's algorithm id.
    pub signature_algorithm: String,
    /// The algorithm of `entry_hash` and `prev_hash`.
    pub hash_algorithm: String,
}

/// Which signed aggregate head a [`HeadRecord`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadKind {
    /// A head checkpoint over every active chain head.
    Checkpoint,
    /// A restore epoch or its lost-instance record.
    RestoreEpoch,
}

/// A signed aggregate head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadRecord {
    /// Which head it is.
    pub head_kind: HeadKind,
    /// The signed frame.
    #[serde(with = "hex")]
    pub frame: Vec<u8>,
    /// The `OpenPGP` v6 signature packet over `frame`.
    #[serde(with = "hex")]
    pub signature: Vec<u8>,
    /// The signing key's v6 fingerprint.
    #[serde(with = "hex")]
    pub key_id: [u8; 32],
    /// The signature's algorithm id.
    pub signature_algorithm: String,
    /// The algorithm of `merkle_root`.
    pub hash_algorithm: String,
    /// The root the head names.
    #[serde(with = "hex")]
    pub merkle_root: [u8; 32],
}

/// The record that opens a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SegmentRecord {
    /// When the segment opened.
    #[serde(with = "micros")]
    pub opened_at: Timestamp,
    /// The object-lock retain-until date of every record in the segment.
    #[serde(with = "micros")]
    pub retain_until: Timestamp,
}

impl Record {
    /// Returns the record as one line of the sink, without its newline.
    ///
    /// # Errors
    ///
    /// Returns the serialisation failure, which a record of these types
    /// never meets.
    pub fn to_line(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Reads one line of the sink.
    ///
    /// # Errors
    ///
    /// Returns the failure for a line that is no record.
    pub fn from_line(line: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(line)
    }
}

/// A hash that may be absent, as hexadecimal or `null`.
mod optional_hash {
    use serde::{Deserialize as _, Deserializer, Serializer};

    #[expect(
        clippy::ref_option,
        reason = "serde's `with` hands the field by reference"
    )]
    pub(super) fn serialize<S: Serializer>(
        value: &Option<[u8; 32]>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(hash) => serializer.serialize_str(&hex::encode(hash)),
            None => serializer.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<[u8; 32]>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|text| {
                let mut hash = [0_u8; 32];
                hex::decode_to_slice(&text, &mut hash).map_err(serde::de::Error::custom)?;
                Ok(hash)
            })
            .transpose()
    }
}

/// A timestamp as microseconds since the Unix epoch.
mod micros {
    use jiff::Timestamp;
    use serde::{Deserialize as _, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        value: &Timestamp,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(value.as_microsecond())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Timestamp, D::Error> {
        Timestamp::from_microsecond(i64::deserialize(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::{HeadKind, HeadRecord, JournalRecord, Record, SegmentRecord};
    use jiff::Timestamp;

    fn journal() -> Record {
        Record::Journal(JournalRecord {
            seq: 2,
            prev_hash: Some([1; 32]),
            entry_hash: [2; 32],
            entry: b"{}".to_vec(),
            signature: vec![0xc2, 0x01],
            key_id: [3; 32],
            signature_algorithm: "openpgp-v6-id30".to_owned(),
            hash_algorithm: "sha-256".to_owned(),
        })
    }

    #[test]
    fn every_record_reads_back_as_it_was_written() {
        let records = [
            journal(),
            Record::Head(HeadRecord {
                head_kind: HeadKind::Checkpoint,
                frame: b"frame".to_vec(),
                signature: vec![0xc2],
                key_id: [4; 32],
                signature_algorithm: "openpgp-v6-id30".to_owned(),
                hash_algorithm: "sha-256".to_owned(),
                merkle_root: [5; 32],
            }),
            Record::Segment(SegmentRecord {
                opened_at: Timestamp::from_microsecond(1_000_001).unwrap(),
                retain_until: Timestamp::from_microsecond(2_000_002).unwrap(),
            }),
        ];
        for record in records {
            let line = record.to_line().unwrap();
            assert!(!line.contains(&b'\n'), "a record is one line");
            assert_eq!(record, Record::from_line(&line).unwrap());
        }
    }

    #[test]
    fn a_journal_record_names_its_kind_and_writes_hexadecimal() {
        let line = String::from_utf8(journal().to_line().unwrap()).unwrap();
        assert!(line.starts_with(r#"{"kind":"journal","seq":2,"prev_hash":"0101"#));
        assert!(line.contains(r#""entry":"7b7d""#));
    }

    #[test]
    fn an_unknown_field_or_kind_is_refused() {
        assert!(Record::from_line(br#"{"kind":"other"}"#).is_err());
        assert!(
            Record::from_line(br#"{"kind":"segment","opened_at":1,"retain_until":2,"extra":3}"#)
                .is_err()
        );
    }
}
