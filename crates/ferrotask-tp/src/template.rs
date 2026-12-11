// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! ADL2 archetypes and templates of PROC 2.0.0 definitions (draft,
//! "Archetypes and templates of definitions").
//!
//! [`Templates::load`] reads a set of ADL2 archetypes and templates through
//! `openehr-adl`, validates each one against [`PROC_RM`], the openEHR RM
//! extended by the draft's class table (AOM2 `master11-rm_adaptation`), and
//! compiles every template to its OPT2. [`Templates`] answers
//! [`TemplateCheck`] through `openehr-adl`'s instance check, so a
//! definition naming a template is held to it (rule D7). Parsing,
//! validation, compilation and the instance check are `openehr-adl`'s; this
//! module only orders them and names each refusal's artefact.

use std::collections::BTreeMap;

use openehr_adl::artefact::ArchetypeRepository;
use openehr_adl::assemble::parse_artefact;
use openehr_adl::error::SyntaxError;
use openehr_adl::instance::{InstanceChecker, InstanceFinding};
use openehr_adl::opt::{OptError, RawOpt, create_opt};
use openehr_adl::parse::Dialect;
use openehr_adl::validate::bindings::NoTerminologyResolver;
use openehr_adl::validate::catalogue::Severity;
use openehr_adl::validate::rm_extended::ExtendedRmModel;
use openehr_adl::validate::{ValidationIssue, validate};
use openehr_am::v2_4::aom2::archetype::archetype::Archetype;
use openehr_am::v2_4::aom2::archetype::authored_archetype::AuthoredArchetype;
use openehr_am::v2_4::aom2::archetype::operational_template::OperationalTemplate;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_rm::v1_2::model::ClassTable;

use crate::source::TemplateCheck;

/// The openEHR RM 1.2.0 extended by the PROC 2.0.0 draft's class table, the
/// model a template of a definition is validated against.
pub static PROC_RM: ExtendedRmModel = ExtendedRmModel::new(PROC_RM_NAME, &TABLES);

const PROC_RM_NAME: &str = "openEHR RM 1.2.0 with the PROC 2.0.0 draft";

static TABLES: [&ClassTable; 1] = [&openehr_proc::draft::proc_2_0::model::TABLE];

/// A loaded set of archetypes and templates, each template compiled to its
/// OPT2.
#[derive(Debug, Clone, Default)]
pub struct Templates {
    repository: ArchetypeRepository,
    operational: BTreeMap<String, RawOpt>,
}

/// A set `openehr-adl` refuses to load.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum TemplateRefusal {
    /// A source does not parse as ADL2.
    #[error("source {index} does not parse as ADL2")]
    Syntax {
        /// The source's position in the set.
        index: usize,
        /// Every syntax error, with its line and column.
        errors: Vec<SyntaxError>,
    },
    /// An artefact fails the AOM2 validity rules against [`PROC_RM`].
    #[error("{archetype_id} is not valid against {}", PROC_RM_NAME)]
    Invalid {
        /// The artefact's identifier.
        archetype_id: String,
        /// Every error, with its code and archetype path.
        issues: Vec<ValidationIssue>,
    },
    /// A template does not compile to an OPT2.
    #[error("{archetype_id} does not compile to an operational template")]
    Compile {
        /// The template's identifier.
        archetype_id: String,
        /// The compiler's failure.
        #[source]
        source: OptError,
    },
}

impl Templates {
    /// Loads `sources`, each the text of one ADL2 archetype or template.
    ///
    /// Every source is parsed first, so a template finds its parent whatever
    /// the order; then each artefact is validated, and each template
    /// compiled.
    ///
    /// # Errors
    ///
    /// Returns the [`TemplateRefusal`] of the first source that does not
    /// parse, the first artefact with a validation error, or the first
    /// template that does not compile.
    pub fn load<'a>(sources: impl IntoIterator<Item = &'a str>) -> Result<Self, TemplateRefusal> {
        let mut artefacts = Vec::new();
        for (index, source) in sources.into_iter().enumerate() {
            let archetype = parse_artefact(source, Dialect::Adl2)
                .map_err(|errors| TemplateRefusal::Syntax { index, errors })?;
            artefacts.push(archetype);
        }
        let mut repository = ArchetypeRepository::default();
        for archetype in &artefacts {
            repository.insert(archetype.clone());
        }
        for archetype in &artefacts {
            let issues: Vec<ValidationIssue> = validate(
                archetype,
                Some(&repository),
                &PROC_RM,
                &NoTerminologyResolver,
            )
            .into_iter()
            .filter(|issue| issue.severity == Severity::Error)
            .collect();
            if !issues.is_empty() {
                return Err(TemplateRefusal::Invalid {
                    archetype_id: archetype_id(archetype),
                    issues,
                });
            }
        }
        let mut operational = BTreeMap::new();
        for archetype in artefacts.iter().filter(|a| is_template(a)) {
            let archetype_id = archetype_id(archetype);
            let raw =
                create_opt(archetype, &repository).map_err(|source| TemplateRefusal::Compile {
                    archetype_id: archetype_id.clone(),
                    source,
                })?;
            operational.insert(archetype_id, raw);
        }
        Ok(Self {
            repository,
            operational,
        })
    }

    /// Returns the OPT2 of the template `archetype_id`, the full identifier
    /// `ARCHETYPED.template_id` names.
    #[must_use]
    pub fn operational(&self, archetype_id: &str) -> Option<&OperationalTemplate> {
        self.operational.get(archetype_id).map(|raw| &raw.template)
    }

    /// Returns the identifiers of the loaded templates, in order.
    pub fn template_ids(&self) -> impl Iterator<Item = &str> {
        self.operational.keys().map(String::as_str)
    }

    /// Returns the repository the set was validated and compiled against.
    #[must_use]
    pub fn repository(&self) -> &ArchetypeRepository {
        &self.repository
    }
}

impl TemplateCheck for Templates {
    #[expect(
        clippy::disallowed_types,
        reason = "openehr-adl checks an instance as canonical JSON, the definition's wire form"
    )]
    fn check(
        &self,
        template_id: &str,
        definition: &ProcDefinition,
    ) -> Result<Option<Vec<InstanceFinding>>, serde_json::Error> {
        let Some(raw) = self.operational.get(template_id) else {
            return Ok(None);
        };
        let instance: serde_json::Value = serde_json::to_value(definition)?;
        Ok(Some(
            InstanceChecker::from_raw(raw, &PROC_RM).check(&instance),
        ))
    }
}

fn is_template(archetype: &Archetype) -> bool {
    matches!(
        archetype,
        Archetype::AuthoredArchetype(authored)
            if matches!(authored.as_ref(), AuthoredArchetype::Template(_))
    )
}

fn archetype_id(archetype: &Archetype) -> String {
    match archetype {
        Archetype::AuthoredArchetype(authored) => match authored.as_ref() {
            AuthoredArchetype::AuthoredArchetype(data) => data.archetype_id.to_string(),
            AuthoredArchetype::Template(template) => template.archetype_id.to_string(),
            AuthoredArchetype::OperationalTemplate(opt) => opt.archetype_id.to_string(),
        },
        Archetype::TemplateOverlay(overlay) => overlay.archetype_id.to_string(),
    }
}
