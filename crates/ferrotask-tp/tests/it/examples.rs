// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every worked example published beside the drafts reads through the
//! generated classes of `openehr-proc` and `openehr-cds` and writes back
//! unchanged, so an example cannot drift from the model the drafts give.
#![expect(
    clippy::disallowed_types,
    reason = "an example is compared with what it writes back as canonical JSON, the wire seam of the generated model"
)]

use std::path::{Path, PathBuf};

use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

fn drafts() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/drafts")
}

/// The `.json` files under `docs/drafts/<draft>/examples/`, sorted.
fn examples(draft: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(drafts().join(draft).join("examples")) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    files
}

/// Reads `path` and the JSON `written` gives back for it, and checks the
/// two are equal.
fn unchanged(path: &Path, written: impl FnOnce(&str) -> Result<serde_json::Value, String>) {
    let text = std::fs::read_to_string(path).unwrap();
    let written =
        written(&text).unwrap_or_else(|error| panic!("{} does not read: {error}", path.display()));
    let source: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(source, written, "{} writes back changed", path.display());
}

#[test]
fn every_proc_example_reads_through_the_generated_classes() {
    let files = examples("proc");
    assert!(
        files
            .iter()
            .any(|path| path.ends_with("sepsis_screening.work_plan.json")),
        "the authoring guide's plan is published"
    );
    for path in &files {
        unchanged(path, |text| {
            let read: ProcDefinition = serde_json::from_str(text).map_err(|e| e.to_string())?;
            serde_json::to_value(&read).map_err(|e| e.to_string())
        });
    }
}

#[test]
fn every_cds_module_example_reads_through_the_generated_classes() {
    for path in examples("cds")
        .iter()
        .filter(|path| path.to_string_lossy().ends_with(".module.json"))
    {
        unchanged(path, |text| {
            let read: DecisionModule = serde_json::from_str(text).map_err(|e| e.to_string())?;
            serde_json::to_value(&read).map_err(|e| e.to_string())
        });
    }
}
