// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A settings document: every group in the store's schema.
//!
//! It serves a check that runs with no store (`ferrotask artefact check`, `docs/architecture.md`
//! section 25.11). No specification governs this: our own design.

use serde::Deserialize;

use crate::settings::snapshot::Snapshot;
use crate::settings::validate::{Context, Invalid, validate_all};
use ferrotask_operator_api::settings::SCHEMA_VERSION;
use ferrotask_operator_api::settings::schema::Groups;

/// A settings document as written: its schema version and every group
/// under `settings`, a missing group at its default.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema_version: i32,
    settings: Groups,
}

/// Why a settings document is refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DocumentError {
    /// The document is not JSON in the settings schema.
    #[error("the settings document does not read at {path}")]
    Shape {
        /// The path of the field that does not read.
        path: String,
    },
    /// The document is in a schema version this build does not know.
    #[error("the settings document is at schema version {0}, which this build does not know")]
    Version(i32),
    /// Groups break their schema.
    #[error("the settings document breaks the schema of {} group(s)", .0.len())]
    Invalid(Vec<Invalid>),
}

/// Reads `json` as a settings document and validates every group.
///
/// # Errors
///
/// Returns [`DocumentError`] for a document that does not read, an unknown
/// schema version or a group that breaks its schema.
pub fn read(json: &str, context: &Context<'_>) -> Result<Snapshot, DocumentError> {
    let mut deserializer = serde_json::Deserializer::from_str(json);
    let document: Document =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
            DocumentError::Shape {
                path: error.path().to_string(),
            }
        })?;
    if document.schema_version != SCHEMA_VERSION {
        return Err(DocumentError::Version(document.schema_version));
    }
    validate_all(&document.settings, context).map_err(DocumentError::Invalid)?;
    Ok(Snapshot::new(0, document.settings))
}
