// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Who wrote a definition and the lifecycle state its identifier requires,
//! both of which the console writes into the description itself.

use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use super::Authored;

/// Who wrote a definition, as its description names them (BASE
/// `RESOURCE_DESCRIPTION.original_author` and `other_contributors`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authorship {
    /// The original author's name.
    pub original_author: String,
    /// Every later editor's name.
    pub other_contributors: Vec<String>,
}

impl Authorship {
    /// The authorship of a new definition written by `person`.
    #[must_use]
    pub fn new(person: &str) -> Self {
        Self {
            original_author: person.to_owned(),
            other_contributors: Vec::new(),
        }
    }

    /// The authorship of a new version by `person` of a definition `source`
    /// names, `person` added as a contributor unless the source names them.
    #[must_use]
    pub fn continued(source: Self, person: &str) -> Self {
        let mut authorship = source;
        let named = authorship.original_author == person
            || authorship
                .other_contributors
                .iter()
                .any(|name| name == person);
        if !named {
            authorship.other_contributors.push(person.to_owned());
        }
        authorship
    }

    /// The authorship the definition `json` of `form` names, `None` when
    /// it does not read or names no original author.
    #[must_use]
    pub fn of(form: Authored, json: &str) -> Option<Self> {
        let description = match form {
            Authored::WorkPlan | Authored::TaskDefinition => {
                match serde_json::from_str::<ProcDefinition>(json).ok()? {
                    ProcDefinition::WorkPlan(plan) => plan.description,
                    ProcDefinition::TaskDefinition(task) => task.description,
                }
            }
            Authored::DecisionModule => {
                serde_json::from_str::<DecisionModule>(json)
                    .ok()?
                    .description
            }
        }?;
        Some(Self {
            original_author: description.original_author.get("name")?.clone(),
            other_contributors: description.other_contributors.unwrap_or_default(),
        })
    }
}

/// The lifecycle state a complete identifier's version modifier requires,
/// of the two the console authors.
///
/// `alpha` or `beta` is `development` and `rc` is `release_candidate`
/// (PROC 2.0.0 draft, "Identification and versioning",
/// `Inv_identifier_matches_state`; CDS 3.0.0 draft master03, "Lifecycle");
/// an identifier with no modifier, or one that does not read, is `None`.
#[must_use]
pub fn authored_state(id: &str) -> Option<&'static str> {
    let (_, label) = version_label(id)?;
    let (_, modifier) = label.split_once('-')?;
    let (name, number) = modifier
        .split_once('.')
        .map_or((modifier, None), |(name, number)| (name, Some(number)));
    if number.is_some_and(|number| number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    match name {
        "alpha" | "beta" => Some("development"),
        "rc" => Some("release_candidate"),
        _ => None,
    }
}

/// The identifier `id` split before its version label, the text after its
/// last `.v` that a digit follows: the part that names the artefact across
/// its versions, `.v` included, and the version label.
#[must_use]
pub fn version_label(id: &str) -> Option<(&str, &str)> {
    id.rmatch_indices(".v").map(|(at, _)| at).find_map(|at| {
        let split = at.checked_add(2)?;
        let (prefix, label) = (id.get(..split)?, id.get(split..)?);
        label
            .starts_with(|c: char| c.is_ascii_digit())
            .then_some((prefix, label))
    })
}

/// The identifier a new version of `id` is offered under: the next number
/// of its version modifier, or, for a version with none, the next patch
/// release's first `alpha`.
#[must_use]
pub fn next_version(id: &str) -> String {
    let Some((prefix, label)) = version_label(id) else {
        return id.to_owned();
    };
    let next = if let Some((release, modifier)) = label.split_once('-') {
        match modifier.split_once('.') {
            Some((name, number)) => number
                .parse::<u64>()
                .ok()
                .and_then(|number| Some(format!("{release}-{name}.{}", number.checked_add(1)?))),
            None => Some(format!("{release}-{modifier}.1")),
        }
    } else {
        let mut parts = label.splitn(3, '.');
        let (major, minor, patch) = (parts.next(), parts.next(), parts.next());
        patch
            .and_then(|patch| patch.parse::<u64>().ok()?.checked_add(1))
            .zip(major.zip(minor))
            .map(|(patch, (major, minor))| format!("{major}.{minor}.{patch}-alpha.1"))
    };
    next.map_or_else(|| id.to_owned(), |next| format!("{prefix}{next}"))
}

#[cfg(test)]
mod tests {
    use super::{Authorship, authored_state, next_version};

    #[test]
    fn the_version_modifier_decides_the_authored_state() {
        let id = |label: &str| format!("org.example::openEHR-PROC-WORK_PLAN.a.v{label}");
        assert_eq!(Some("development"), authored_state(&id("1.0.0-alpha.1")));
        assert_eq!(Some("development"), authored_state(&id("1.0.0-beta")));
        assert_eq!(Some("release_candidate"), authored_state(&id("1.0.0-rc.2")));
        for refused in ["1.0.0", "1.0.0-gamma.1", "1.0.0-rc.", "1.0.0-rc.x"] {
            assert_eq!(None, authored_state(&id(refused)), "{refused}");
        }
        assert_eq!(None, authored_state("no-version"));
        assert_eq!(None, authored_state(""));
    }

    #[test]
    fn a_new_version_is_offered_under_the_next_identifier_of_its_state() {
        let base = "org.example::m.v";
        for (from, to) in [
            ("1.0.0-alpha.1", "1.0.0-alpha.2"),
            ("1.0.0-rc.2", "1.0.0-rc.3"),
            ("1.0.0-beta", "1.0.0-beta.1"),
            ("1.2.3", "1.2.4-alpha.1"),
        ] {
            assert_eq!(
                format!("{base}{to}"),
                next_version(&format!("{base}{from}"))
            );
        }
        assert_eq!("no-version", next_version("no-version"));
    }

    #[test]
    fn a_later_editor_is_added_as_a_contributor_once() {
        let original = Authorship::new("Synthetic Author");
        let continued = Authorship::continued(original.clone(), "Second Editor");
        assert_eq!(
            vec![String::from("Second Editor")],
            continued.other_contributors
        );
        assert_eq!(
            continued,
            Authorship::continued(continued.clone(), "Second Editor")
        );
        assert_eq!(
            original,
            Authorship::continued(original.clone(), "Synthetic Author")
        );
    }
}
