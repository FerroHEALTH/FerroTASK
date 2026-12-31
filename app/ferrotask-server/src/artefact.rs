// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact check`: artefact files checked offline with no CDR,
//! and their report (`docs/architecture.md` sections 15 and 25.11).
//!
//! The check reads the OPT files it names, keyed by the `template_id` each
//! states. It then loads each artefact file in the order given, so a file may
//! depend on one before it: a PROC 2.0.0 `WORK_PLAN` or `TASK_DEFINITION`
//! through `ferrotask-tp`, checked against the draft's definition rules with
//! the engine's expression check and its signatures verified under the keys
//! `--trust` names (PROC 2.0.0 draft, "Approval and publication"), and a CDS 3.0.0 `DECISION_MODULE` through
//! `ferrotask-cds`'s module set, checked against the CDS draft's load checks
//! with the OPT files as the served templates and the keys `--trust` names
//! as the keys the deployment trusts (master12, Digests and signatures). A
//! definition that names an ADL2 template is refused, since the check loads
//! none. A definition's decision calls resolve against the modules loaded
//! before it, and a module's plan activations against the definitions loaded
//! before it. Each file's [`Finding`] is the artefact it loaded or every
//! reason it is refused. No specification governs the subcommand: our own
//! design.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use ferrotask_cds::artefact::{ArtefactError, Artefacts};
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::{LoadFailure, LoadedModule, ModuleSet};
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_operator_api::artefact::NotStarted;
use ferrotask_tp::library::{Library, LoadError, Loaded};
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use crate::unstarted::{unstarted, warning};

/// The OPTs a check reads, by the `template_id` each states, with the text
/// of each file.
#[derive(Debug, Default)]
pub struct Templates {
    ids: BTreeSet<String>,
    served: Vec<Vec<u8>>,
}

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
        self.ids.iter().map(String::as_str)
    }

    /// Keys each `(file, xml)` OPT by the `template_id` it states.
    ///
    /// # Errors
    ///
    /// Returns [`TemplatesError`] for a document that is not an OPT 1.4 and
    /// for a template id two files state.
    pub fn new(files: Vec<(String, String)>) -> Result<Self, TemplatesError> {
        let mut ids = BTreeSet::new();
        let mut served = Vec::with_capacity(files.len());
        for (file, xml) in files {
            let template = openehr_its::opt14::from_xml(&xml).map_err(|source| {
                TemplatesError::Unreadable {
                    file: file.clone(),
                    source,
                }
            })?;
            let template_id = template.template_id.value;
            if ids.contains(&template_id) {
                return Err(TemplatesError::Twice { file, template_id });
            }
            ids.insert(template_id);
            served.push(xml.into_bytes());
        }
        Ok(Self { ids, served })
    }
}

/// The artefact class a file names in its top-level `_type`.
#[derive(serde::Deserialize)]
pub(crate) struct Head {
    #[serde(rename = "_type")]
    pub(crate) class: Option<String>,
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
        /// The parts of it this server does not carry out.
        unstarted: Vec<NotStarted>,
    },
    /// The file loaded as the CDS 3.0.0 decision module `id`.
    Module {
        /// The complete `MODULE_ID`.
        id: String,
    },
    /// The file is no JSON object with a `_type`.
    NoClass(Option<serde_json::Error>),
    /// The file's `_type` names no artefact class the check reads.
    UnknownClass(String),
    /// The Task Planning definition does not load.
    Refused(LoadError),
    /// The decision module does not load.
    ModuleRefused(LoadFailure),
}

impl Finding {
    /// Returns whether the file loaded.
    #[must_use]
    pub fn loaded(&self) -> bool {
        matches!(self, Self::Definition { .. } | Self::Module { .. })
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Definition {
                id,
                sha256,
                unstarted,
            } => {
                writeln!(f, "loaded the definition {id} (sha256 {sha256})")?;
                unstarted
                    .iter()
                    .try_for_each(|part| writeln!(f, "warning: {}", warning(part)))
            }
            Self::Module { id } => writeln!(f, "loaded the decision module {id}"),
            Self::NoClass(_) => writeln!(f, "refused: no JSON object with a `_type`"),
            Self::UnknownClass(class) => writeln!(
                f,
                "refused: `_type` {class:?} is no WORK_PLAN, TASK_DEFINITION or DECISION_MODULE"
            ),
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
            Self::ModuleRefused(LoadFailure::Refused(error)) => {
                for refusal in error.refusals() {
                    writeln!(f, "refused: {refusal}")?;
                }
                Ok(())
            }
            Self::ModuleRefused(failure) => writeln!(f, "refused: {failure}"),
        }
    }
}

/// What a check found: the templates, then a finding per artefact file in
/// the order given.
#[derive(Debug)]
pub enum Report {
    /// The OPT files do not read as the templates a module loads against.
    Artefacts(ArtefactError),
    /// Each file's name with its finding.
    Files(Vec<(String, Finding)>),
}

impl Report {
    /// Returns whether every file loaded.
    #[must_use]
    pub fn passed(&self) -> bool {
        match self {
            Self::Artefacts(_) => false,
            Self::Files(files) => files.iter().all(|(_, finding)| finding.loaded()),
        }
    }
}

/// The sets one check or one signing loads its files into: the definitions
/// and modules loaded so far, under the served templates and the trusted
/// keys.
#[derive(Debug)]
pub struct Sets {
    pub(crate) definitions: Library,
    pub(crate) definition_templates: ferrotask_tp::template::Templates,
    pub(crate) modules: ModuleSet,
    pub(crate) keyring: Keyring,
    pub(crate) artefacts: Artefacts,
}

impl Sets {
    /// Returns empty sets that load against `templates`, with the signing
    /// keys of `keyring` trusted.
    ///
    /// # Errors
    ///
    /// Returns [`ArtefactError`] when the OPT files do not read as the
    /// templates a module loads against.
    pub fn new(templates: &Templates, keyring: Keyring) -> Result<Self, ArtefactError> {
        Ok(Self {
            definitions: Library::default(),
            definition_templates: ferrotask_tp::template::Templates::default(),
            modules: ModuleSet::default(),
            keyring,
            artefacts: Artefacts::new(templates.served.iter().cloned())?,
        })
    }

    /// Loads the artefact `text` and returns what was found for it.
    pub fn load(&mut self, text: &str) -> Finding {
        let class = match serde_json::from_str::<Head>(text) {
            Ok(Head { class: Some(class) }) => class,
            Ok(Head { class: None }) => return Finding::NoClass(None),
            Err(error) => return Finding::NoClass(Some(error)),
        };
        let unstarted = match unstarted(text.as_bytes()) {
            Ok(unstarted) => unstarted,
            Err(error) => return Finding::NoClass(Some(error)),
        };
        match class.as_str() {
            "WORK_PLAN" | "TASK_DEFINITION" => match self.load_definition(text) {
                Ok(loaded) => Finding::Definition {
                    id: definition_id(loaded),
                    sha256: hex::encode(loaded.hash().as_bytes()),
                    unstarted,
                },
                Err(error) => Finding::Refused(error),
            },
            "DECISION_MODULE" => match self.load_module(text) {
                Ok(loaded) => Finding::Module {
                    id: loaded.module().id.value.clone(),
                },
                Err(failure) => Finding::ModuleRefused(failure),
            },
            _ => Finding::UnknownClass(class),
        }
    }

    /// Loads the Task Planning definition `text`.
    pub(crate) fn load_definition(&mut self, text: &str) -> Result<&Loaded, LoadError> {
        self.definitions.load(
            text.as_bytes(),
            &self.modules,
            &ProcExpressions,
            &self.definition_templates,
            &self.keyring,
        )
    }

    /// Loads the decision module `text`.
    pub(crate) fn load_module(&mut self, text: &str) -> Result<Arc<LoadedModule>, LoadFailure> {
        let context = LoadContext {
            keyring: &self.keyring,
            artefacts: &self.artefacts,
            definitions: &self.definitions,
        };
        self.modules.load(text, &context)
    }
}

/// The complete `DEFINITION_ID` of a loaded definition.
fn definition_id(loaded: &Loaded) -> String {
    match loaded.definition() {
        ProcDefinition::WorkPlan(plan) => plan.definition_id.value.clone(),
        ProcDefinition::TaskDefinition(task) => task.definition_id.value.clone(),
    }
}

/// Checks the artefact `files`, each `(name, text)` in the order given,
/// against the `templates`, with the signing keys of `keyring` trusted.
#[must_use]
pub fn check(templates: &Templates, keyring: &Keyring, files: &[(String, String)]) -> Report {
    let mut sets = match Sets::new(templates, keyring.clone()) {
        Ok(sets) => sets,
        Err(error) => return Report::Artefacts(error),
    };
    Report::Files(
        files
            .iter()
            .map(|(name, text)| (name.clone(), sets.load(text)))
            .collect(),
    )
}
