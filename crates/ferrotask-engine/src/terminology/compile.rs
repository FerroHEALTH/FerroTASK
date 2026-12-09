// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load step: every code a reached binding holds, classified by its form.
//!
//! A terminology id whose bindings an `is_a` reaches must be mapped, every
//! code must be a code, an implicit value set or a value set canonical, and
//! every value set canonical must be one the server knows. Each refusal
//! names its JSON path, and every refusal is reported at once
//! (`docs/architecture.md` sections 5.4 and 6.8).

use std::collections::{BTreeMap, BTreeSet};

use crate::terminology::TerminologyPort;
use crate::terminology::mapping::{LOCAL, SystemMapping, is_uri};

/// The `term_bindings` of a guideline as the reader found them.
#[derive(Debug, Clone, Default)]
pub struct TermBindings {
    bindings: BTreeMap<String, BTreeMap<String, BindingCodes>>,
}

/// The codes of one gt-code under one terminology id.
#[derive(Debug, Clone)]
struct BindingCodes {
    codes: Vec<String>,
    path: String,
}

impl TermBindings {
    /// Creates an empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the `codes` bound to `gt_code` under `terminology_id`, with the
    /// JSON path of the code list, so a refusal can name the path of a code.
    #[must_use]
    pub fn with(
        mut self,
        terminology_id: impl Into<String>,
        gt_code: impl Into<String>,
        codes: Vec<String>,
        path: impl Into<String>,
    ) -> Self {
        self.bindings
            .entry(terminology_id.into())
            .or_default()
            .insert(
                gt_code.into(),
                BindingCodes {
                    codes,
                    path: path.into(),
                },
            );
        self
    }
}

/// One bound code, classified at load.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum BoundCode {
    /// A code of `system`, asked with `CodeSystem/$subsumes`, or compared
    /// inside the artefact for the local terminology.
    Code {
        /// The FHIR system URI.
        system: String,
        /// The code.
        code: String,
    },
    /// An implicit value set of the system, such as a SNOMED CT ref-set or an
    /// ECL expression, asked with `ValueSet/$validate-code`.
    ImplicitValueSet(String),
    /// The canonical URL of a `ValueSet` the server knows, asked with
    /// `ValueSet/$validate-code`.
    ValueSet(String),
}

/// The classified bindings of one guideline: per gt-code, the codes under
/// each FHIR system.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompiledBindings {
    mapping: SystemMapping,
    translate: bool,
    by_gt: BTreeMap<String, BTreeMap<String, Vec<BoundCode>>>,
}

impl CompiledBindings {
    /// Returns the mapping the bindings were compiled with.
    #[must_use]
    pub fn mapping(&self) -> &SystemMapping {
        &self.mapping
    }

    /// Returns the mapping version the compiled program records.
    #[must_use]
    pub fn mapping_version(&self) -> &str {
        self.mapping.version()
    }

    /// Returns whether a value in another terminology is translated.
    #[must_use]
    pub fn translates(&self) -> bool {
        self.translate
    }

    /// Returns the codes bound to `gt_code`, keyed by FHIR system URI.
    #[must_use]
    pub fn systems_of(&self, gt_code: &str) -> Option<&BTreeMap<String, Vec<BoundCode>>> {
        self.by_gt.get(gt_code)
    }
}

/// Why a binding refuses the guideline at load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// A terminology id that an `is_a` reaches is not in the mapping.
    #[error("{path}: the terminology id {terminology_id:?} is not in the mapping")]
    UnmappedTerminology {
        /// The terminology id.
        terminology_id: String,
        /// The JSON path of the binding.
        path: String,
    },
    /// A code is neither a code, an implicit value set nor a URI.
    #[error("{path}: {code:?} is no code, implicit value set or value set URI")]
    Unclassified {
        /// The code as written.
        code: String,
        /// The JSON path of the code.
        path: String,
    },
    /// The server does not know a value set canonical.
    #[error("{path}: the terminology server knows no value set {url:?}")]
    UnknownValueSet {
        /// The canonical URL.
        url: String,
        /// The JSON path of the code.
        path: String,
    },
}

/// The bindings refuse the guideline.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LoadError<E: std::error::Error + 'static> {
    /// Every refusal the bindings carry.
    #[error("the term bindings carry {} refusal(s)", .0.len())]
    Refused(Vec<Refusal>),
    /// The value set check of `url` did not reach an answer.
    #[error("{path}: the value set check of {url:?} failed")]
    Call {
        /// The canonical URL.
        url: String,
        /// The JSON path of the code.
        path: String,
        /// The failed call.
        #[source]
        source: E,
    },
}

/// Classifies every code bound to a gt-code in `reached` and checks every
/// value set canonical with the server.
///
/// A terminology id whose gt-codes no `is_a` reaches needs no mapping and
/// makes no call.
///
/// # Errors
///
/// Returns [`LoadError::Refused`] with every [`Refusal`], and
/// [`LoadError::Call`] when a value set check fails.
pub async fn compile<P: TerminologyPort + Sync>(
    bindings: &TermBindings,
    reached: &BTreeSet<String>,
    mapping: &SystemMapping,
    translate: bool,
    port: &P,
) -> Result<CompiledBindings, LoadError<P::Error>> {
    let mut by_gt: BTreeMap<String, BTreeMap<String, Vec<BoundCode>>> = BTreeMap::new();
    let mut refusals = Vec::new();
    let mut canonicals = Vec::new();
    for (terminology_id, gts) in &bindings.bindings {
        let reached_here: Vec<_> = gts.iter().filter(|(gt, _)| reached.contains(*gt)).collect();
        let Some(&(_, first)) = reached_here.first() else {
            continue;
        };
        let Some(entry_system) = mapping.system(terminology_id) else {
            refusals.push(Refusal::UnmappedTerminology {
                terminology_id: terminology_id.clone(),
                path: first.path.clone(),
            });
            continue;
        };
        for (gt, codes) in reached_here {
            for (index, code) in codes.codes.iter().enumerate() {
                let path = format!("{}/{index}", codes.path);
                match classify(code, terminology_id, mapping) {
                    Ok(bound) => {
                        if let BoundCode::ValueSet(url) = &bound {
                            canonicals.push((url.clone(), path));
                        }
                        let system = match &bound {
                            BoundCode::Code { system, .. } => system.clone(),
                            BoundCode::ImplicitValueSet(_) | BoundCode::ValueSet(_) => {
                                entry_system.to_owned()
                            }
                        };
                        by_gt
                            .entry(gt.clone())
                            .or_default()
                            .entry(system)
                            .or_default()
                            .push(bound);
                    }
                    Err(Classify::Unmapped(namespace)) => {
                        refusals.push(Refusal::UnmappedTerminology {
                            terminology_id: namespace,
                            path,
                        });
                    }
                    Err(Classify::Unclassified) => refusals.push(Refusal::Unclassified {
                        code: code.clone(),
                        path,
                    }),
                }
            }
        }
    }
    for (url, path) in canonicals {
        match port.value_set_known(&url).await {
            Ok(true) => {}
            Ok(false) => refusals.push(Refusal::UnknownValueSet { url, path }),
            Err(source) => return Err(LoadError::Call { url, path, source }),
        }
    }
    if !refusals.is_empty() {
        return Err(LoadError::Refused(refusals));
    }
    Ok(CompiledBindings {
        mapping: mapping.clone(),
        translate,
        by_gt,
    })
}

/// Why a code could not be classified.
enum Classify {
    /// The `namespace::` of a code is not in the mapping.
    Unmapped(String),
    /// The code has no form section 5.4 answers.
    Unclassified,
}

/// Classifies one code bound under `terminology_id`.
fn classify(
    code: &str,
    terminology_id: &str,
    mapping: &SystemMapping,
) -> Result<BoundCode, Classify> {
    if is_uri(code) {
        let entry = mapping
            .entry(terminology_id)
            .ok_or(Classify::Unclassified)?;
        if let Some(rest) = entry
            .code_prefixes()
            .iter()
            .find_map(|prefix| code.strip_prefix(prefix.as_str()))
            .filter(|rest| !rest.is_empty())
        {
            return Ok(BoundCode::Code {
                system: entry.uri().to_owned(),
                code: rest.to_owned(),
            });
        }
        let implicit = code
            .strip_prefix(entry.uri())
            .is_some_and(|rest| rest.starts_with("?fhir_vs"));
        return Ok(if implicit {
            BoundCode::ImplicitValueSet(code.to_owned())
        } else {
            BoundCode::ValueSet(code.to_owned())
        });
    }
    let (namespace, value) = code.split_once("::").ok_or(Classify::Unclassified)?;
    if value.is_empty() || namespace.is_empty() {
        return Err(Classify::Unclassified);
    }
    let system = if namespace == LOCAL {
        LOCAL
    } else {
        mapping
            .system(namespace)
            .ok_or_else(|| Classify::Unmapped(namespace.to_owned()))?
    };
    Ok(BoundCode::Code {
        system: system.to_owned(),
        code: value.to_owned(),
    })
}

/// Returns whether `code` is an absolute URI with a scheme FerroTASK reads
/// as a URI: `http`, `https` or `urn`.
#[cfg(test)]
mod tests {
    use super::{BoundCode, Classify, classify};
    use crate::terminology::mapping::{SystemEntry, SystemMapping};

    fn mapping() -> SystemMapping {
        let entries = std::collections::BTreeMap::from([(
            "ICD10".to_owned(),
            SystemEntry::new("http://hl7.org/fhir/sid/icd-10")
                .with_code_prefix("http://who.int/icd10/id/"),
        )]);
        SystemMapping::deployed(Some("test-1"), entries).unwrap()
    }

    #[test]
    fn a_namespaced_code_takes_its_namespace_system() {
        assert!(matches!(
            classify("LOINC::6301-6", "LOINC", &mapping()),
            Ok(BoundCode::Code { system, code }) if system == "http://loinc.org" && code == "6301-6"
        ));
    }

    #[test]
    fn a_code_uri_under_a_prefix_is_a_code() {
        assert!(matches!(
            classify("http://who.int/icd10/id/I48", "ICD10", &mapping()),
            Ok(BoundCode::Code { system, code }) if system == "http://hl7.org/fhir/sid/icd-10" && code == "I48"
        ));
    }

    #[test]
    fn an_implicit_value_set_of_the_system_is_one() {
        for url in [
            "http://snomed.info/sct?fhir_vs=refset/32570211000036100",
            "http://snomed.info/sct?fhir_vs=ecl/<<73211009",
        ] {
            assert_eq!(
                Some(BoundCode::ImplicitValueSet(url.to_owned())),
                classify(url, "SNOMED-CT", &mapping()).ok(),
                "{url}"
            );
        }
    }

    #[test]
    fn any_other_uri_is_a_value_set_canonical() {
        let url = "http://example.org/fhir/ValueSet/anticoagulants";
        assert_eq!(
            Some(BoundCode::ValueSet(url.to_owned())),
            classify(url, "SNOMED-CT", &mapping()).ok(),
            "{url}"
        );
    }

    #[test]
    fn an_unmapped_namespace_and_a_bare_word_are_refused() {
        assert!(
            matches!(classify("NPU::NPU01796", "NPU", &mapping()), Err(Classify::Unmapped(ns)) if ns == "NPU")
        );
        assert!(matches!(
            classify("creatinine", "LOINC", &mapping()),
            Err(Classify::Unclassified)
        ));
        assert!(matches!(
            classify("LOINC::", "LOINC", &mapping()),
            Err(Classify::Unclassified)
        ));
    }
}
