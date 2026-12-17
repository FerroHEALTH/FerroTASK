// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The identifiers a definition names: its own `DEFINITION_ID` and the CDS
//! `MODULE_ID` of a decision module it calls, read by their grammars.
//!
//! PROC 2.0.0 draft, "Definition identifiers", gives the `definition-id`
//! production; CDS 3.0.0 draft, `masterA-grammar.adoc` "Module
//! identifiers", gives `module-id` with the same `namespace`, `label`,
//! `release-version` and `version-modifier` productions, which this module
//! reads once for both.

use std::fmt;

/// The class part of a `DEFINITION_ID`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DefinitionClass {
    /// `WORK_PLAN`.
    WorkPlan,
    /// `TASK_DEFINITION`.
    TaskDefinition,
}

impl DefinitionClass {
    /// Returns the class name as the identifier spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkPlan => "WORK_PLAN",
            Self::TaskDefinition => "TASK_DEFINITION",
        }
    }

    /// The class the identifier spells `text`, `None` for any other text.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        [Self::WorkPlan, Self::TaskDefinition]
            .into_iter()
            .find(|class| class.as_str() == text)
    }
}

impl fmt::Display for DefinitionClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The parts of a complete identifier both grammars share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// `major.minor.patch`.
    pub release: (u64, u64, u64),
    /// The version modifier, such as `rc.1`, if any.
    pub modifier: Option<String>,
}

impl Version {
    /// Returns whether the version carries no modifier (`is_release ()`).
    #[must_use]
    pub fn is_release(&self) -> bool {
        self.modifier.is_none()
    }
}

/// A `DEFINITION_ID` read by its grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionIdParts {
    /// The reverse-domain namespace.
    pub namespace: String,
    /// The definition class.
    pub class: DefinitionClass,
    /// The concept part.
    pub concept: String,
    /// The version.
    pub version: Version,
}

/// A `MODULE_ID` read by its grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleIdParts {
    /// The reverse-domain namespace.
    pub namespace: String,
    /// The concept part.
    pub concept: String,
    /// The version.
    pub version: Version,
}

/// An identifier its grammar refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    /// No `::` separates the namespace, or the namespace is no reverse
    /// domain name of RFC 1035 labels.
    #[error("the identifier has no valid namespace")]
    Namespace,
    /// The part after `::` does not name the PROC root `openEHR-PROC-` and
    /// a definition class.
    #[error("the identifier names no definition class")]
    Class,
    /// The concept part is empty or holds another character.
    #[error("the identifier has no valid concept part")]
    Concept,
    /// The version is not a complete `major.minor.patch`, a number has a
    /// leading zero, or the modifier is none of `alpha`, `beta` and `rc`.
    #[error("the identifier has no complete version")]
    Version,
}

/// Reads a `DEFINITION_ID` value.
///
/// # Errors
///
/// [`IdError`] naming the first part the `definition-id` production refuses.
pub fn definition_id(value: &str) -> Result<DefinitionIdParts, IdError> {
    let (namespace, rest) = split_namespace(value)?;
    let rest = rest.strip_prefix("openEHR-PROC-").ok_or(IdError::Class)?;
    let (class, rest) = if let Some(rest) = rest.strip_prefix("WORK_PLAN.") {
        (DefinitionClass::WorkPlan, rest)
    } else if let Some(rest) = rest.strip_prefix("TASK_DEFINITION.") {
        (DefinitionClass::TaskDefinition, rest)
    } else {
        return Err(IdError::Class);
    };
    let (concept, version) = split_version(rest)?;
    if !is_concept_id(concept) {
        return Err(IdError::Concept);
    }
    Ok(DefinitionIdParts {
        namespace: namespace.to_owned(),
        class,
        concept: concept.to_owned(),
        version,
    })
}

/// Reads a `MODULE_ID` value.
///
/// # Errors
///
/// [`IdError`] naming the first part the `module-id` production refuses.
pub fn module_id(value: &str) -> Result<ModuleIdParts, IdError> {
    let (namespace, rest) = split_namespace(value)?;
    let (concept, version) = split_version(rest)?;
    // NOTE: CDS 3.0.0 draft, masterA "Module identifiers": `concept-id = name`.
    if !is_name(concept) {
        return Err(IdError::Concept);
    }
    Ok(ModuleIdParts {
        namespace: namespace.to_owned(),
        concept: concept.to_owned(),
        version,
    })
}

/// Returns whether `text` matches the CDS 3.0.0 draft's `name` rule
/// (masterA, "Names"): a lower-case letter, then lower-case letters, digits
/// and `_`, at most 64 characters.
#[must_use]
pub fn is_name(text: &str) -> bool {
    text.len() <= 64
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn split_namespace(value: &str) -> Result<(&str, &str), IdError> {
    let (namespace, rest) = value.split_once("::").ok_or(IdError::Namespace)?;
    if is_namespace(namespace) {
        Ok((namespace, rest))
    } else {
        Err(IdError::Namespace)
    }
}

/// Returns whether `text` matches the `namespace` production both grammars
/// share: a reverse domain name of RFC 1035 labels joined by `.`.
#[must_use]
pub fn is_namespace(text: &str) -> bool {
    text.split('.').all(is_label)
}

/// `label = ALPHA [ *61( ALPHA / DIGIT / "-" ) ( ALPHA / DIGIT ) ]`.
fn is_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    match (bytes.first(), bytes.last()) {
        (Some(first), Some(last)) => {
            bytes.len() <= 63
                && first.is_ascii_alphabetic()
                && last.is_ascii_alphanumeric()
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        }
        _ => false,
    }
}

/// Returns whether `text` matches the PROC 2.0.0 draft's `concept-id`
/// production ("Definition identifiers"): a letter, then at least one
/// letter, digit, `_` or `-`.
#[must_use]
pub fn is_concept_id(text: &str) -> bool {
    text.len() >= 2
        && text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Splits `concept.vM.m.p[-modifier]` at its last `.v` that starts a
/// version.
fn split_version(rest: &str) -> Result<(&str, Version), IdError> {
    let mut search = rest;
    let mut offset = 0;
    while let Some(found) = search.find(".v") {
        let at = offset + found;
        let (concept, tail) = (
            rest.get(..at).unwrap_or_default(),
            rest.get(at + 2..).unwrap_or_default(),
        );
        if let Ok(version) = version(tail) {
            return Ok((concept, version));
        }
        offset = at + 2;
        search = rest.get(offset..).unwrap_or_default();
    }
    Err(IdError::Version)
}

fn version(text: &str) -> Result<Version, IdError> {
    let (release, modifier) = match text.split_once('-') {
        Some((release, modifier)) => (release, Some(modifier)),
        None => (text, None),
    };
    let mut numbers = release.split('.').map(number);
    let parsed = (
        numbers.next(),
        numbers.next(),
        numbers.next(),
        numbers.next(),
    );
    let (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) = parsed else {
        return Err(IdError::Version);
    };
    if let Some(modifier) = modifier {
        let (word, build) = match modifier.split_once('.') {
            Some((word, build)) => (word, Some(build)),
            None => (modifier, None),
        };
        if !matches!(word, "rc" | "alpha" | "beta") || build.is_some_and(|b| number(b).is_err()) {
            return Err(IdError::Version);
        }
    }
    Ok(Version {
        release: (major, minor, patch),
        modifier: modifier.map(str::to_owned),
    })
}

/// `number = "0" / ( %x31-39 *DIGIT )`.
fn number(text: &str) -> Result<u64, IdError> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits || (text.len() > 1 && text.starts_with('0')) {
        return Err(IdError::Version);
    }
    // NOTE: no specification governs this: our own design; a number past
    // `u64` is refused as no complete version.
    text.parse()
        .map_err(|_overflow: std::num::ParseIntError| IdError::Version)
}

#[cfg(test)]
mod tests {
    use super::{
        DefinitionClass, IdError, definition_id, is_concept_id, is_name, is_namespace, module_id,
    };

    #[test]
    fn a_module_concept_follows_the_name_rule() {
        assert!(module_id("org.example::cha2ds2_vasc.v1.0.0").is_ok());
        assert_eq!(
            module_id("org.example::Cha2ds2.v1.0.0"),
            Err(IdError::Concept)
        );
        assert!(is_name("cha2ds2_vasc"));
        assert!(!is_name("_age"));
        assert!(!is_name(&"a".repeat(65)));
    }

    #[test]
    fn the_draft_example_reads() {
        let parts =
            definition_id("org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_bundle.v1.2.0")
                .expect("the draft's example");
        assert_eq!(parts.class, DefinitionClass::WorkPlan);
        assert_eq!(parts.concept, "sepsis_bundle");
        assert_eq!(parts.version.release, (1, 2, 0));
        assert!(parts.version.is_release(), "no modifier");
    }

    #[test]
    fn a_modifier_reads() {
        let parts =
            definition_id("org.example::openEHR-PROC-TASK_DEFINITION.take_bloods.v1.3.0-rc.1")
                .expect("reads");
        assert_eq!(parts.version.modifier.as_deref(), Some("rc.1"));
    }

    #[test]
    fn each_refused_form_names_its_part() {
        let cases = [
            ("openEHR-PROC-WORK_PLAN.x1.v1.0.0", IdError::Namespace),
            (
                "org.example::openEHR-PROC-WORK_PLAN.sepsis.v1",
                IdError::Version,
            ),
            (
                "org.example::openEHR-PROC-COMPOSITION.sepsis.v1.0.0",
                IdError::Class,
            ),
            (
                "org.example::openEHR-PROC-WORK_PLAN.sepsis.v01.0.0",
                IdError::Version,
            ),
            (
                "org.example::openEHR-PROC-WORK_PLAN.sepsis.v1.0.0-gamma",
                IdError::Version,
            ),
            (
                "org.example-::openEHR-PROC-WORK_PLAN.sepsis.v1.0.0",
                IdError::Namespace,
            ),
            (
                "org.example::openEHR-PROC-WORK_PLAN.s.v1.0.0",
                IdError::Concept,
            ),
        ];
        for (value, expected) in cases {
            assert_eq!(definition_id(value), Err(expected), "{value}");
        }
    }

    #[test]
    fn a_module_id_reads_by_the_cds_grammar() {
        let parts = module_id("org.example::sepsis_screen.v1.2.0").expect("reads");
        assert_eq!(parts.concept, "sepsis_screen");
        assert_eq!(
            module_id("org.example::sepsis_screen.v1"),
            Err(IdError::Version)
        );
    }

    #[test]
    fn a_namespace_is_a_reverse_domain_name_of_labels() {
        for admitted in ["org", "org.example", "org.example-1.hospital", "a"] {
            assert!(is_namespace(admitted), "{admitted}");
        }
        for refused in [
            "",
            "org.",
            ".org",
            "1org",
            "org.example-",
            "org_example",
            "org::x",
            &"a".repeat(64),
        ] {
            assert!(!is_namespace(refused), "{refused}");
        }
    }

    #[test]
    fn a_concept_id_is_a_letter_and_at_least_one_more_character() {
        for admitted in ["sepsis_bundle", "ab", "Take-bloods2"] {
            assert!(is_concept_id(admitted), "{admitted}");
        }
        for refused in ["", "s", "1ab", "_ab", "sepsis.bundle", "sepsis bundle"] {
            assert!(!is_concept_id(refused), "{refused}");
        }
    }

    #[test]
    fn a_class_reads_only_as_the_identifier_spells_it() {
        for class in [DefinitionClass::WorkPlan, DefinitionClass::TaskDefinition] {
            assert_eq!(Some(class), DefinitionClass::named(class.as_str()));
        }
        for refused in ["work_plan", "TASK", "DECISION_MODULE", ""] {
            assert_eq!(None, DefinitionClass::named(refused), "{refused}");
        }
    }
}
