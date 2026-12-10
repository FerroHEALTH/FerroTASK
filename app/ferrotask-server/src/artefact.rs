// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact check`: an artefact file read, validated and compiled
//! with no CDR, and its load report (`docs/architecture.md` sections 6.8,
//! 15 and 25.11).
//!
//! The OPTs a load fetches through the CDR's definition API come from the
//! files the check names instead, keyed by the `template_id` each one
//! states, and the terminology mapping and server come from the runtime
//! settings the check is given. No specification governs the subcommand:
//! our own design.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::time::Duration;

use ferrobridge_term::client::Client;
use ferrobridge_term::config::{Config as ClientConfig, WireVersion};
use ferrotask_engine::gdl2::compile::{CompileError, Context, DefinitionPort, Source, compile};
use ferrotask_engine::gdl2::program::Program;
use ferrotask_engine::terminology::{Subsumption, TerminologyPort};
use ferrotask_gdl2::read::error::ReadError;
use ferrotask_gdl2::read::read_guideline;
use ferrotask_gdl2::write::write_guideline;

use crate::settings::schema::Terminology;
use crate::settings::validate::mapping;
use crate::terminology::{ServerTerminology, TerminologyError};

/// How long one terminology call of a check may take.
const TERMINOLOGY_TIMEOUT: Duration = Duration::from_secs(30);

/// The kinds of artefact a check reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Kind {
    /// A GDL2 guideline in the published JSON form.
    Gdl2,
}

/// The OPTs a check compiles against, by the `template_id` each states.
#[derive(Debug, Default)]
pub struct Templates(BTreeMap<String, String>);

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
    /// Keys each `(file, xml)` OPT by the `template_id` it states.
    ///
    /// # Errors
    ///
    /// Returns [`TemplatesError`] for a document that is not an OPT 1.4 and
    /// for a template id two files state.
    pub fn new(files: Vec<(String, String)>) -> Result<Self, TemplatesError> {
        let mut by_id = BTreeMap::new();
        for (file, xml) in files {
            let template = openehr_its::opt14::from_xml(&xml).map_err(|source| {
                TemplatesError::Unreadable {
                    file: file.clone(),
                    source,
                }
            })?;
            let template_id = template.template_id.value;
            if by_id.contains_key(&template_id) {
                return Err(TemplatesError::Twice { file, template_id });
            }
            by_id.insert(template_id, xml);
        }
        Ok(Self(by_id))
    }
}

/// A template id none of the check's OPT files states.
#[derive(Debug, thiserror::Error)]
#[error("no OPT file given to the check states the template id {0}")]
pub struct NotGiven(String);

impl DefinitionPort for Templates {
    type Error = NotGiven;

    fn operational_template(
        &self,
        template_id: &str,
    ) -> impl Future<Output = Result<String, NotGiven>> + Send {
        std::future::ready(
            self.0
                .get(template_id)
                .cloned()
                .ok_or_else(|| NotGiven(template_id.to_owned())),
        )
    }
}

/// The terminology server the settings name, or none.
#[derive(Debug)]
pub enum CheckTerminology {
    /// The configured server.
    Server(ServerTerminology),
    /// No server: every call is refused, so a guideline whose load needs one
    /// is refused (`docs/architecture.md` section 25.11).
    None,
}

/// Why no client for the settings' terminology server can be made.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NoClient {
    /// The server URL does not parse.
    #[error("the terminology server URL of the settings does not parse")]
    Url(#[source] url::ParseError),
    /// The client refused its configuration.
    #[error("the terminology server of the settings has no client")]
    Client(#[source] ferrobridge_term::error::Error),
}

impl CheckTerminology {
    /// The port the `terminology` settings name.
    ///
    /// # Errors
    ///
    /// Returns [`NoClient`] when the client for the server cannot be made.
    pub fn of(settings: &Terminology) -> Result<Self, NoClient> {
        let Some(server) = &settings.server else {
            return Ok(Self::None);
        };
        let base = url::Url::parse(&server.url).map_err(NoClient::Url)?;
        let config = ClientConfig::new(base, WireVersion::R4).with_timeout(TERMINOLOGY_TIMEOUT);
        Ok(Self::Server(ServerTerminology::new(
            Client::new(config).map_err(NoClient::Client)?,
        )))
    }
}

impl TerminologyPort for CheckTerminology {
    type Error = TerminologyError;

    async fn subsumes(
        &self,
        system: &str,
        code_a: &str,
        code_b: &str,
    ) -> Result<Subsumption, TerminologyError> {
        match self {
            Self::Server(server) => server.subsumes(system, code_a, code_b).await,
            Self::None => Err(TerminologyError::NoServer),
        }
    }

    async fn validate_code(
        &self,
        value_set: &str,
        system: &str,
        code: &str,
    ) -> Result<bool, TerminologyError> {
        match self {
            Self::Server(server) => server.validate_code(value_set, system, code).await,
            Self::None => Err(TerminologyError::NoServer),
        }
    }

    async fn value_set_known(&self, value_set: &str) -> Result<bool, TerminologyError> {
        match self {
            Self::Server(server) => server.value_set_known(value_set).await,
            Self::None => Err(TerminologyError::NoServer),
        }
    }

    async fn translate(
        &self,
        system: &str,
        code: &str,
        target_system: &str,
    ) -> Result<Vec<String>, TerminologyError> {
        match self {
            Self::Server(server) => server.translate(system, code, target_system).await,
            Self::None => Err(TerminologyError::NoServer),
        }
    }
}

/// What a check found: the program, or every reason the artefact is
/// refused.
#[derive(Debug)]
pub enum Report {
    /// The artefact compiles.
    Compiled(Box<Program>),
    /// The artefact does not read.
    Unread(ReadError),
    /// The guideline read does not write in its canonical form.
    Canonical(serde_json::Error),
    /// The artefact reads and is refused at load with every diagnostic, or
    /// a port call of its load did not answer.
    Refused(CompileError<NotGiven, TerminologyError>),
    /// The terminology mapping of the settings does not build.
    Mapping(ferrotask_engine::terminology::mapping::MappingError),
}

impl Report {
    /// Whether the artefact loads.
    #[must_use]
    pub fn loads(&self) -> bool {
        matches!(self, Self::Compiled(_))
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compiled(program) => {
                writeln!(f, "the guideline {} loads", program.id)?;
                writeln!(f, "artefact {}", program.key.artefact.as_str())?;
                for (template_id, hash) in &program.key.templates {
                    writeln!(f, "template {template_id} {}", hash.as_str())?;
                }
                writeln!(f, "terminology mapping {}", program.mapping_version())?;
                for binding in program.bindings.values().filter(|b| !b.input) {
                    for (element, path) in &binding.elements {
                        writeln!(
                            f,
                            "output {}/{element} {} {path}",
                            binding.id, binding.archetype_id
                        )?;
                    }
                }
                for template in program.templates.values() {
                    writeln!(f, "rendering {}", template.id)?;
                }
                Ok(())
            }
            Self::Unread(error) => writeln!(f, "refused: {error}"),
            Self::Canonical(error) => {
                writeln!(
                    f,
                    "refused: the guideline does not write canonically: {error}"
                )
            }
            Self::Refused(CompileError::Refused(diagnostics)) => {
                writeln!(f, "refused with {} diagnostic(s)", diagnostics.len())?;
                for diagnostic in diagnostics {
                    writeln!(f, "{diagnostic}")?;
                }
                Ok(())
            }
            Self::Refused(other) => {
                write!(f, "refused: {other}")?;
                let mut source = std::error::Error::source(other);
                while let Some(cause) = source {
                    write!(f, ": {cause}")?;
                    source = cause.source();
                }
                writeln!(f)
            }
            Self::Mapping(error) => writeln!(f, "refused: the terminology mapping: {error}"),
        }
    }
}

/// Reads, validates and compiles the artefact `text` of `kind` against
/// `templates` under the `terminology` settings.
pub async fn check(
    kind: Kind,
    text: &str,
    templates: &Templates,
    terminology: &Terminology,
    port: &CheckTerminology,
) -> Report {
    match kind {
        Kind::Gdl2 => gdl2(text, templates, terminology, port).await,
    }
}

async fn gdl2(
    text: &str,
    templates: &Templates,
    terminology: &Terminology,
    port: &CheckTerminology,
) -> Report {
    let guideline = match read_guideline(text) {
        Ok(guideline) => guideline,
        Err(error) => return Report::Unread(error),
    };
    let system_mapping = match mapping(terminology) {
        Ok(system_mapping) => system_mapping,
        Err(error) => return Report::Mapping(error),
    };
    let canonical = match write_guideline(&guideline) {
        Ok(canonical) => canonical,
        Err(error) => return Report::Canonical(error),
    };
    let context = Context {
        definitions: templates,
        terminology: port,
        mapping: &system_mapping,
        translate: terminology.translate,
    };
    let source = Source {
        canonical: canonical.as_bytes(),
        guideline: &guideline,
    };
    match compile(source, context).await {
        Ok(program) => Report::Compiled(Box::new(program)),
        Err(error) => Report::Refused(error),
    }
}
