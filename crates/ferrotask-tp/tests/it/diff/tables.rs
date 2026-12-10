// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The class tables of the patched TP text: the `AsciiDoc` tables under
//! `docs/UML/classes/` that TP §5, §6 and §10 include.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One attribute row: its name, whether it is `1..1`, and its type text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Attribute {
    pub(super) name: String,
    pub(super) mandatory: bool,
    pub(super) type_name: String,
}

/// One class table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Table {
    pub(super) name: String,
    pub(super) generics: Vec<String>,
    pub(super) is_enumeration: bool,
    pub(super) is_abstract: bool,
    pub(super) inherit: Vec<String>,
    pub(super) attributes: Vec<Attribute>,
    pub(super) literals: Vec<String>,
}

/// The TP chapters whose class tables the diff test reads: §5, §6 and §10.
const CHAPTERS: &[&str] = &["master05-", "master06-", "master10-"];

/// The patched PROC tree, applied by `scripts/vendor/apply-patches.sh` into
/// a directory that lives as long as the value.
pub(super) struct Patched {
    dir: tempfile::TempDir,
}

impl Patched {
    /// Applies the PROC patches to a fresh copy of the vendored text.
    pub(super) fn apply() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = tempfile::tempdir().expect("a temporary directory");
        let status = Command::new("bash")
            .arg(root.join("scripts/vendor/apply-patches.sh"))
            .arg("--into")
            .arg(dir.path())
            .arg("proc")
            .status()
            .expect("apply-patches.sh runs");
        assert!(status.success(), "apply-patches.sh failed: {status}");
        Self { dir }
    }

    fn docs(&self) -> PathBuf {
        self.dir.path().join("proc/docs")
    }

    /// Every class table TP §5, §6 and §10 include, parsed.
    pub(super) fn tables(&self) -> Vec<Table> {
        let tp = self.docs().join("task_planning");
        let mut files = BTreeSet::new();
        for entry in std::fs::read_dir(&tp).expect("the TP chapters list") {
            let name = entry
                .expect("an entry")
                .file_name()
                .into_string()
                .expect("UTF-8");
            if !CHAPTERS.iter().any(|c| name.starts_with(c)) {
                continue;
            }
            let text = std::fs::read_to_string(tp.join(&name)).expect("the chapter reads");
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("include::{uml_export_dir}/classes/") {
                    files.insert(rest.split_once('[').expect("an include").0.to_owned());
                }
            }
        }
        let classes = self.docs().join("UML/classes");
        files
            .iter()
            .map(|f| parse(&std::fs::read_to_string(classes.join(f)).expect("the table reads")))
            .collect()
    }
}

/// Removes the `AsciiDoc` link and cross-reference markup, keeping each
/// link's text.
fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    loop {
        let link = rest.find("link:");
        let xref = rest.find("<<_");
        match (link, xref) {
            (Some(l), x) if x.is_none_or(|x| l < x) => {
                let (before, after) = rest.split_at(l);
                out.push_str(before);
                let (_, text) = after.split_once('[').expect("a link carries its text");
                let (text, tail) = text.split_once(']').expect("a link text closes");
                out.push_str(text.trim_end_matches('^'));
                rest = tail;
            }
            (_, Some(x)) => {
                let (before, after) = rest.split_at(x);
                out.push_str(before);
                let (_, text) = after
                    .split_once(',')
                    .expect("a cross reference carries its text");
                let (text, tail) = text.split_once(">>").expect("a cross reference closes");
                out.push_str(text);
                rest = tail;
            }
            _ => {
                out.push_str(rest);
                break;
            }
        }
    }
    out.replace(['`', '*'], "").trim().to_owned()
}

/// Parses one class table.
pub(super) fn parse(text: &str) -> Table {
    let lines: Vec<&str> = text.lines().collect();
    let mut t = Table {
        name: String::new(),
        generics: Vec::new(),
        is_enumeration: lines[0].ends_with(" Enumeration"),
        is_abstract: false,
        inherit: Vec::new(),
        attributes: Vec::new(),
        literals: Vec::new(),
    };
    let mut section = "";
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if t.name.is_empty() && line.starts_with("2+^h|*") {
            let raw = line.trim_start_matches("2+^h|").trim_matches('*');
            let raw = raw.strip_prefix("__").unwrap_or(raw);
            let raw = raw.strip_suffix("__").unwrap_or(raw);
            t.is_abstract = raw.contains("(abstract)");
            let raw = raw.replace("(abstract)", "");
            match raw.trim().split_once('<') {
                Some((n, g)) => {
                    t.name = n.trim().to_owned();
                    t.generics = g
                        .trim_end_matches('>')
                        .split(',')
                        .map(|p| p.trim().to_owned())
                        .collect();
                }
                None => raw.trim().clone_into(&mut t.name),
            }
        } else if line.starts_with("h|*Inherit*") {
            t.inherit = clean(lines[i + 1].trim_start_matches("2+|"))
                .split(',')
                .map(|a| a.trim().to_owned())
                .filter(|a| !a.is_empty())
                .collect();
        } else if let Some(s) = ["Attributes", "Functions", "Invariants", "Constants"]
            .into_iter()
            .find(|s| line.starts_with(&format!("h|*{s}*")))
        {
            section = s;
        } else if section == "Attributes" && t.is_enumeration && line == "h|" {
            t.literals.push(clean(lines[i + 1].trim_start_matches('|')));
        } else if matches!(section, "Attributes" | "Functions") && line.starts_with("h|*") {
            let mut card = line.to_owned();
            let mut j = i + 1;
            while card.matches('*').count() < 2 || !card.trim_end().ends_with('*') {
                card.push(' ');
                card.push_str(lines[j]);
                j += 1;
            }
            let mut sig = lines[j].to_owned();
            while sig.ends_with(" +") {
                j += 1;
                sig.truncate(sig.len() - 2);
                sig.push(' ');
                sig.push_str(lines[j]);
            }
            if section == "Attributes" {
                let sig = clean(sig.trim_start_matches('|'));
                let (name, type_name) = sig.split_once(':').expect("an attribute is typed");
                t.attributes.push(Attribute {
                    name: name.trim().to_owned(),
                    mandatory: card.contains("1..1"),
                    type_name: type_name.replace(' ', ""),
                });
            }
            i = j;
        }
        i += 1;
    }
    t
}
