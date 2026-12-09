// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The versioned mapping from openEHR terminology ids to FHIR system URIs.
//!
//! The shipped defaults come from the FHIR R4 code system registry
//! (terminologies-systems.html, and icd.html for ICD-10), with the spellings
//! the GDL2 text and the corpus use as aliases. The registry names no URI
//! for NPU, so a deployment that binds NPU configures it, and a national
//! ICD-10 edition is never aliased to the WHO edition (`docs/architecture.md`
//! section 5.4).

use std::collections::BTreeMap;

/// The version of the shipped defaults, recorded by every compiled program
/// that uses them unchanged.
pub const SHIPPED_VERSION: &str = "ferrotask-1";

/// The shipped defaults: each terminology id with its FHIR system URI.
const SHIPPED: [(&str, &str); 8] = [
    ("SNOMED-CT", "http://snomed.info/sct"),
    ("SNOMED CT", "http://snomed.info/sct"),
    ("SNOMED_CT", "http://snomed.info/sct"),
    ("LOINC", "http://loinc.org"),
    ("ICD10", "http://hl7.org/fhir/sid/icd-10"),
    ("ICD-10", "http://hl7.org/fhir/sid/icd-10"),
    ("ATC", "http://www.whocc.no/atc"),
    ("local", LOCAL),
];

/// The system of the artefact's own terminology, resolved inside the
/// artefact and never sent to a server.
pub const LOCAL: &str = "local";

/// One terminology id's FHIR system and the code URI prefixes under it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SystemEntry {
    uri: String,
    code_prefixes: Vec<String>,
}

impl SystemEntry {
    /// Creates an entry for the system `uri` with no code URI prefix.
    #[must_use]
    pub fn new(uri: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            code_prefixes: Vec::new(),
        }
    }

    /// Adds a code URI prefix: a binding URI that starts with it names the
    /// code the rest of the URI spells, such as `http://who.int/icd10/id/`.
    #[must_use]
    pub fn with_code_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.code_prefixes.push(prefix.into());
        self
    }

    /// Returns the FHIR system URI.
    #[must_use]
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Returns the code URI prefixes.
    #[must_use]
    pub fn code_prefixes(&self) -> &[String] {
        &self.code_prefixes
    }
}

/// A deployment's mapping could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MappingError {
    /// The deployment changes the shipped defaults and names no version.
    #[error("a terminology mapping that adds or changes an entry names its own version")]
    Unversioned,
    /// The deployment names the shipped version for a changed mapping.
    #[error("a changed terminology mapping cannot carry the shipped version {SHIPPED_VERSION}")]
    ShippedVersion,
    /// An entry's URI is empty.
    #[error("the terminology id {id:?} maps to an empty system URI")]
    EmptyUri {
        /// The terminology id.
        id: String,
    },
    /// The deployment remaps the artefact's own terminology.
    #[error("the terminology id local names the artefact's own terminology and is not mapped")]
    Local,
    /// A code URI prefix would read a binding that is not a code URI as a
    /// code.
    #[error("code URI prefix {index} of the terminology id {id:?} {fault}")]
    CodePrefix {
        /// The terminology id.
        id: String,
        /// The prefix's position in the entry's `code_prefixes`.
        index: usize,
        /// What is wrong with it.
        fault: PrefixFault,
    },
    /// A code URI prefix overlaps a code URI prefix of another system, so one
    /// binding URI would name a code in both.
    #[error("code URI prefix {index} of the terminology id {id:?} overlaps a prefix of {other:?}")]
    CodePrefixOverlap {
        /// The terminology id.
        id: String,
        /// The prefix's position in the entry's `code_prefixes`.
        index: usize,
        /// The terminology id of the other system.
        other: String,
    },
}

/// Why a code URI prefix is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PrefixFault {
    /// The prefix is empty, so every URI would start with it.
    #[error("is empty")]
    Empty,
    /// The prefix is not an absolute `http`, `https` or `urn` URI.
    #[error("is not an absolute http, https or urn URI")]
    NotUri,
    /// The system URI starts with the prefix, so the system's implicit value
    /// sets would read as codes.
    #[error("covers the system URI")]
    CoversSystem,
    /// The prefix is itself an implicit value set or ECL form.
    #[error("is a value set URI form")]
    ValueSetForm,
}

/// Returns whether `code` is an absolute `http`, `https` or `urn` URI.
pub(crate) fn is_uri(code: &str) -> bool {
    ["http://", "https://", "urn:"]
        .iter()
        .any(|scheme| code.starts_with(scheme))
}

/// Returns what is wrong with the code URI prefix `prefix` of the system
/// `uri`, if anything.
fn prefix_fault(uri: &str, prefix: &str) -> Option<PrefixFault> {
    if prefix.is_empty() {
        Some(PrefixFault::Empty)
    } else if !is_uri(prefix) {
        Some(PrefixFault::NotUri)
    } else if uri.starts_with(prefix) {
        Some(PrefixFault::CoversSystem)
    } else if prefix.contains("?fhir_vs")
        || prefix
            .strip_prefix(uri)
            .is_some_and(|rest| rest.starts_with('?'))
    {
        Some(PrefixFault::ValueSetForm)
    } else {
        None
    }
}

/// Refuses a code URI prefix of `entries` that is malformed or overlaps a
/// prefix of another system.
fn check_prefixes(entries: &BTreeMap<String, SystemEntry>) -> Result<(), MappingError> {
    for (id, entry) in entries {
        for (index, prefix) in entry.code_prefixes.iter().enumerate() {
            if let Some(fault) = prefix_fault(&entry.uri, prefix) {
                return Err(MappingError::CodePrefix {
                    id: id.clone(),
                    index,
                    fault,
                });
            }
            let overlap = entries.iter().find(|(_, other)| {
                other.uri != entry.uri
                    && other.code_prefixes.iter().any(|theirs| {
                        theirs.starts_with(prefix.as_str()) || prefix.starts_with(theirs.as_str())
                    })
            });
            if let Some((other, _)) = overlap {
                return Err(MappingError::CodePrefixOverlap {
                    id: id.clone(),
                    index,
                    other: other.clone(),
                });
            }
        }
    }
    Ok(())
}

/// The versioned mapping from openEHR terminology ids to FHIR systems.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SystemMapping {
    version: String,
    systems: BTreeMap<String, SystemEntry>,
}

impl SystemMapping {
    /// Returns the shipped defaults at [`SHIPPED_VERSION`].
    #[must_use]
    pub fn shipped() -> Self {
        Self {
            version: SHIPPED_VERSION.to_owned(),
            systems: SHIPPED
                .iter()
                .map(|(id, uri)| ((*id).to_owned(), SystemEntry::new(*uri)))
                .collect(),
        }
    }

    /// Returns the shipped defaults with the deployment's `entries` added or
    /// put in place of a default, under the deployment's `version`.
    ///
    /// With no entry the mapping is the shipped one, and `version` may be
    /// absent or the shipped version.
    ///
    /// # Errors
    ///
    /// Returns [`MappingError::Unversioned`] when entries are given without a
    /// version, [`MappingError::ShippedVersion`] when they carry the shipped
    /// one, [`MappingError::EmptyUri`] for an entry with an empty URI,
    /// [`MappingError::Local`] for an entry that maps `local`, and
    /// [`MappingError::CodePrefix`] or [`MappingError::CodePrefixOverlap`]
    /// for a code URI prefix that is malformed or overlaps another system's.
    pub fn deployed(
        version: Option<&str>,
        entries: BTreeMap<String, SystemEntry>,
    ) -> Result<Self, MappingError> {
        let mut mapping = Self::shipped();
        if entries.is_empty() {
            return match version {
                None | Some(SHIPPED_VERSION) => Ok(mapping),
                Some(_) => Err(MappingError::Unversioned),
            };
        }
        let version = match version {
            None => return Err(MappingError::Unversioned),
            Some(SHIPPED_VERSION) => return Err(MappingError::ShippedVersion),
            Some(version) => version,
        };
        check_prefixes(&entries)?;
        for (id, entry) in entries {
            if id == LOCAL {
                return Err(MappingError::Local);
            }
            if entry.uri.is_empty() {
                return Err(MappingError::EmptyUri { id });
            }
            mapping.systems.insert(id, entry);
        }
        version.clone_into(&mut mapping.version);
        Ok(mapping)
    }

    /// Returns the version every compiled program and decision record
    /// carries.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Returns the entry of the terminology id `id`, matched exactly.
    #[must_use]
    pub fn entry(&self, id: &str) -> Option<&SystemEntry> {
        self.systems.get(id)
    }

    /// Returns the FHIR system URI of the terminology id `id`.
    #[must_use]
    pub fn system(&self, id: &str) -> Option<&str> {
        self.entry(id).map(SystemEntry::uri)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{MappingError, PrefixFault, SHIPPED_VERSION, SystemEntry, SystemMapping};

    #[test]
    fn the_snomed_spellings_resolve_to_one_system() {
        let mapping = SystemMapping::shipped();
        for id in ["SNOMED-CT", "SNOMED CT", "SNOMED_CT"] {
            assert_eq!(Some("http://snomed.info/sct"), mapping.system(id), "{id}");
        }
    }

    #[test]
    fn the_icd10_spellings_resolve_to_the_who_edition() {
        let mapping = SystemMapping::shipped();
        for id in ["ICD10", "ICD-10"] {
            assert_eq!(
                Some("http://hl7.org/fhir/sid/icd-10"),
                mapping.system(id),
                "{id}"
            );
        }
    }

    #[test]
    fn loinc_and_atc_resolve() {
        let mapping = SystemMapping::shipped();
        assert_eq!(Some("http://loinc.org"), mapping.system("LOINC"), "LOINC");
        assert_eq!(
            Some("http://www.whocc.no/atc"),
            mapping.system("ATC"),
            "ATC"
        );
    }

    #[test]
    fn npu_and_national_editions_are_not_shipped() {
        let mapping = SystemMapping::shipped();
        for id in [
            "NPU",
            "ICD-10-UK",
            "ICD-10-SE",
            "CIE-10-CM-ES",
            "READ2",
            "DBP",
        ] {
            assert_eq!(None, mapping.system(id), "{id} needs a deployment entry");
        }
    }

    #[test]
    fn a_deployment_entry_needs_its_own_version() {
        let entries = || {
            BTreeMap::from([(
                "NPU".to_owned(),
                SystemEntry::new("urn:oid:1.2.208.176.2.1"),
            )])
        };
        assert_eq!(
            Err(MappingError::Unversioned),
            SystemMapping::deployed(None, entries()),
            "no version"
        );
        assert_eq!(
            Err(MappingError::ShippedVersion),
            SystemMapping::deployed(Some(SHIPPED_VERSION), entries()),
            "the shipped version"
        );
        let mapping = SystemMapping::deployed(Some("site-3"), entries()).unwrap();
        assert_eq!("site-3", mapping.version(), "the deployment's version");
        assert_eq!(
            Some("urn:oid:1.2.208.176.2.1"),
            mapping.system("NPU"),
            "NPU"
        );
        assert_eq!(
            Some("http://loinc.org"),
            mapping.system("LOINC"),
            "the defaults stay"
        );
    }

    fn with_prefixes(entries: &[(&str, &str, &[&str])]) -> Result<SystemMapping, MappingError> {
        let entries = entries
            .iter()
            .map(|(id, uri, prefixes)| {
                let entry = prefixes
                    .iter()
                    .fold(SystemEntry::new(*uri), |entry, prefix| {
                        entry.with_code_prefix(*prefix)
                    });
                ((*id).to_owned(), entry)
            })
            .collect();
        SystemMapping::deployed(Some("site-3"), entries)
    }

    #[test]
    fn a_code_prefix_that_would_read_a_value_set_as_a_code_is_refused() {
        let sct = "http://snomed.info/sct";
        let cases: [(&str, PrefixFault); 6] = [
            ("", PrefixFault::Empty),
            ("who.int/icd10/id/", PrefixFault::NotUri),
            (sct, PrefixFault::CoversSystem),
            ("http://snomed.info/", PrefixFault::CoversSystem),
            (
                "http://snomed.info/sct?fhir_vs=ecl/",
                PrefixFault::ValueSetForm,
            ),
            ("http://example.org/vs?fhir_vs", PrefixFault::ValueSetForm),
        ];
        for (prefix, fault) in cases {
            assert_eq!(
                Err(MappingError::CodePrefix {
                    id: "SNOMED-CT".to_owned(),
                    index: 1,
                    fault,
                }),
                with_prefixes(&[("SNOMED-CT", sct, &["http://snomed.info/id/", prefix])]),
                "{prefix:?}"
            );
        }
        assert_eq!(
            Err(MappingError::CodePrefix {
                id: "SNOMED-CT".to_owned(),
                index: 0,
                fault: PrefixFault::ValueSetForm,
            }),
            with_prefixes(&[("SNOMED-CT", sct, &["http://snomed.info/sct?"])]),
            "a query on the system URI"
        );
    }

    #[test]
    fn a_code_prefix_overlapping_another_systems_prefix_is_refused() {
        let refused = with_prefixes(&[
            (
                "ICD10",
                "http://hl7.org/fhir/sid/icd-10",
                &["http://who.int/icd10/id/"],
            ),
            (
                "ICD-10-SE",
                "http://example.se/icd-10-se",
                &["http://who.int/icd10/"],
            ),
        ]);
        assert!(
            matches!(refused, Err(MappingError::CodePrefixOverlap { .. })),
            "{refused:?}"
        );
        let aliases = with_prefixes(&[
            (
                "ICD10",
                "http://hl7.org/fhir/sid/icd-10",
                &["http://who.int/icd10/id/"],
            ),
            (
                "ICD-10",
                "http://hl7.org/fhir/sid/icd-10",
                &["http://who.int/icd10/id/"],
            ),
        ]);
        assert!(
            aliases.is_ok(),
            "two ids of one system share a prefix: {aliases:?}"
        );
    }

    #[test]
    fn no_entry_keeps_the_shipped_mapping() {
        assert_eq!(
            Ok(SystemMapping::shipped()),
            SystemMapping::deployed(None, BTreeMap::new()),
            "nothing configured"
        );
        assert_eq!(
            Err(MappingError::Unversioned),
            SystemMapping::deployed(Some("site-3"), BTreeMap::new()),
            "a version with nothing it versions"
        );
    }

    #[test]
    fn local_and_an_empty_uri_are_refused() {
        let local = BTreeMap::from([("local".to_owned(), SystemEntry::new("urn:x"))]);
        assert_eq!(
            Err(MappingError::Local),
            SystemMapping::deployed(Some("v"), local),
            "local"
        );
        let empty = BTreeMap::from([("NPU".to_owned(), SystemEntry::new(""))]);
        assert!(
            matches!(
                SystemMapping::deployed(Some("v"), empty),
                Err(MappingError::EmptyUri { .. })
            ),
            "an empty URI"
        );
    }
}
