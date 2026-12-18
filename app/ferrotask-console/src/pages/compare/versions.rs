// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The versions of one artefact: which identifiers name the same artefact,
//! the order of their versions and the last published one.
//!
//! Two identifiers name one artefact when they agree up to the version: the
//! namespace, the class of a Task Planning definition and the concept (PROC
//! 2.0.0 draft, "Definition identifiers"; CDS 3.0.0 draft, "Grammar",
//! "Module identifiers").

use crate::authoring::authorship::version_label;

/// A version's place in the order of versions: its release version, the
/// rank of its modifier and its build count.
type Precedence = ([u64; 3], u8, Option<u64>);

/// Whether `first` and `second` are versions of one artefact.
#[must_use]
pub fn same_artefact(first: &str, second: &str) -> bool {
    match (version_label(first), version_label(second)) {
        (Some((one, label)), Some((other, other_label))) => {
            one == other && precedence(label).is_some() && precedence(other_label).is_some()
        }
        _ => false,
    }
}

/// The `list_definitions` filters that select every loaded version of the
/// artefact `id` names: its namespace, its concept and, for a Task Planning
/// definition, its class; `None` when `id` names no version.
// NOTE: PROC 2.0.0 draft, "Definition operations", `list_definitions`: it filters by namespace,
// concept, class and lifecycle state, the parts "Definition identifiers" names.
#[must_use]
pub fn filters(id: &str) -> Option<Vec<(&'static str, &str)>> {
    let (prefix, label) = version_label(id)?;
    precedence(label)?;
    let (namespace, named) = prefix.split_once("::")?;
    let named = named.strip_suffix(".v")?;
    let mut filters = vec![("namespace", namespace)];
    match named
        .strip_prefix("openEHR-PROC-")
        .and_then(|classed| classed.split_once('.'))
    {
        Some((class, concept)) => filters.extend([("concept", concept), ("class", class)]),
        None => filters.push(("concept", named)),
    }
    Some(filters)
}

/// The precedence of the version label `label`, `None` when it does not
/// read as a version.
// NOTE: CDS 3.0.0 draft, "Module identifiers": alpha precedes beta precedes rc, a lower build
// precedes a higher, and every modified version precedes the unmodified release.
fn precedence(label: &str) -> Option<Precedence> {
    let (release, modifier) = label
        .split_once('-')
        .map_or((label, None), |(release, modifier)| {
            (release, Some(modifier))
        });
    let mut numbers = release.split('.').map(number);
    let release = [numbers.next()??, numbers.next()??, numbers.next()??];
    if numbers.next().is_some() {
        return None;
    }
    let Some(modifier) = modifier else {
        return Some((release, 3, None));
    };
    let (name, build) = modifier
        .split_once('.')
        .map_or((modifier, None), |(name, build)| (name, Some(build)));
    let rank = match name {
        "alpha" => 0,
        "beta" => 1,
        "rc" => 2,
        _ => return None,
    };
    let build = match build {
        Some(build) => Some(number(build)?),
        None => None,
    };
    Some((release, rank, build))
}

/// The number `text` spells, with no leading zero (`number` of the
/// identifier grammar).
fn number(text: &str) -> Option<u64> {
    let plain = !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    plain.then(|| text.parse().ok()).flatten()
}

/// The precedence of the identifier `id`.
fn of(id: &str) -> Option<Precedence> {
    precedence(version_label(id)?.1)
}

/// The other versions of the artefact `id` names among `loaded`, latest
/// first.
#[must_use]
pub fn others<'a>(id: &str, loaded: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut versions: Vec<(&str, Precedence)> = loaded
        .into_iter()
        .filter(|other| *other != id && same_artefact(id, other))
        .filter_map(|other| Some((other, of(other)?)))
        .collect();
    versions.sort_by(|(_, one), (_, other)| other.cmp(one));
    versions.into_iter().map(|(other, _)| other).collect()
}

/// The last published version of the artefact `id` names that precedes
/// its release, among `loaded`: the latest with no version modifier and a
/// lower release version.
// NOTE: PROC 2.0.0 draft, "Definition identifiers": a published or deprecated version carries no
// modifier, so the latest such version below `id`'s release is the one its approval changes.
#[must_use]
pub fn last_published<'a>(id: &str, loaded: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let (release, _, _) = of(id)?;
    others(id, loaded).into_iter().find(|other| {
        of(other).is_some_and(|(other_release, rank, _)| rank == 3 && other_release < release)
    })
}

#[cfg(test)]
mod tests {
    use super::{filters, last_published, others, precedence, same_artefact};

    const PLAN: &str = "org.example::openEHR-PROC-WORK_PLAN.synthetic_plan.v";

    fn plan(label: &str) -> String {
        format!("{PLAN}{label}")
    }

    #[test]
    fn versions_of_one_artefact_are_the_same_artefact() {
        assert!(same_artefact(&plan("1.0.0"), &plan("1.1.0-rc.1")));
        assert!(same_artefact(&plan("1.0.0"), &plan("1.0.0")));
    }

    #[test]
    fn unrelated_identifiers_are_not_the_same_artefact() {
        for other in [
            String::from("org.example::openEHR-PROC-WORK_PLAN.other_plan.v1.0.0"),
            String::from("org.other::openEHR-PROC-WORK_PLAN.synthetic_plan.v1.0.0"),
            String::from("org.example::openEHR-PROC-TASK_DEFINITION.synthetic_plan.v1.0.0"),
            String::from("org.example::synthetic_plan.v1.0.0"),
            plan("1.0"),
            plan("1.0.0-gamma"),
            String::from("no-version"),
        ] {
            assert!(!same_artefact(&plan("1.0.0"), &other), "{other}");
        }
    }

    #[test]
    fn the_listing_is_filtered_to_the_artefact_of_each_kind() {
        assert_eq!(
            Some(vec![
                ("namespace", "org.example"),
                ("concept", "synthetic_plan"),
                ("class", "WORK_PLAN"),
            ]),
            filters(&plan("1.0.0-rc.1"))
        );
        assert_eq!(
            Some(vec![
                ("namespace", "org.example"),
                ("concept", "synthetic_module")
            ]),
            filters("org.example::synthetic_module.v2.0.0")
        );
        for refused in [
            "no-version",
            "org.example::synthetic_module.v2.0",
            "synthetic.v1.0.0",
        ] {
            assert_eq!(None, filters(refused), "{refused}");
        }
    }

    #[test]
    fn the_versions_take_the_order_of_their_precedence() {
        let mut labels = vec![
            "1.0.0",
            "1.0.0-rc.1",
            "1.0.0-alpha.2",
            "1.0.0-beta",
            "0.9.0",
            "1.0.0-alpha.10",
        ];
        labels.sort_by_key(|label| precedence(label));
        assert_eq!(
            vec![
                "0.9.0",
                "1.0.0-alpha.2",
                "1.0.0-alpha.10",
                "1.0.0-beta",
                "1.0.0-rc.1",
                "1.0.0"
            ],
            labels
        );
        for refused in ["01.0.0", "1.0", "1.0.0.0", "1.0.0-rc.01", "1.0.0-x"] {
            assert_eq!(None, precedence(refused), "{refused}");
        }
    }

    #[test]
    fn the_other_versions_are_listed_latest_first() {
        let loaded = [
            plan("1.0.0"),
            plan("1.1.0-rc.1"),
            String::from("org.example::unrelated.v2.0.0"),
            plan("1.1.0"),
        ];
        assert_eq!(
            vec![plan("1.1.0"), plan("1.0.0")],
            others(&plan("1.1.0-rc.1"), loaded.iter().map(String::as_str))
        );
    }

    #[test]
    fn the_last_published_version_precedes_the_release_compared() {
        let loaded = [
            plan("1.0.0"),
            plan("1.1.0"),
            plan("1.2.0"),
            plan("1.2.0-rc.1"),
            plan("1.1.5-rc.1"),
        ];
        let ids = || loaded.iter().map(String::as_str);
        assert_eq!(
            Some(plan("1.1.0").as_str()),
            last_published(&plan("1.2.0-rc.1"), ids())
        );
        assert_eq!(
            Some(plan("1.1.0").as_str()),
            last_published(&plan("1.2.0"), ids())
        );
        assert_eq!(None, last_published(&plan("1.0.0"), ids()));
    }
}
