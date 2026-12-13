// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's CDS 3.0.0 conformance cases (`conformance/cds-cases/`), the
//! four sets of the draft's conformance suite (master13, The conformance
//! suite), held by the pass list `scripts/checks/conformance.sh` renders as
//! the "CDS cases" badge.
//!
//! A case is our own format, no specification governs it: a suite
//! (`valid`, `invalid`, `request`, `automation` or `service`), a rule, a title, the
//! modules it loads first, and the module under test, which is the draft's
//! example with JSON Patch edits (RFC 6902 `add`, `replace`, `remove`) or a
//! document of its own. `digests` sets a member to the SHA-256 digest of a
//! module loaded first, and `authenticate` gives the module its own digest
//! with the signatures listed. An `invalid` case expects each listed
//! refusal by code and pointer, after the load or after the `deployment`
//! it names; a `valid` case expects every test case of the module's suites
//! to pass (master11), and a `request` case expects the same of test cases
//! that each name the case's rule as their `expected_refusal`. An
//! `automation` case binds its module's `$sha256:file:<template>` and
//! `$sha256:module` strings to those digests, runs the module's test cases,
//! and expects each to pass with exactly the refusals its `expect.refused`
//! names by output (master13, Automation refusals). A `service` case calls
//! the evaluation service of master10 (`crate::service`).
//!
//! The rules are the codes of master13's refusal tables, the statuses of
//! master10, the hit policies of master08 and the allowed unattended act. A
//! rule whose engine part has not landed is a `pending` line of the pass
//! list naming the issue that builds it. A case that passes and is not
//! listed, a listed pass that fails, a pending rule that has a case, and a
//! rule with neither fail this test. `FERROTASK_PASS_LIST=write` rewrites
//! the list from the run.

#![expect(
    clippy::disallowed_types,
    reason = "a case is canonical JSON that the runner edits member by member"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ferrotask_cds::canonical::{DigestAlgorithm, module_bytes};
use ferrotask_cds::load::{Deployment, LoadContext};
use ferrotask_cds::set::{LoadFailure, ModuleSet};
use ferrotask_cds::suite;
use ferrotask_cds::trust::Keyring;
use ferrotask_testkit::pass_list::{self, Run};
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use serde_json::{Value, json};

use crate::evaluation::engine;
use crate::fixture::{artefacts, plans};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn corpus() -> PathBuf {
    root().join("conformance/cds-cases")
}

fn draft(chapter: &str) -> String {
    std::fs::read_to_string(root().join("docs/drafts/cds").join(chapter))
        .expect("the draft chapter reads")
}

/// The literals of the rows that hold one backticked literal alone, in
/// the section of `chapter` that opens with the heading `from`.
fn literals(chapter: &str, from: &str) -> Vec<String> {
    let text = draft(chapter);
    let level = from.split(' ').next().unwrap_or_default().to_owned();
    text.lines()
        .skip_while(|line| *line != from)
        .skip(1)
        .take_while(|line| !line.starts_with(&format!("{level} ")))
        .filter_map(|line| {
            let rest = line.strip_prefix("|`")?;
            let (literal, after) = rest.split_once('`')?;
            after.trim().is_empty().then(|| literal.to_owned())
        })
        .collect()
}

/// Every rule the corpus answers for: the refusal codes of master13 and of
/// the FerroHEALTH governance profile, which refines them, the statuses of
/// master10, the hit policies of master08, and the allowed unattended act
/// of master13, The conformance suite.
fn draft_rules() -> BTreeSet<String> {
    let profile =
        std::fs::read_to_string(root().join("docs/governance/ferrohealth_governance_profile.adoc"))
            .expect("the governance profile reads");
    let mut rules: BTreeSet<String> = draft("master13-conformance.adoc")
        .lines()
        .chain(profile.lines())
        .filter_map(|line| {
            let rest = line.strip_prefix("|`")?;
            let (code, _) = rest.split_once('`')?;
            (code.starts_with("L-") || code.starts_with("R-") || code.starts_with("A-"))
                .then(|| code.to_owned())
        })
        .collect();
    rules.extend(
        literals("master10-result.adoc", "== Status")
            .into_iter()
            .map(|status| format!("status:{status}")),
    );
    rules.extend(
        literals("master08-logic.adoc", "=== Matching and hit policies")
            .into_iter()
            .map(|policy| format!("hit:{policy}")),
    );
    rules.insert("automation:allowed".to_owned());
    rules
}

/// Applies the JSON Patch operations `edits` to `document`.
pub(crate) fn patch(document: &mut Value, edits: &[Value]) -> Result<(), String> {
    for edit in edits {
        let op = edit["op"].as_str().ok_or("an edit has no op")?;
        let path = edit["path"].as_str().ok_or("an edit has no path")?;
        let (parent, last) = path.rsplit_once('/').ok_or("an edit has no member")?;
        let last = last.replace("~1", "/").replace("~0", "~");
        let target = document
            .pointer_mut(parent)
            .ok_or_else(|| format!("no member at {parent}"))?;
        let value = edit["value"].clone();
        let done = match (op, target) {
            ("add", Value::Object(members)) => {
                members.insert(last, value);
                true
            }
            ("replace", Value::Object(members)) => members.insert(last, value).is_some(),
            ("remove", Value::Object(members)) => members.remove(&last).is_some(),
            ("add", Value::Array(items)) if last == "-" => {
                items.push(value);
                true
            }
            (_, Value::Array(items)) => {
                let index: usize = last.parse().map_err(|_bad| format!("bad index {path}"))?;
                match op {
                    "add" if index <= items.len() => {
                        items.insert(index, value);
                        true
                    }
                    "replace" if index < items.len() => {
                        items[index] = value;
                        true
                    }
                    "remove" if index < items.len() => {
                        items.remove(index);
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if !done {
            return Err(format!("the edit {op} does not apply at {path}"));
        }
    }
    Ok(())
}

/// The module a spec names, with its digests and authentication set.
fn module(spec: &Value, set: &ModuleSet) -> Result<Value, String> {
    let mut document = match (spec.get("base"), spec.get("document")) {
        (Some(base), None) => {
            let name = base.as_str().ok_or("base is no name")?;
            let path = root().join(format!("conformance/cds-cases/bases/{name}.module.json"));
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
        }
        (None, Some(document)) => document.clone(),
        _ => return Err("a module names exactly one of base and document".to_owned()),
    };
    if let Some(edits) = spec.get("edits") {
        patch(&mut document, edits.as_array().ok_or("edits is no list")?)?;
    }
    for (pointer, id) in spec
        .get("digests")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let id = id.as_str().ok_or("a digest names no module")?;
        let loaded = set.get(id).ok_or_else(|| format!("{id} is not loaded"))?;
        *document
            .pointer_mut(pointer)
            .ok_or_else(|| format!("no member at {pointer}"))? =
            Value::from(loaded.digest(DigestAlgorithm::Sha256).value);
    }
    if let Some(signatures) = spec.get("authenticate") {
        let canonical = module_bytes(&document).map_err(|e| e.to_string())?;
        document["authentication"] = json!({
            "_type": "MODULE_AUTHENTICATION",
            "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": DigestAlgorithm::Sha256.hex(&canonical)},
            "signatures": signatures
        });
    }
    Ok(document)
}

/// Replaces every `$sha256:file:<name>` string of an automation case's
/// module by the SHA-256 of that fixture template, then every
/// `$sha256:module` string by the module's own SHA-256 digest computed with
/// each case's `grant` member removed (master11, "Comparison rules",
/// Unattended acts).
fn bind(document: &mut Value) -> Result<(), String> {
    fn walk(value: &mut Value, replace: &dyn Fn(&str) -> Option<String>) {
        match value {
            Value::String(text) => {
                if let Some(new) = replace(text) {
                    *text = new;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| walk(item, replace)),
            Value::Object(members) => members.values_mut().for_each(|item| walk(item, replace)),
            _ => {}
        }
    }
    walk(document, &|text| {
        let name = text.strip_prefix("$sha256:file:")?;
        let bytes = std::fs::read(format!(
            "{}/tests/fixtures/templates/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .ok()?;
        Some(DigestAlgorithm::Sha256.hex(&bytes))
    });
    let mut bare = document.clone();
    for suite in bare["test_suites"].as_array_mut().into_iter().flatten() {
        for case in suite["cases"].as_array_mut().into_iter().flatten() {
            if let Some(members) = case.as_object_mut() {
                members.remove("grant");
            }
        }
    }
    let mut scratch = ModuleSet::default();
    let refused = load(&mut scratch, &bare)?;
    if !refused.is_empty() {
        return Err(format!(
            "the module without its grants is refused: {refused:?}"
        ));
    }
    let id = bare["id"]["value"].as_str().ok_or("no id")?;
    let digest = scratch
        .get(id)
        .ok_or("the module is not loaded")?
        .digest(DigestAlgorithm::Sha256)
        .value;
    walk(document, &|text| {
        (text == "$sha256:module").then(|| digest.clone())
    });
    Ok(())
}

/// Runs an automation case's module and compares each test case's
/// refusals with `expect.refused` (master13, Automation refusals).
async fn automation(
    case: &Value,
    rule: &str,
    set: &ModuleSet,
    document: &Value,
) -> Result<(), String> {
    let id = document["id"]["value"].as_str().ok_or("no id")?;
    let loaded = set.get(id).ok_or("the module is not loaded")?;
    let reports = suite::run(loaded, &engine()).await;
    if reports.is_empty() {
        return Err("the module has no test case".to_owned());
    }
    let expected: BTreeMap<String, String> = case["expect"]["refused"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(output, code)| (output.clone(), code.as_str().unwrap_or_default().to_owned()))
        .collect();
    let witnessed = if rule == "automation:allowed" {
        expected.is_empty()
    } else {
        expected.values().any(|code| code == rule)
    };
    if !witnessed {
        return Err(format!("the case expects no act refused with {rule}"));
    }
    let mut failures = Vec::new();
    for report in &reports {
        failures.extend(
            report
                .failures
                .iter()
                .map(|f| format!("{}: {f}", report.case)),
        );
        let found: BTreeMap<String, String> = report
            .refusals
            .iter()
            .map(|(output, code)| (output.clone(), (*code).to_owned()))
            .collect();
        if found != expected {
            failures.push(format!(
                "{}: refused {found:?}, expected {expected:?}",
                report.case
            ));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join(" | "))
    }
}

/// A load's refusals, empty when the module loads.
fn load(set: &mut ModuleSet, document: &Value) -> Result<Vec<Value>, String> {
    let artefacts = artefacts();
    let plans = plans("individual");
    let keyring = Keyring::default();
    let context = LoadContext {
        keyring: &keyring,
        artefacts: &artefacts,
        definitions: &plans,
    };
    let text = serde_json::to_string(document).map_err(|e| e.to_string())?;
    match set.load(&text, &context) {
        Ok(_loaded) => Ok(Vec::new()),
        Err(LoadFailure::Refused(error)) => Ok(error
            .refusals()
            .iter()
            .map(|r| json!({"code": r.code.to_string(), "pointer": r.pointer}))
            .collect()),
        Err(other) => Err(other.to_string()),
    }
}

/// A deployment's refusals, empty when the deployment passes.
fn deploy(set: &ModuleSet, id: &str, spec: &Value) -> Result<Vec<Value>, String> {
    let loaded = set.get(id).ok_or("the module is not loaded")?;
    let mut deployment = Deployment::default();
    if let Some(ceiling) = spec.get("ceiling").and_then(Value::as_str) {
        deployment.ceiling = AutomationCeiling::from_wire(ceiling);
    }
    for (name, value) in spec
        .get("parameters")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let value = value.as_str().ok_or("a parameter value is no literal")?;
        deployment.parameters.insert(name.clone(), value.to_owned());
    }
    if let Some(new) = spec.get("new").and_then(Value::as_bool) {
        deployment.new = new;
    }
    let artefacts = artefacts();
    let plans = plans("individual");
    let keyring = Keyring::default();
    let context = LoadContext {
        keyring: &keyring,
        artefacts: &artefacts,
        definitions: &plans,
    };
    Ok(match set.check_deployment(loaded, &deployment, &context) {
        Ok(()) => Vec::new(),
        Err(error) => error
            .refusals()
            .iter()
            .map(|r| json!({"code": r.code.to_string(), "pointer": r.pointer}))
            .collect(),
    })
}

/// Whether the module witnesses a valid case's rule.
fn witnesses(rule: &str, document: &Value) -> bool {
    let cases = || {
        document["test_suites"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|suite| suite["cases"].as_array().into_iter().flatten())
    };
    if let Some(status) = rule.strip_prefix("status:") {
        cases().any(|case| case["expected_status"] == status)
    } else if let Some(policy) = rule.strip_prefix("hit:") {
        document["decision_tables"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|table| table["hit_policy"] == policy)
            && cases().any(|case| case.get("expected_table_outcomes").is_some())
    } else {
        false
    }
}

/// Runs one case; `Ok` when it has its expected outcome.
async fn run(case: &Value) -> Result<(), String> {
    let rule = case["rule"].as_str().ok_or("a case has no rule")?;
    let mut set = ModuleSet::default();
    for spec in case
        .get("imports")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let document = module(spec, &set)?;
        let refused = load(&mut set, &document)?;
        if !refused.is_empty() {
            return Err(format!("an import is refused: {refused:?}"));
        }
    }
    let mut document = module(&case["module"], &set)?;
    if case["suite"] == "automation" {
        bind(&mut document)?;
    }
    let refused = load(&mut set, &document)?;
    match case["suite"].as_str().unwrap_or_default() {
        "invalid" => {
            let found = match case.get("deployment") {
                Some(_) if !refused.is_empty() => {
                    return Err(format!(
                        "the module is refused before deployment: {refused:?}"
                    ));
                }
                Some(spec) => {
                    let id = document["id"]["value"].as_str().ok_or("no id")?;
                    deploy(&set, id, spec)?
                }
                None => refused,
            };
            let expected = case["expect"]["refused"]
                .as_array()
                .ok_or("an invalid case expects no refusals")?;
            if expected.is_empty() {
                return Err("an invalid case expects no refusals".to_owned());
            }
            let missing: Vec<&Value> = expected.iter().filter(|e| !found.contains(e)).collect();
            if missing.is_empty() {
                Ok(())
            } else {
                Err(format!("expected {missing:?}, found {found:?}"))
            }
        }
        "valid" | "request" => {
            if !refused.is_empty() {
                return Err(format!("the module is refused: {refused:?}"));
            }
            let id = document["id"]["value"].as_str().ok_or("no id")?;
            let loaded = set.get(id).ok_or("the module is not loaded")?;
            let reports = suite::run(loaded, &engine()).await;
            if reports.is_empty() {
                return Err("the module has no test case".to_owned());
            }
            let witnessed = if case["suite"] == "request" {
                document["test_suites"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|suite| suite["cases"].as_array().into_iter().flatten())
                    .all(|test| test["expected_refusal"] == rule)
            } else {
                witnesses(rule, &document)
            };
            if !witnessed {
                return Err(format!("no test case of the module witnesses {rule}"));
            }
            let failures: Vec<String> = reports
                .iter()
                .filter(|report| !report.passed())
                .map(|report| format!("{}: {}", report.case, report.failures.join("; ")))
                .collect();
            if failures.is_empty() {
                Ok(())
            } else {
                Err(failures.join(" | "))
            }
        }
        "automation" => {
            if !refused.is_empty() {
                return Err(format!("the module is refused: {refused:?}"));
            }
            automation(case, rule, &set, &document).await
        }
        "service" => {
            if !refused.is_empty() {
                return Err(format!("the module is refused: {refused:?}"));
            }
            let id = document["id"]["value"].as_str().ok_or("no id")?;
            let loaded = set.get(id).ok_or("the module is not loaded")?;
            crate::service::run(case, loaded, &document).await
        }
        other => Err(format!("no suite {other}")),
    }
}

#[tokio::test]
async fn the_cds_cases_hold_to_the_pass_list() {
    let files = pass_list::case_files(&corpus(), &corpus().join("cases"))
        .expect("the case directory reads");
    let mut outcome = Run::default();
    for (path, file) in &files {
        let case: Value = serde_json::from_slice(&std::fs::read(file).expect("the case reads"))
            .unwrap_or_else(|error| panic!("{path} is no JSON: {error}"));
        outcome
            .covered
            .insert(case["rule"].as_str().unwrap_or_default().to_owned());
        outcome.results.insert(path.clone(), run(&case).await);
    }
    let list_path = corpus().join("pass-list.txt");
    let problems =
        pass_list::hold(&list_path, &outcome, &draft_rules()).expect("the pass list writes");
    assert!(
        problems.is_empty(),
        "the CDS cases disagree with {}; rerun with FERROTASK_PASS_LIST=write after review:\n{}",
        list_path.display(),
        problems.join("\n")
    );
}
