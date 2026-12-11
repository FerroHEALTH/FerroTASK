// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact check`: artefact files checked offline with no CDR,
//! and their report (`docs/architecture.md` sections 15 and 25.11).
//!
//! The check reads the OPT files it names, keyed by the `template_id` each
//! states, and the terminology mapping of the runtime settings it is given.
//! It then loads each artefact file in the order given into one set, so a
//! file may depend on one before it: a PROC 2.0.0 `WORK_PLAN` or
//! `TASK_DEFINITION` through `ferrotask-tp`, checked against the draft's
//! definition rules with the engine's expression check. Each file's
//! [`Finding`] is the artefact it loaded or every reason it is refused. No
//! specification governs the subcommand: our own design.

use std::collections::BTreeSet;
use std::fmt;

use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_tp::library::{Library, LoadError, Loaded};
use ferrotask_tp::source::ModuleSource;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use crate::settings::schema::Terminology;
use crate::settings::validate::mapping;

/// The OPTs a check reads, by the `template_id` each states.
#[derive(Debug, Default)]
pub struct Templates(BTreeSet<String>);

/// Why the OPT files of a check do not serve it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TemplatesError {
    /// A file is not an OPT 1.4 document.
    #[error("{file} is not an OPT 1.4 document")]
    Unreadable {
        /// The file as named.
        file: String,
        /// Why it does not read.
        #[source]
        source: openehr_its::xml::runtime::XmlError,
    },
    /// Two files state the same `template_id`.
    #[error("{file} states the template id {template_id} another file states")]
    Twice {
        /// The second file.
        file: String,
        /// The template id.
        template_id: String,
    },
}

impl Templates {
    /// The template ids the files state, in order.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    /// Keys each `(file, xml)` OPT by the `template_id` it states.
    ///
    /// # Errors
    ///
    /// Returns [`TemplatesError`] for a document that is not an OPT 1.4 and
    /// for a template id two files state.
    pub fn new(files: Vec<(String, String)>) -> Result<Self, TemplatesError> {
        let mut by_id = BTreeSet::new();
        for (file, xml) in files {
            let template = openehr_its::opt14::from_xml(&xml).map_err(|source| {
                TemplatesError::Unreadable {
                    file: file.clone(),
                    source,
                }
            })?;
            let template_id = template.template_id.value;
            if by_id.contains(&template_id) {
                return Err(TemplatesError::Twice { file, template_id });
            }
            by_id.insert(template_id);
        }
        Ok(Self(by_id))
    }
}

/// The artefact class a file names in its top-level `_type`.
#[derive(serde::Deserialize)]
struct Head {
    #[serde(rename = "_type")]
    class: Option<String>,
}

/// What the check found for one artefact file.
#[derive(Debug)]
#[non_exhaustive]
pub enum Finding {
    /// The file loaded as the Task Planning definition `id`.
    Definition {
        /// The complete `DEFINITION_ID`.
        id: String,
        /// The SHA-256 of its canonical JSON, in lower-case hex.
        sha256: String,
    },
    /// The file is no JSON object with a `_type`.
    NoClass(Option<serde_json::Error>),
    /// The file's `_type` names no artefact class the check reads.
    UnknownClass(String),
    /// The file is a CDS 3.0.0 `DECISION_MODULE`, which this build does not
    /// read yet.
    ModuleUnread,
    /// The Task Planning definition does not load.
    Refused(LoadError),
}

impl Finding {
    /// Returns whether the file loaded.
    #[must_use]
    pub fn loaded(&self) -> bool {
        matches!(self, Self::Definition { .. })
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Definition { id, sha256 } => {
                writeln!(f, "loaded the definition {id} (sha256 {sha256})")
            }
            Self::NoClass(_) => writeln!(f, "refused: no JSON object with a `_type`"),
            Self::UnknownClass(class) => writeln!(
                f,
                "refused: `_type` {class:?} is no WORK_PLAN, TASK_DEFINITION or DECISION_MODULE"
            ),
            Self::ModuleUnread => {
                writeln!(f, "refused: this build reads no CDS 3.0.0 decision module")
            }
            Self::Refused(LoadError::Read(error)) => writeln!(f, "refused: {error}"),
            Self::Refused(LoadError::Refused(refusals)) => {
                for refusal in refusals {
                    match refusal.invariant() {
                        Some(invariant) => writeln!(f, "refused: {refusal} ({invariant})")?,
                        None => writeln!(f, "refused: {refusal}")?,
                    }
                }
                Ok(())
            }
            Self::Refused(error) => writeln!(f, "refused: {error}"),
        }
    }
}

/// What a check found: the settings' terminology mapping, then a finding
/// per artefact file in the order given.
#[derive(Debug)]
pub enum Report {
    /// The terminology mapping of the settings does not build.
    Mapping(ferrotask_engine::terminology::mapping::MappingError),
    /// Each file's name with its finding.
    Files(Vec<(String, Finding)>),
}

impl Report {
    /// Returns whether every file loaded.
    #[must_use]
    pub fn passed(&self) -> bool {
        match self {
            Self::Mapping(_) => false,
            Self::Files(files) => files.iter().all(|(_, finding)| finding.loaded()),
        }
    }
}

/// The decision modules a definition's check reaches: none, since this
/// build loads no module.
struct NoModules;

impl ModuleSource for NoModules {
    fn module(&self, _id: &str) -> Option<&DecisionModule> {
        None
    }
}

/// The complete `DEFINITION_ID` of a loaded definition.
fn definition_id(loaded: &Loaded) -> String {
    match loaded.definition() {
        ProcDefinition::WorkPlan(plan) => plan.definition_id.value.clone(),
        ProcDefinition::TaskDefinition(task) => task.definition_id.value.clone(),
    }
}

/// Loads one file into `library`.
fn load(library: &mut Library, text: &[u8]) -> Finding {
    let class = match serde_json::from_slice::<Head>(text) {
        Ok(Head { class: Some(class) }) => class,
        Ok(Head { class: None }) => return Finding::NoClass(None),
        Err(error) => return Finding::NoClass(Some(error)),
    };
    match class.as_str() {
        // NOTE: PROC 2.0.0 draft rule D7: the check loads no template, so a definition naming one is refused as not loaded.
        "WORK_PLAN" | "TASK_DEFINITION" => {
            match library.load(
                text,
                &NoModules,
                &ProcExpressions,
                &ferrotask_tp::template::Templates::default(),
            ) {
                Ok(loaded) => Finding::Definition {
                    id: definition_id(loaded),
                    sha256: hex::encode(loaded.hash().as_bytes()),
                },
                Err(error) => Finding::Refused(error),
            }
        }
        "DECISION_MODULE" => Finding::ModuleUnread,
        _ => Finding::UnknownClass(class),
    }
}

/// Checks the artefact `files`, each `(name, bytes)` in the order given,
/// under the `terminology` settings.
#[must_use]
pub fn check(terminology: &Terminology, files: &[(String, Vec<u8>)]) -> Report {
    if let Err(error) = mapping(terminology) {
        return Report::Mapping(error);
    }
    let mut library = Library::new();
    Report::Files(
        files
            .iter()
            .map(|(name, text)| (name.clone(), load(&mut library, text)))
            .collect(),
    )
}
