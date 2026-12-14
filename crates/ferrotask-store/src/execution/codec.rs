// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A record as the store keeps it: its canonical JSON, sealed under the
//! subject's key with the column and row as its associated data, or clear.
//! No specification governs the store: our own design.

use super::ExecutionError;

use uuid::Uuid;

use crate::seal::{SEAL_ALGORITHM, SubjectKey};

/// A record encoded for its row: clear, or sealed under a key.
pub(super) struct Encoded {
    pub(super) clear: Option<String>,
    pub(super) sealed: Option<Vec<u8>>,
    pub(super) key_id: Option<Uuid>,
    pub(super) seal_algorithm: Option<&'static str>,
}

pub(super) fn encode<T: serde::Serialize>(
    record: &T,
    sealed: bool,
    column: &str,
    id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Encoded, ExecutionError> {
    let json = serde_json::to_string(record)?;
    if !sealed {
        return Ok(Encoded {
            clear: Some(json),
            sealed: None,
            key_id: None,
            seal_algorithm: None,
        });
    }
    let key = key.ok_or(ExecutionError::Unsealed)?;
    Ok(Encoded {
        clear: None,
        sealed: Some(key.seal(&aad(column, id), json.as_bytes())?),
        key_id: Some(key.key_id()),
        seal_algorithm: Some(SEAL_ALGORITHM),
    })
}

/// The additional data of a sealed record: its column and its row's id, so
/// a sealed record opens only in the row it was written to.
pub(super) fn aad(column: &str, id: Uuid) -> String {
    format!("{column}/{id}")
}

/// A record's row as read: clear, or sealed under a key.
pub(super) struct Raw {
    pub(super) clear: Option<String>,
    pub(super) sealed: Option<Vec<u8>>,
    pub(super) key_id: Option<Uuid>,
    pub(super) seal_algorithm: Option<String>,
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(
    raw: Raw,
    column: &str,
    id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<T, ExecutionError> {
    match (raw.clear, raw.sealed, raw.key_id, raw.seal_algorithm) {
        (Some(clear), None, None, None) => Ok(serde_json::from_str(&clear)?),
        (None, Some(sealed), Some(key_id), Some(algorithm)) => {
            let key = key
                .filter(|key| key.key_id() == key_id)
                .ok_or(ExecutionError::Unsealed)?;
            let clear = key.open(&aad(column, id), &algorithm, &sealed)?;
            Ok(serde_json::from_slice(&clear)?)
        }
        _ => Err(ExecutionError::Inconsistent),
    }
}
