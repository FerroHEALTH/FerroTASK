// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Decision Modules 3.0.0 draft's schema, read from the class and
//! enumeration tables of the chapters `docs/drafts/cds/master*.adoc`.

use crate::Error;
use crate::bmm::{self, ClassParts, Generics, ListLower, upsert};
use crate::json::{Json, Obj, render};
use crate::text::backticked;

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

/// The generic roots a property may have besides `List`.
const GENERICS: Generics = Generics(&["Hash", "Interval"]);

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
/// Returns an error when a class table lies in a chapter that defines no
/// package, or a table is not closed.
pub(crate) fn generate(chapters: &[Chapter]) -> Result<String, Error> {
    let mut classes: Vec<(String, Json, &'static str)> = Vec::new();
    for chapter in chapters {
        let lines: Vec<&str> = chapter.text.lines().collect();
        for (at, line) in lines.iter().enumerate() {
            let Some((name, is_enum)) = table_header(line) else {
                continue;
            };
            let package = package_of(&chapter.name, name)?;
            let body = table_body(&lines, at).ok_or_else(|| Error::Unclosed {
                class: name.to_owned(),
            })?;
            let json = table(name, is_enum, body);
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

/// A table header `=== NAME class` or `=== NAME enumeration`.
fn table_header(line: &str) -> Option<(&str, bool)> {
    let rest = line.strip_prefix("=== ")?;
    let (name, kind) = rest.split_once(' ')?;
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    match kind {
        "class" if ok => Some((name, false)),
        "enumeration" if ok => Some((name, true)),
        _ => None,
    }
}

/// The lines between the `|===` that opens the table after line `at` and
/// the `|===` that closes it.
fn table_body<'a>(lines: &'a [&'a str], at: usize) -> Option<&'a [&'a str]> {
    let open = lines
        .iter()
        .skip(at.saturating_add(1))
        .position(|l| l.ends_with("|==="))?;
    let start = at.saturating_add(2).saturating_add(open);
    let len = lines
        .iter()
        .skip(start)
        .position(|l| l.starts_with("|==="))?;
    lines.get(start..start.saturating_add(len))
}

/// A type with its type parameter widened to its constraint.
fn widen(t: &str) -> String {
    let t = t.trim().trim_matches('`');
    if t == "T" {
        return "Any".to_owned();
    }
    t.replace("Interval<T>", "Interval<Ordered>")
        .replace("List<T>", "List<Any>")
}

/// The cell text that follows line `from`: every line up to an empty line
/// or the next `h|` cell, with `prefix` removed from each and the lines
/// joined by spaces.
fn cell_text(lines: &[&str], from: usize, prefix: &str) -> (String, usize) {
    let mut j = from;
    let mut parts = Vec::new();
    while let Some(line) = lines.get(j) {
        if line.trim().is_empty() || line.starts_with("h|") {
            break;
        }
        parts.push(line.strip_prefix(prefix).unwrap_or(line).trim().to_owned());
        j = j.saturating_add(1);
    }
    (parts.join(" ").trim().to_owned(), j)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    Attributes,
    Functions,
    Invariants,
}

/// One class or enumeration definition from its table body.
fn table(name: &str, is_enum: bool, lines: &[&str]) -> Json {
    let head = lines
        .iter()
        .take(3)
        .any(|l| l.contains("(abstract)") || l.starts_with(&format!("2+^h|*__{name}__*")));
    let mut parts = ClassParts {
        name: name.to_owned(),
        is_abstract: head,
        ..ClassParts::default()
    };
    let mut description = String::new();
    let mut items = Vec::new();
    let mut section = Section::None;
    let mut i = 0;
    while let Some(line) = lines.get(i) {
        if line.starts_with("h|*Description*") {
            let (text, j) = cell_text(lines, i.saturating_add(1), "2+a|");
            description = text;
            i = j;
            continue;
        }
        if line.starts_with("h|*Inherit*") {
            let next = lines.get(i.saturating_add(1)).copied().unwrap_or_default();
            parts.ancestors = backticked(next, |c| {
                c.is_ascii_alphanumeric() || matches!(c, '_' | '<' | '>')
            });
            i = i.saturating_add(2);
            continue;
        }
        let switch = [
            ("h|*Attributes*", Section::Attributes),
            ("h|*Functions*", Section::Functions),
            ("h|*Invariants*", Section::Invariants),
        ]
        .into_iter()
        .find(|(p, _)| line.starts_with(p));
        if let Some((_, s)) = switch {
            section = s;
            i = i.saturating_add(1);
            continue;
        }
        if section == Section::Invariants {
            if let Some((inv, text)) = invariant(line) {
                upsert(&mut parts.invariants, inv, Json::str(text));
            }
            i = i.saturating_add(1);
            continue;
        }
        let next = lines.get(i.saturating_add(1)).copied().unwrap_or_default();
        if let (Some(card), Some(sig)) = (
            cardinality_cell(line),
            next.strip_prefix('|').filter(|s| s.starts_with('*')),
        ) {
            let (doc, j) = cell_text(lines, i.saturating_add(2), "a|");
            if is_enum {
                if let Some(item) = sig
                    .strip_prefix('*')
                    .and_then(|s| s.split_once('*'))
                    .map(|(n, _)| n)
                    .filter(|n| !n.is_empty())
                {
                    items.push(item.to_owned());
                }
            } else if section == Section::Attributes {
                if let Some((attr, ty)) = attribute_sig(sig) {
                    let d = format!("`{name}.{attr}`: {doc}");
                    let p = bmm::property(
                        attr,
                        &widen(ty),
                        card,
                        d,
                        ListLower::FromCardinality,
                        GENERICS,
                    );
                    upsert(&mut parts.properties, attr, p);
                }
            } else if section == Section::Functions
                && let Some((f, params, res)) = function_sig(sig)
            {
                upsert(
                    &mut parts.functions,
                    f,
                    function(name, f, params, &widen(res), &doc),
                );
            }
            i = j;
            continue;
        }
        i = i.saturating_add(1);
    }
    let documentation = format!("CDS 3.0.0-draft, {name}: {description}");
    if is_enum {
        return bmm::enumeration(name, documentation, &items);
    }
    parts.documentation = documentation;
    parts.into_json()
}

/// The cardinality in a cell line `h|` or `h|*N..M*`, empty for none.
fn cardinality_cell(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("h|")?;
    if rest.is_empty() {
        return Some("");
    }
    let card = rest.strip_prefix('*')?.strip_suffix('*')?;
    let b = card.as_bytes();
    let ok = b.len() == 4
        && b.first().is_some_and(u8::is_ascii_digit)
        && b.get(1..3) == Some(b"..")
        && b.get(3).is_some_and(u8::is_ascii_digit);
    ok.then_some(card)
}

/// True for a character of a feature name in a signature cell.
fn is_name(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'
}

/// The name and type of an attribute signature ``*name*: `Type` ``.
fn attribute_sig(sig: &str) -> Option<(&str, &str)> {
    let (name, rest) = sig.strip_prefix('*')?.split_once('*')?;
    let ty = rest.strip_prefix(": `")?.strip_suffix('`')?;
    (!name.is_empty() && name.chars().all(is_name) && !ty.is_empty()).then_some((name, ty))
}

/// The name, parameter text and result type of a function signature
/// ``*name* (params): `Type` `` or ``*name*: `Type` ``.
fn function_sig(sig: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = sig.strip_prefix('*')?.split_once('*')?;
    if name.is_empty() || !name.chars().all(is_name) {
        return None;
    }
    if let Some(inner) = rest.strip_prefix(" (") {
        let close = inner.rfind("): `")?;
        let params = inner.get(..close)?;
        let res = inner.get(close.saturating_add(4)..)?.strip_suffix('`')?;
        return (!res.is_empty()).then_some((name, params, res));
    }
    let res = rest.strip_prefix(": `")?.strip_suffix('`')?;
    (!res.is_empty()).then_some((name, "", res))
}

/// The parameters of a signature such as ``a, b: `T`, c: `U` ``, each with
/// its widened type.
fn parameters(params: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = params.chars().collect();
    let mut out = Vec::new();
    let mut p = 0;
    while p < chars.len() {
        if let Some((names, ty, end)) = parameter_group(&chars, p) {
            out.extend(names.into_iter().map(|n| (n, widen(&ty))));
            p = end;
        } else {
            p = p.saturating_add(1);
        }
    }
    out
}

/// One group such as ``a, b: `T` `` starting at `p`: its names, its type and the index
/// after its closing backtick.
fn parameter_group(chars: &[char], p: usize) -> Option<(Vec<String>, String, usize)> {
    let mut names = Vec::new();
    let mut k = p;
    loop {
        let start = k;
        while chars.get(k).copied().is_some_and(is_name) {
            k = k.saturating_add(1);
        }
        if k == start {
            return None;
        }
        names.push(chars.get(start..k)?.iter().collect::<String>());
        let rest: String = chars.get(k..)?.iter().take(3).collect();
        if rest == ": `" {
            k = k.saturating_add(3);
            break;
        }
        if rest.starts_with(", ") {
            k = k.saturating_add(2);
            continue;
        }
        return None;
    }
    let start = k;
    while chars.get(k).is_some_and(|c| *c != '`') {
        k = k.saturating_add(1);
    }
    if k == start || chars.get(k) != Some(&'`') {
        return None;
    }
    let ty: String = chars.get(start..k)?.iter().collect();
    Some((names, ty, k.saturating_add(1)))
}

/// One function definition of class `class`.
fn function(class: &str, name: &str, params: &str, result: &str, doc: &str) -> Json {
    let ps = parameters(params);
    let mut members: Vec<(String, Json)> = Vec::new();
    for (n, t) in &ps {
        upsert(&mut members, n, bmm::parameter(n, t, true));
    }
    Obj::default()
        .put("name", Json::str(name))
        .put(
            "documentation",
            Json::str(format!("`{class}.{name}()`: {doc}")),
        )
        .put_some(
            "parameters",
            (!members.is_empty()).then_some(Json::Obj(members)),
        )
        .put("result", bmm::result_type(result, true))
        .done()
}

/// An invariant line `* *Name*: text`.
fn invariant(line: &str) -> Option<(&str, String)> {
    let rest = line.strip_prefix("* *")?;
    let (name, text) = rest.split_once("*: ")?;
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| (name, text.trim().to_owned()))
}
