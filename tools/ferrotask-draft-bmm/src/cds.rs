// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Decision Modules 3.0.0 draft's schema, read from the class and
//! enumeration tables of the chapters `docs/drafts/cds/master*.adoc`.

use crate::Error;
use crate::bmm::Generics;
use crate::json::{Json, Obj, render};
use crate::table::{self, Flavour};

/// The chapters' directory, relative to the repository root.
pub(crate) const DIR: &str = "docs/drafts/cds";
/// The schema, relative to the repository root.
pub(crate) const SCHEMA: &str = "docs/drafts/cds/openehr_cds_3.0.0-draft.bmm.json";

/// The package of the classes each chapter defines, by the chapter file's
/// name prefix; a chapter not listed defines none.
const CHAPTER_PACKAGES: &[(&str, &str)] = &[
    ("master03", "org.openehr.cds.module"),
    ("master04", "org.openehr.cds.logic"),
    ("master06", "org.openehr.cds.data"),
    ("master07", "org.openehr.cds.terminology"),
    ("master08", "org.openehr.cds.logic"),
    ("master09", "org.openehr.cds.output"),
    ("master10", "org.openehr.cds.result"),
    ("master11", "org.openehr.cds.test"),
    ("master14", "org.openehr.cds.binding"),
];

/// The classes whose package differs from their chapter's, as the chapter
/// says (master04: `DECISION_CONTEXT` in `org.openehr.cds.context`).
const CLASS_PACKAGES: &[(&str, &str)] = &[("DECISION_CONTEXT", "org.openehr.cds.context")];

const DESCRIPTION: &str = "openEHR Decision Modules (CDS 3.0.0-draft), the FerroHEALTH-authored successor draft to GDL2: the module, logic, context, data, terminology, output, result and test packages, built from the class tables of docs/drafts/cds in FerroHEALTH/FerroTASK. Unofficial: not an openEHR publication. Function signatures with a type parameter are widened to its constraint (T to Any; Interval<T> to Interval<Ordered>); the specification text is the authority. Licence: CC BY-SA 3.0, copyright Cadasto B.V.";

/// The CDS schema writes generic function parameters and results.
const FLAVOUR: Flavour = Flavour {
    generics: Generics(&["Hash", "Interval"]),
    generic_functions: true,
};

/// The schema header, before the packages and the class definitions.
fn header() -> Obj {
    let includes = ["openehr_base_1.3.0", "openehr_rm_1.2.0"]
        .iter()
        .fold(Obj::default(), |o, id| {
            o.put(id, Obj::default().put("id", Json::str(*id)).done())
        });
    Obj::default()
        .put("bmm_version", Json::str("2.4"))
        .put("rm_publisher", Json::str("openehr"))
        .put("schema_name", Json::str("cds"))
        .put("rm_release", Json::str("3.0.0-draft"))
        .put("schema_revision", Json::str("3.0.0-draft.3"))
        .put("schema_lifecycle_state", Json::str("draft"))
        .put("schema_description", Json::str(DESCRIPTION))
        .put(
            "schema_author",
            Json::str("FerroHEALTH (FerroHEALTH/FerroTASK#450), draft for review"),
        )
        .put("includes", includes.done())
}

/// One chapter: its file name and its text.
#[derive(Debug)]
pub(crate) struct Chapter {
    /// The file name, such as `master03-module_model.adoc`.
    pub(crate) name: String,
    /// The text.
    pub(crate) text: String,
}

/// The schema, rendered, from the chapters in file name order.
///
/// # Errors
/// Returns an error when a class or enumeration table lies in a chapter
/// that defines no package, or an enumeration table cannot be read.
pub(crate) fn generate(chapters: &[Chapter]) -> Result<String, Error> {
    let mut classes: Vec<(String, Json, &'static str)> = Vec::new();
    for chapter in chapters {
        let lines: Vec<&str> = chapter.text.lines().collect();
        for (at, line) in lines.iter().enumerate() {
            let (name, json) = if let Some((name, rest)) = table::class_header(line) {
                (
                    name,
                    table::class(name, rest, table::body(&lines, at), FLAVOUR),
                )
            } else if let Some(name) = table::enumeration_header(line) {
                let json = table::enumeration(name, table::body(&lines, at)).map_err(|source| {
                    Error::Enumeration {
                        file: chapter.name.clone(),
                        enumeration: name.to_owned(),
                        source,
                    }
                })?;
                (name, json)
            } else {
                continue;
            };
            let package = package_of(&chapter.name, name)?;
            if let Some(slot) = classes.iter_mut().find(|(n, _, _)| n == name) {
                *slot = (name.to_owned(), json, package);
            } else {
                classes.push((name.to_owned(), json, package));
            }
        }
    }
    classes.sort_by(|a, b| a.0.cmp(&b.0));
    let mut packages: Vec<(&str, Vec<String>)> = Vec::new();
    for (name, _, package) in &classes {
        if let Some((_, list)) = packages.iter_mut().find(|(p, _)| p == package) {
            list.push(name.clone());
        } else {
            packages.push((package, vec![name.clone()]));
        }
    }
    packages.sort_by(|a, b| a.0.cmp(b.0));
    let packages_json = packages.into_iter().fold(Obj::default(), |o, (p, cs)| {
        o.put(
            p,
            Obj::default()
                .put("name", Json::str(p))
                .put("classes", Json::strs(&cs))
                .done(),
        )
    });
    let defs = classes.into_iter().map(|(n, j, _)| (n, j)).collect();
    let schema = header()
        .put("packages", packages_json.done())
        .put("class_definitions", Json::Obj(defs))
        .done();
    Ok(render(&schema, 4))
}

/// The package of `class`, defined in the chapter file `file`.
fn package_of(file: &str, class: &str) -> Result<&'static str, Error> {
    if let Some((_, p)) = CLASS_PACKAGES.iter().find(|(c, _)| *c == class) {
        return Ok(p);
    }
    CHAPTER_PACKAGES
        .iter()
        .find(|(prefix, _)| file.starts_with(prefix))
        .map(|(_, p)| *p)
        .ok_or_else(|| Error::Outside {
            file: DIR,
            class: class.to_owned(),
        })
}
