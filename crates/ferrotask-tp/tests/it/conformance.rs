// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's PROC 2.0.0 conformance cases (`conformance/tp-cases/`), one
//! or more per rule of the draft's Conformance chapter, held by the pass
//! list `scripts/checks/conformance.sh` renders as the "TP cases" badge.
//!
//! A case is our own format, no specification governs it: a rule, a title,
//! the decision modules it loads (a CDS worked module by `source`, the
//! paired `sepsis_screen` unless it names another, with JSON Patch
//! `edits`), the ADL2 archetypes and templates it
//! loads from `conformance/tp-cases/templates/`, and steps (`load`, `validate`,
//! `set_lifecycle_state`, and `decide`, the decision call at a pointer
//! evaluated against a stubbed service, in the `decide` module) over a
//! definition that is the draft's worked
//! example with JSON Patch edits (RFC 6902 `add`, `replace`, `remove`) or a
//! document of its own, each with the outcome it expects: `accepted`, the
//! refusals by rule, invariant and JSON pointer, or the member the reader
//! refuses. A rule whose engine part has not landed is a `pending` line of
//! the pass list naming the issue that builds it.
//!
//! The run is held to the committed list: a case that passes and is not
//! listed, or a listed pass that fails, fails this test, and so does a rule
//! of the draft that has neither a case nor a pending line.
//! `FERROTASK_PASS_LIST=write` rewrites the list from the run.

#![expect(
    clippy::disallowed_types,
    reason = "a case is canonical JSON that the runner edits member by member"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_tp::library::{Library, LoadError};
use ferrotask_tp::template::Templates;
use openehr_cds::draft::cds_3_0::module::module_kind::ModuleKind;
use serde_json::Value;

use crate::support::Modules;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn corpus() -> PathBuf {
    root().join("conformance/tp-cases")
}

/// Every `*.case.json` under `dir`, by its path relative to the corpus, in
/// order.
fn case_files(dir: &Path, out: &mut BTreeMap<String, PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("the case directory reads")
        .map(|entry| entry.expect("an entry reads").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            case_files(&path, out);
        } else if path.to_string_lossy().ends_with(".case.json") {
            let relative = path
                .strip_prefix(corpus())
                .expect("under the corpus")
                .to_string_lossy()
                .into_owned();
            out.insert(relative, path);
        }
    }
}

/// The rule ids of the draft's Conformance tables, such as `D1` or `E27`.
fn draft_rules() -> BTreeSet<String> {
    let text = std::fs::read_to_string(root().join("docs/drafts/proc/openehr_proc.adoc"))
        .expect("the draft reads");
    text.lines()
        .filter_map(|line| {
            let id = line.strip_prefix('|')?.split(' ').next()?;
            let (letter, number) = id.split_at_checked(1)?;
            (["D", "E", "H", "W", "S"].contains(&letter)
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit()))
            .then(|| id.to_owned())
        })
        .collect()
}

/// Applies the JSON Patch operations `edits` to `document`.
fn patch(document: &mut Value, edits: &[Value]) -> Result<(), String> {
    for edit in edits {
        let op = edit["op"].as_str().ok_or("an edit has no op")?;
        let path = edit["path"].as_str().ok_or("an edit has no path")?;
        let (parent, last) = path
            .rsplit_once('/')
            .ok_or("an edit's path has no member")?;
        let last = last.replace("~1", "/").replace("~0", "~");
        let target = document
            .pointer_mut(parent)
            .ok_or_else(|| format!("no member at {parent}"))?;
        match (op, target) {
            ("add" | "replace", Value::Object(members)) => {
                if op == "replace" && !members.contains_key(&last) {
                    return Err(format!("nothing to replace at {path}"));
                }
                members.insert(last, edit["value"].clone());
            }
            ("add", Value::Array(items)) if last == "-" => items.push(edit["value"].clone()),
            ("add", Value::Array(items)) => {
                let index: usize = last
                    .parse()
                    .map_err(|_bad| format!("bad index in {path}"))?;
                if index > items.len() {
                    return Err(format!("index past the end in {path}"));
                }
                items.insert(index, edit["value"].clone());
            }
            ("replace", Value::Array(items)) => {
                let index: usize = last
                    .parse()
                    .map_err(|_bad| format!("bad index in {path}"))?;
                *items
                    .get_mut(index)
                    .ok_or_else(|| format!("no item at {path}"))? = edit["value"].clone();
            }
            ("remove", Value::Object(members)) => {
                members
                    .remove(&last)
                    .ok_or_else(|| format!("nothing to remove at {path}"))?;
            }
            ("remove", Value::Array(items)) => {
                let index: usize = last
                    .parse()
                    .map_err(|_bad| format!("bad index in {path}"))?;
                if index >= items.len() {
                    return Err(format!("no item at {path}"));
                }
                items.remove(index);
            }
            _ => return Err(format!("the edit {op} does not apply at {path}")),
        }
    }
    Ok(())
}

/// The definition a step names, as canonical JSON bytes.
fn definition(spec: &Value) -> Result<Vec<u8>, String> {
    let mut document = match (spec.get("base"), spec.get("document")) {
        (Some(base), None) => {
            let name = base.as_str().ok_or("base is no name")?;
            let path = root().join(format!("docs/drafts/proc/examples/{name}.work_plan.json"));
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
        }
        (None, Some(document)) => document.clone(),
        _ => return Err("a definition names exactly one of base and document".to_owned()),
    };
    if let Some(edits) = spec.get("edits") {
        patch(&mut document, edits.as_array().ok_or("edits is no list")?)?;
    }
    serde_json::to_vec(&document).map_err(|e| e.to_string())
}

/// The outcome of a step as the case format writes it.
fn outcome<T>(result: Result<T, LoadError>) -> Value {
    match result {
        Ok(_) => Value::from("accepted"),
        Err(LoadError::Read(error)) => serde_json::json!({ "unread": error.pointer() }),
        Err(LoadError::Refused(refusals)) => {
            let refused: Vec<Value> = refusals
                .iter()
                .map(|refusal| {
                    let mut entry = serde_json::json!({
                        "rule": refusal.rule().to_string(),
                        "path": refusal.path,
                    });
                    if let Some(invariant) = refusal.invariant() {
                        entry["invariant"] = invariant.into();
                    }
                    entry
                })
                .collect();
            serde_json::json!({ "refused": refused })
        }
        Err(other) => serde_json::json!({ "error": other.to_string() }),
    }
}

fn module_kind(kind: &str) -> Result<ModuleKind, String> {
    match kind {
        "decision" => Ok(ModuleKind::Decision),
        "calculator" => Ok(ModuleKind::Calculator),
        "library" => Ok(ModuleKind::Library),
        other => Err(format!("no module kind {other}")),
    }
}

/// Runs one case; `Ok` when every step has its expected outcome.
fn run(case: &Value) -> Result<(), String> {
    let mut modules = Modules::default();
    for module in case["modules"].as_array().ok_or("modules is no list")? {
        let id = module["id"].as_str().ok_or("a module has no id")?;
        let mut source = Modules::source(module["source"].as_str().unwrap_or("sepsis_screen"));
        if let Some(edits) = module.get("edits") {
            patch(&mut source, edits.as_array().ok_or("edits is no list")?)?;
        }
        modules.add_json(
            id,
            module_kind(module["kind"].as_str().unwrap_or_default())?,
            source,
        );
    }
    let sources = case.get("templates").map_or(Ok(Vec::new()), |names| {
        names
            .as_array()
            .ok_or("templates is no list")?
            .iter()
            .map(|name| {
                let name = name.as_str().ok_or("a template is no name")?;
                let path = corpus().join("templates").join(name);
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
            })
            .collect::<Result<Vec<_>, String>>()
    })?;
    let templates = Templates::load(sources.iter().map(String::as_str))
        .map_err(|refusal| format!("the templates do not load: {refusal:?}"))?;
    let mut library = Library::new();
    for (index, step) in case["steps"]
        .as_array()
        .ok_or("steps is no list")?
        .iter()
        .enumerate()
    {
        let got = match step["action"].as_str().unwrap_or_default() {
            "load" => outcome(library.load(
                &definition(&step["definition"])?,
                &modules,
                &ProcExpressions,
                &templates,
            )),
            "validate" => outcome(library.validate(
                &definition(&step["definition"])?,
                &modules,
                &ProcExpressions,
                &templates,
            )),
            "decide" => {
                let bytes = definition(&step["definition"])?;
                let document: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                crate::decide::step(&document, step)?
            }
            "set_lifecycle_state" => outcome(library.set_lifecycle_state(
                step["id"].as_str().ok_or("no id")?,
                step["state"].as_str().ok_or("no state")?,
            )),
            other => return Err(format!("step {index}: no action {other}")),
        };
        if got != step["expect"] {
            return Err(format!(
                "step {index}: expected {}, got {got}",
                step["expect"]
            ));
        }
    }
    Ok(())
}

/// The pass list as written: each case path with its listed result, the
/// pending lines by rule, and the total.
#[derive(Debug, Default)]
struct PassList {
    passes: BTreeSet<String>,
    fails: BTreeMap<String, String>,
    pending: BTreeMap<String, String>,
    total: Option<usize>,
}

fn read_pass_list(text: &str) -> PassList {
    let mut list = PassList::default();
    for line in text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if let Some(total) = line.strip_prefix("total ") {
            list.total = total.parse().ok();
        } else if let Some(rest) = line.strip_prefix("fail ") {
            let (path, reason) = rest.split_once(": ").unwrap_or((rest, ""));
            list.fails.insert(path.to_owned(), reason.to_owned());
        } else if let Some(rest) = line.strip_prefix("pending ") {
            let (rule, reason) = rest.split_once(": ").unwrap_or((rest, ""));
            list.pending.insert(rule.to_owned(), reason.to_owned());
        } else {
            list.passes.insert(line.to_owned());
        }
    }
    list
}

fn write_pass_list(
    results: &BTreeMap<String, Result<(), String>>,
    pending: &BTreeMap<String, String>,
) -> String {
    let mut out = String::from(
        "# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: BUSL-1.1\n",
    );
    for (path, result) in results {
        match result {
            Ok(()) => writeln!(out, "{path}"),
            Err(reason) => writeln!(out, "fail {path}: {}", reason.replace('\n', " ")),
        }
        .expect("writes to a string");
    }
    for (rule, reason) in pending {
        writeln!(out, "pending {rule}: {reason}").expect("writes to a string");
    }
    writeln!(out, "total {}", results.len() + pending.len()).expect("writes to a string");
    out
}

#[test]
fn the_cases_hold_to_the_pass_list() {
    let mut files = BTreeMap::new();
    case_files(&corpus().join("cases"), &mut files);
    let mut results = BTreeMap::new();
    let mut covered = BTreeSet::new();
    for (path, file) in &files {
        let case: Value = serde_json::from_slice(&std::fs::read(file).expect("the case reads"))
            .unwrap_or_else(|error| panic!("{path} is no JSON: {error}"));
        covered.insert(case["rule"].as_str().unwrap_or_default().to_owned());
        results.insert(path.clone(), run(&case));
    }
    let list_path = corpus().join("pass-list.txt");
    let committed = std::fs::read_to_string(&list_path).unwrap_or_default();
    let list = read_pass_list(&committed);
    let expected = write_pass_list(&results, &list.pending);
    if std::env::var("FERROTASK_PASS_LIST").as_deref() == Ok("write") {
        std::fs::write(&list_path, &expected).expect("the pass list writes");
        return;
    }
    let mut problems = Vec::new();
    for (path, result) in &results {
        match (result, list.passes.contains(path)) {
            (Ok(()), false) => problems.push(format!("{path} passes and is not listed as a pass")),
            (Err(reason), true) => {
                problems.push(format!("{path} is listed as a pass and fails: {reason}"));
            }
            _ => {}
        }
    }
    for listed in list.passes.iter().chain(list.fails.keys()) {
        if !results.contains_key(listed) {
            problems.push(format!("{listed} is listed and has no case file"));
        }
    }
    for rule in list.pending.keys() {
        if covered.contains(rule) {
            problems.push(format!("{rule} has a case and is still pending"));
        }
    }
    for rule in draft_rules() {
        if !covered.contains(&rule) && !list.pending.contains_key(&rule) {
            problems.push(format!("{rule} has neither a case nor a pending line"));
        }
    }
    if list.total != Some(results.len() + list.pending.len()) {
        problems.push(format!(
            "the total {:?} is not the {} cases and pending rules",
            list.total,
            results.len() + list.pending.len()
        ));
    }
    assert!(
        problems.is_empty(),
        "the TP cases disagree with {}; rerun with FERROTASK_PASS_LIST=write after review:\n{}",
        list_path.display(),
        problems.join("\n")
    );
}
