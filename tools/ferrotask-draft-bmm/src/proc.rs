// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Task Planning 2.0.0 draft's schema, read from the class tables and
//! the enumeration table of `docs/drafts/proc/openehr_proc.adoc`.

use crate::Error;
use crate::bmm::{self, Generics, upsert};
use crate::json::{Json, Obj, render};
use crate::table::{self, Flavour};
use crate::text::{backticked, first_sentence, is_lower_name};

/// The text, relative to the repository root.
pub(crate) const TEXT: &str = "docs/drafts/proc/openehr_proc.adoc";
/// The schema, relative to the repository root.
pub(crate) const SCHEMA: &str = "docs/drafts/proc/openehr_proc_2.0.0-draft.bmm.json";

const DEFINITION: &str = "org.openehr.proc.definition";
const EXECUTION: &str = "org.openehr.proc.execution";
const HISTORY: &str = "org.openehr.proc.history";
const BINDING: &str = "org.openehr.proc.binding";

/// The chapter anchors in document order, each with the package of the
/// classes it defines; `None` past the last chapter that defines classes.
const CHAPTERS: &[(&str, Option<&str>)] = &[
    ("[#_definition_model]", Some(DEFINITION)),
    ("[#_execution_model]", Some(EXECUTION)),
    ("[#_history_model]", Some(HISTORY)),
    ("[#_timing_and_events]", Some(DEFINITION)),
    ("[#_decision_calls]", Some(DEFINITION)),
    ("[#_service_model]", Some(EXECUTION)),
    ("[#_rest_binding]", Some(BINDING)),
    ("[#_conformance]", None),
];

/// The enumerations outside the definition package; every other one is in
/// it.
const ENUM_PACKAGES: &[(&str, &str)] = &[
    ("TASK_STATE", EXECUTION),
    ("TASK_TRANSITION", EXECUTION),
    ("EXECUTION_STATUS", EXECUTION),
    ("CALLBACK_OUTCOME", EXECUTION),
    ("PROPOSAL_KIND", EXECUTION),
    ("PROPOSAL_STATE", EXECUTION),
    ("HOLD_CAUSE", EXECUTION),
    ("HOLD_STATE", EXECUTION),
    ("EVENT_SOURCE", HISTORY),
    ("ALLOCATION_KIND", HISTORY),
    ("DISPATCH_KIND", HISTORY),
    ("CONTEXT_EVENT_KIND", HISTORY),
    ("STRUCTURE_EVENT_KIND", HISTORY),
];

/// The PROC schema writes no generic function parameter or result.
const FLAVOUR: Flavour = Flavour {
    generics: Generics(&["Interval"]),
    generic_functions: false,
};

const DESCRIPTION: &str = "openEHR Task Planning 2.0.0, a FerroHEALTH-authored draft (Cadasto B.V.); unofficial, no openEHR publication. Structure only; the specification text is docs/drafts/proc/openehr_proc.adoc, from whose class tables this schema is derived. Licence: CC BY-SA 3.0, copyright Cadasto B.V.";

/// The schema header, before the packages and the class definitions.
fn header() -> Obj {
    let includes = [
        "openehr_base_1.3.0",
        "openehr_rm_1.2.0",
        "openehr_cds_3.0.0-draft",
    ]
    .iter()
    .fold(Obj::default(), |o, id| {
        o.put(id, Obj::default().put("id", Json::str(*id)).done())
    });
    Obj::default()
        .put("bmm_version", Json::str("2.4"))
        .put("rm_publisher", Json::str("openehr"))
        .put("schema_name", Json::str("proc"))
        .put("rm_release", Json::str("2.0.0-draft"))
        .put("schema_revision", Json::str("2.0.0-draft.3"))
        .put("schema_lifecycle_state", Json::str("draft"))
        .put("schema_description", Json::str(DESCRIPTION))
        .put("schema_author", Json::str("FerroHEALTH (Cadasto B.V.)"))
        .put("includes", includes.done())
}

/// The line index of the first line holding `marker`.
fn line_of(lines: &[&str], marker: &str) -> Result<usize, Error> {
    lines
        .iter()
        .position(|l| l.contains(marker))
        .ok_or_else(|| Error::Missing {
            file: TEXT,
            marker: marker.to_owned(),
        })
}

/// The package of a class whose table starts at line `at`.
fn package_at(marks: &[(usize, Option<&'static str>)], at: usize) -> Option<&'static str> {
    marks
        .iter()
        .rev()
        .find(|(line, _)| at >= *line)
        .and_then(|(_, p)| *p)
}

/// Collects the classes and enumerations by package, in document order.
#[derive(Debug, Default)]
struct Packages {
    order: Vec<(&'static str, Vec<String>)>,
}

impl Packages {
    fn new() -> Self {
        Self {
            order: [DEFINITION, EXECUTION, HISTORY, BINDING]
                .iter()
                .map(|p| (*p, Vec::new()))
                .collect(),
        }
    }

    fn add(&mut self, package: &str, class: &str) {
        if let Some((_, classes)) = self.order.iter_mut().find(|(p, _)| *p == package) {
            classes.push(class.to_owned());
        }
    }
}

/// The schema, rendered, from the text.
///
/// # Errors
/// Returns an error when a chapter anchor the reader relies on is missing or
/// a class table lies outside a chapter that defines classes.
pub(crate) fn generate(text: &str) -> Result<String, Error> {
    let lines: Vec<&str> = text.lines().collect();
    let mut marks = Vec::with_capacity(CHAPTERS.len());
    for (anchor, package) in CHAPTERS {
        marks.push((line_of(&lines, anchor)?, *package));
    }
    let mut classes: Vec<(String, Json)> = Vec::new();
    let mut packages = Packages::new();
    for (at, line) in lines.iter().enumerate() {
        let Some((name, rest)) = table::class_header(line) else {
            continue;
        };
        let package = package_at(&marks, at).ok_or_else(|| Error::Outside {
            file: TEXT,
            class: name.to_owned(),
        })?;
        let end = lines
            .iter()
            .skip(at.saturating_add(1))
            .position(|l| l.starts_with("|==="))
            .map_or(lines.len(), |k| at.saturating_add(1).saturating_add(k));
        let block = trim_empty(lines.get(at.saturating_add(1)..end).unwrap_or_default());
        upsert(&mut classes, name, table::class(name, rest, block, FLAVOUR));
        packages.add(package, name);
    }
    let start = line_of(&lines, "[#_enumerations]")?;
    let stop = line_of(&lines, "[appendix]")?;
    for line in lines.get(start..stop).unwrap_or_default() {
        let Some((name, items, doc)) = enumeration_row(line) else {
            continue;
        };
        upsert(
            &mut classes,
            &name,
            bmm::enumeration(&name, first_sentence(&doc), &items),
        );
        let package = ENUM_PACKAGES
            .iter()
            .find(|(e, _)| *e == name)
            .map_or(DEFINITION, |(_, p)| *p);
        packages.add(package, &name);
    }
    let packages_json = packages
        .order
        .into_iter()
        .fold(Obj::default(), |o, (p, cs)| {
            o.put(
                p,
                Obj::default()
                    .put("name", Json::str(p))
                    .put("classes", Json::strs(&cs))
                    .done(),
            )
        });
    let schema = header()
        .put("packages", packages_json.done())
        .put("class_definitions", Json::Obj(classes))
        .done();
    Ok(render(&schema, 2))
}

/// The lines with the empty lines at both ends left out.
fn trim_empty<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
    let first = lines
        .iter()
        .position(|l| !l.is_empty())
        .unwrap_or(lines.len());
    let last = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(first, |k| k.saturating_add(1));
    lines.get(first..last.max(first)).unwrap_or_default()
}

/// One row of the enumeration table: its name, its items and its meaning.
fn enumeration_row(line: &str) -> Option<(String, Vec<String>, String)> {
    let rest = line.strip_prefix("|`")?;
    let (name, rest) = rest.split_once("` |")?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
        return None;
    }
    let split = rest.get(1..)?.find(" |")?.saturating_add(1);
    let items = rest.get(..split)?;
    let doc = rest.get(split.saturating_add(2)..)?;
    if doc.is_empty() {
        return None;
    }
    Some((
        name.to_owned(),
        backticked(items, is_lower_name),
        doc.to_owned(),
    ))
}
