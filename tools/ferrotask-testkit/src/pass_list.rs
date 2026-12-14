// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The pass list a conformance corpus is held to (`docs/architecture.md`
//! section 14): every case file with its result, the rules of the draft no
//! case covers yet as `pending` lines, and the total.
//!
//! [`case_files`] finds a corpus's cases, and [`hold`] compares their
//! results with the committed list, or rewrites the list under
//! `FERROTASK_PASS_LIST=write`. The TP and CDS corpora share both. No
//! specification governs the list's form: our own design.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The environment variable that rewrites a pass list to the results.
pub const WRITE: &str = "FERROTASK_PASS_LIST";

/// The pass list as written: each case path with its listed result, the
/// pending lines by rule, and the total.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PassList {
    /// The cases listed as passing.
    pub passes: BTreeSet<String>,
    /// The cases listed as failing, with the reason written.
    pub fails: BTreeMap<String, String>,
    /// The rules no case covers yet, with the reason written.
    pub pending: BTreeMap<String, String>,
    /// The total the list states.
    pub total: Option<usize>,
}

impl PassList {
    /// Reads a pass list from its text; a line it does not know is a pass.
    #[must_use]
    pub fn read(text: &str) -> Self {
        let mut list = Self::default();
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
}

/// Writes the pass list of `results` with the `pending` lines kept.
#[must_use]
pub fn write(
    results: &BTreeMap<String, Result<(), String>>,
    pending: &BTreeMap<String, String>,
) -> String {
    let mut lines: Vec<String> = results
        .iter()
        .map(|(path, result)| match result {
            Ok(()) => path.clone(),
            Err(reason) => format!("fail {path}: {}", reason.replace('\n', " ")),
        })
        .collect();
    lines.extend(
        pending
            .iter()
            .map(|(rule, reason)| format!("pending {rule}: {reason}")),
    );
    lines.push(format!("total {}", results.len() + pending.len()));
    format!(
        "# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: BUSL-1.1\n{}\n",
        lines.join("\n")
    )
}

/// Every `*.case.json` under `dir`, keyed by its path relative to
/// `corpus`, in path order.
///
/// # Errors
///
/// Returns the I/O error of a directory that does not read.
pub fn case_files(corpus: &Path, dir: &Path) -> std::io::Result<BTreeMap<String, PathBuf>> {
    let mut out = BTreeMap::new();
    collect(corpus, dir, &mut out)?;
    Ok(out)
}

fn collect(corpus: &Path, dir: &Path, out: &mut BTreeMap<String, PathBuf>) -> std::io::Result<()> {
    let mut entries = std::fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(corpus, &path, out)?;
        } else if path.to_string_lossy().ends_with(".case.json") {
            let relative = path.strip_prefix(corpus).unwrap_or(&path);
            out.insert(relative.to_string_lossy().into_owned(), path.clone());
        }
    }
    Ok(())
}

/// What a corpus run produced: each case's result by path, and the rules
/// its cases name.
#[derive(Debug, Default)]
pub struct Run {
    /// Each case's result, by its path relative to the corpus.
    pub results: BTreeMap<String, Result<(), String>>,
    /// The rules the cases name.
    pub covered: BTreeSet<String>,
}

/// Holds `run` to the pass list at `list_path` against the draft's
/// `rules`, and returns every disagreement; under `FERROTASK_PASS_LIST=write`
/// it rewrites the list instead and returns none.
///
/// A disagreement is a passing case not listed as a pass, a listed pass
/// that fails, a listed case with no file, a pending rule a case covers, a
/// pending rule or a covered rule that is no rule of the draft, a rule of
/// the draft with neither a case nor a pending line, and a wrong total.
///
/// # Errors
///
/// Returns the I/O error of a list that cannot be rewritten.
#[expect(
    clippy::disallowed_methods,
    reason = "the test harness's run switches are environment variables of the test runner, which are no server configuration"
)]
pub fn hold(list_path: &Path, run: &Run, rules: &BTreeSet<String>) -> std::io::Result<Vec<String>> {
    let committed = std::fs::read_to_string(list_path).unwrap_or_default();
    let list = PassList::read(&committed);
    if std::env::var(WRITE).as_deref() == Ok("write") {
        std::fs::write(list_path, write(&run.results, &list.pending))?;
        return Ok(Vec::new());
    }
    let mut problems = Vec::new();
    for (path, result) in &run.results {
        match (result, list.passes.contains(path)) {
            (Ok(()), false) => problems.push(format!("{path} passes and is not listed as a pass")),
            (Err(reason), true) => {
                problems.push(format!("{path} is listed as a pass and fails: {reason}"));
            }
            _ => {}
        }
    }
    for listed in list.passes.iter().chain(list.fails.keys()) {
        if !run.results.contains_key(listed) {
            problems.push(format!("{listed} is listed and has no case file"));
        }
    }
    for rule in list.pending.keys() {
        if run.covered.contains(rule) {
            problems.push(format!("{rule} has a case and is still pending"));
        }
        if !rules.contains(rule) {
            problems.push(format!("{rule} is pending and is no rule of the draft"));
        }
    }
    for rule in &run.covered {
        if !rules.contains(rule) {
            problems.push(format!(
                "a case names {rule}, which is no rule of the draft"
            ));
        }
    }
    for rule in rules {
        if !run.covered.contains(rule) && !list.pending.contains_key(rule) {
            problems.push(format!("{rule} has neither a case nor a pending line"));
        }
    }
    let total = run.results.len() + list.pending.len();
    if list.total != Some(total) {
        problems.push(format!(
            "the total {:?} is not the {total} cases and pending rules",
            list.total
        ));
    }
    Ok(problems)
}
