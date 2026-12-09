// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[terminology]` section: the versioned mapping from openEHR
//! terminology ids to FHIR system URIs, and the translation switch.
//!
//! With no entry the mapping is the engine's shipped defaults. An entry adds
//! a terminology id the defaults do not name, such as NPU, or replaces a
//! default, and a mapping with entries names its own `version`, which every
//! compiled program and decision record carries (`docs/architecture.md`
//! section 5.4). No specification governs this: our own design.

use std::collections::BTreeMap;

use ferrotask_engine::terminology::mapping::{MappingError, SystemEntry, SystemMapping};
use serde::{Deserialize, Serialize};

use crate::config::error::Error;

/// The `[terminology]` section as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminologySection {
    /// The version of a mapping that adds or replaces an entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Whether a value in a terminology the gt-code does not bind is
    /// translated with `ConceptMap/$translate`; off by default.
    pub translate: bool,
    /// The entries, keyed by openEHR terminology id
    /// (`[terminology.systems.NPU]`).
    pub systems: BTreeMap<String, SystemSection>,
}

/// One `[terminology.systems.<id>]` entry.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SystemSection {
    /// The FHIR system URI.
    pub uri: String,
    /// The code URI prefixes: a binding URI under one names the code the
    /// rest spells.
    pub code_prefixes: Vec<String>,
}

/// The `[terminology]` section, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminologySettings {
    /// The mapping every guideline compiles against.
    pub mapping: SystemMapping,
    /// Whether a value in another terminology is translated.
    pub translate: bool,
}

impl TerminologySection {
    /// Resolves the mapping.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] naming `terminology.version` for entries with
    /// no version of their own, and `terminology.systems` for an entry that
    /// maps `local` or names an empty URI.
    pub fn resolve(&self) -> Result<TerminologySettings, Error> {
        let entries = self
            .systems
            .iter()
            .map(|(id, entry)| {
                let system = entry
                    .code_prefixes
                    .iter()
                    .fold(SystemEntry::new(entry.uri.clone()), |system, prefix| {
                        system.with_code_prefix(prefix.clone())
                    });
                (id.clone(), system)
            })
            .collect();
        let mapping = SystemMapping::deployed(self.version.as_deref(), entries).map_err(|error| {
            let (key, rule) = match error {
                MappingError::Unversioned => (
                    "terminology.version",
                    "a mapping that adds or replaces an entry names its own version, and a version needs an entry",
                ),
                MappingError::ShippedVersion => (
                    "terminology.version",
                    "a changed mapping cannot carry the shipped version",
                ),
                MappingError::Local => (
                    "terminology.systems",
                    "local names the artefact's own terminology and is not mapped",
                ),
                _ => ("terminology.systems", "every entry names a system URI"),
            };
            Error::Value {
                key: key.to_owned(),
                rule,
            }
        })?;
        Ok(TerminologySettings {
            mapping,
            translate: self.translate,
        })
    }
}
