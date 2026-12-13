// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The TP cases' pass list, read and written. The format is our own: no
//! specification governs it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// The line a store case not yet listed is written with.
pub(super) const STORE_RUN: &str = "runs in ferrotask-store's tp_cases under FERROTASK_E2E=1";

/// The pass list as written: each case path with its listed result, the
/// pending lines by rule, and the total.
#[derive(Debug, Default)]
pub(super) struct PassList {
    pub(super) passes: BTreeSet<String>,
    pub(super) fails: BTreeMap<String, String>,
    pub(super) pending: BTreeMap<String, String>,
    pub(super) total: Option<usize>,
}

pub(super) fn read_pass_list(text: &str) -> PassList {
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

pub(super) fn write_pass_list(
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
