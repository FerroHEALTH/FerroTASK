// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact check`: an artefact file checked offline with no CDR,
//! and its report (`docs/architecture.md` sections 15 and 25.11).
//!
//! The check reads the OPT files it names, keyed by the `template_id` each
//! states, and the terminology mapping of the runtime settings it is given.
//! FerroTASK reads no artefact language until the readers for the Task
//! Planning 2.0.0 and CDS 3.0.0 drafts land, so every artefact is refused
//! with [`Report::NoReader`]. No specification governs the subcommand: our
//! own design.

use std::collections::BTreeSet;
use std::fmt;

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

/// What a check found: every reason the artefact is refused.
#[derive(Debug)]
pub enum Report {
    /// The terminology mapping of the settings does not build.
    Mapping(ferrotask_engine::terminology::mapping::MappingError),
    /// No artefact language has a reader in this build.
    NoReader,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mapping(error) => writeln!(f, "refused: the terminology mapping: {error}"),
            Self::NoReader => writeln!(
                f,
                "refused: this build reads no artefact language, until the Task Planning 2.0.0 and CDS 3.0.0 readers land"
            ),
        }
    }
}

/// Checks the artefact under the `terminology` settings.
#[must_use]
pub fn check(terminology: &Terminology) -> Report {
    match mapping(terminology) {
        Ok(_) => Report::NoReader,
        Err(error) => Report::Mapping(error),
    }
}
