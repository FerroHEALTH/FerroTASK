// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The identifier and name grammars of the CDS 3.0.0 draft (masterA,
//! Names, Module identifiers and Work plan identifiers), and the version
//! precedence of BASE Artefact Identification that masterA adopts.

use std::cmp::Ordering;
use std::fmt;

/// The longest name the `name` rule admits (masterA, Names).
const NAME_MAX: usize = 64;

/// Returns whether `text` matches the `name` rule: a lower-case letter, then
/// lower-case letters, digits and `_`, at most 64 characters.
#[must_use]
pub fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    text.len() <= NAME_MAX
        && chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The version modifier of a module or work plan identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModifierKind {
    /// `alpha`.
    Alpha,
    /// `beta`.
    Beta,
    /// `rc`.
    Rc,
}

/// A version modifier with its optional build count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Modifier {
    /// `alpha`, `beta` or `rc`.
    pub kind: ModifierKind,
    /// The build count after the `.`, when given.
    pub build: Option<u64>,
}

/// A release version `M.N.P` with its optional modifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Version {
    /// `M`, `N` and `P`.
    pub release: [u64; 3],
    /// The modifier, absent for a release.
    pub modifier: Option<Modifier>,
}

impl Ord for Version {
    /// Orders versions by masterA's precedence: the release first, then
    /// `alpha` before `beta` before `rc`, a lower build count before a higher
    /// one, and every modified version before the unmodified release.
    fn cmp(&self, other: &Self) -> Ordering {
        self.release
            .cmp(&other.release)
            .then_with(|| match (self.modifier, other.modifier) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.kind.cmp(&b.kind).then_with(|| a.build.cmp(&b.build)),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The parts of a module identifier that match the `module-id` rule.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModuleIdParts {
    /// The publisher's reverse domain name.
    pub namespace: String,
    /// The module's concept name.
    pub concept_id: String,
    /// The version.
    pub version: Version,
}

impl ModuleIdParts {
    /// Parses `text` by the `module-id` rule, or returns `None` when it does
    /// not match.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (namespace, rest) = text.split_once("::")?;
        if !is_namespace(namespace) {
            return None;
        }
        let (concept_id, version) = rest.split_once(".v")?;
        if !is_name(concept_id) {
            return None;
        }
        Some(Self {
            namespace: namespace.to_owned(),
            concept_id: concept_id.to_owned(),
            version: parse_version(version)?,
        })
    }

    /// Returns whether the identifier carries no version modifier.
    #[must_use]
    pub fn is_release(&self) -> bool {
        self.version.modifier.is_none()
    }
}

/// Returns the version of a complete work plan identifier matching the
/// `work-plan-id` rule, or `None` when `text` does not match it.
#[must_use]
pub fn work_plan_version(text: &str) -> Option<Version> {
    let (namespace, rest) = text.split_once("::")?;
    let rest = rest.strip_prefix("openEHR-PROC-WORK_PLAN.")?;
    let (concept, version) = rest.rsplit_once(".v")?;
    let mut chars = concept.chars();
    let concept_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && concept.len() >= 2
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (is_namespace(namespace) && concept_ok)
        .then(|| parse_version(version))
        .flatten()
}

impl fmt::Display for ModifierKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Alpha => "alpha",
            Self::Beta => "beta",
            Self::Rc => "rc",
        })
    }
}

/// `namespace = label *( "." label )`, each label a letter, then up to 62
/// letters, digits or `-`, ending in a letter or digit.
fn is_namespace(text: &str) -> bool {
    text.split('.').all(|label| {
        let bytes = label.as_bytes();
        let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else {
            return false;
        };
        bytes.len() <= 63
            && first.is_ascii_alphabetic()
            && last.is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    })
}

/// `release-version [ "-" version-modifier ]`.
fn parse_version(text: &str) -> Option<Version> {
    let (release, modifier) = match text.split_once('-') {
        Some((release, modifier)) => (release, Some(parse_modifier(modifier)?)),
        None => (text, None),
    };
    let mut parts = release.split('.');
    let release = [
        parse_number(parts.next()?)?,
        parse_number(parts.next()?)?,
        parse_number(parts.next()?)?,
    ];
    parts
        .next()
        .is_none()
        .then_some(Version { release, modifier })
}

/// `( "alpha" / "beta" / "rc" ) [ "." number ]`.
fn parse_modifier(text: &str) -> Option<Modifier> {
    let (kind, build) = match text.split_once('.') {
        Some((kind, build)) => (kind, Some(parse_number(build)?)),
        None => (text, None),
    };
    let kind = match kind {
        "alpha" => ModifierKind::Alpha,
        "beta" => ModifierKind::Beta,
        "rc" => ModifierKind::Rc,
        _ => return None,
    };
    Some(Modifier { kind, build })
}

/// `number = "0" / ( %x31-39 *DIGIT )`.
fn parse_number(text: &str) -> Option<u64> {
    let canonical = text == "0" || (!text.starts_with('0') && !text.is_empty());
    (canonical && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::{ModifierKind, ModuleIdParts, is_name, work_plan_version};

    #[test]
    fn module_ids_parse_by_the_grammar() {
        let id = ModuleIdParts::parse("org.example::cha2ds2_vasc.v1.1.0-rc.2").expect("valid");
        assert_eq!(id.namespace, "org.example");
        assert_eq!(id.concept_id, "cha2ds2_vasc");
        assert_eq!(id.version.release, [1, 1, 0]);
        let modifier = id.version.modifier.expect("modified");
        assert_eq!((modifier.kind, modifier.build), (ModifierKind::Rc, Some(2)));
        for bad in [
            "cha2ds2_vasc.v1.0.0",
            "org.example::Cha.v1.0.0",
            "org.example::x.v1.0",
            "org.example::x.v01.0.0",
            "org.example::x.v1.0.0-gamma",
            "org.example::x.v1.0.0-rc.",
            "-org.example::x.v1.0.0",
        ] {
            assert!(
                ModuleIdParts::parse(bad).is_none(),
                "{bad} should not parse"
            );
        }
    }

    #[test]
    fn precedence_follows_the_base_rules() {
        let order = [
            "a::m.v1.0.0-alpha",
            "a::m.v1.0.0-alpha.2",
            "a::m.v1.0.0-beta.1",
            "a::m.v1.0.0-rc.1",
            "a::m.v1.0.0",
            "a::m.v1.0.1-alpha",
        ];
        let versions: Vec<_> = order
            .iter()
            .map(|id| ModuleIdParts::parse(id).expect("valid").version)
            .collect();
        assert!(versions.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn names_and_work_plan_ids_follow_their_rules() {
        assert!(is_name("cha2ds2_vasc"));
        assert!(!is_name("Age"));
        assert!(!is_name("_age"));
        assert!(!is_name(&"a".repeat(65)));
        assert!(work_plan_version("org.example::openEHR-PROC-WORK_PLAN.af_care.v1.0.0").is_some());
        assert!(work_plan_version("org.example::openEHR-PROC-TASK.af_care.v1.0.0").is_none());
    }
}
