// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Compiling a guideline once at load (`docs/architecture.md` section 6.8).
//!
//! Every binding path is resolved against the OPT its `template_id` names,
//! fetched through the [`DefinitionPort`], and every OPT's SHA-256 joins the
//! program's key. Every variable is resolved to a binding or a local
//! variable, every expression typed, every `use_template` target and gt-code
//! checked, and every binding an `is_a` reaches classified (section 5.4). A
//! guideline that fails any check is refused with every [`Diagnostic`] at
//! once; nothing loads with a warning.

pub mod fault;

mod bindings;
mod expr;
mod opt;
mod rules;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use openehr_cds::v2_0::guideline::guideline::Guideline;

use crate::gdl2::compile::fault::{Diagnostic, Fault};
use crate::gdl2::program::{ContentHash, Program, ProgramKey};
use crate::terminology::TerminologyPort;
use crate::terminology::compile::{LoadError, TermBindings};
use crate::terminology::mapping::SystemMapping;

/// The largest artefact a load accepts, in canonical bytes (section 6.8).
pub const MAX_ARTEFACT_BYTES: usize = 1024 * 1024;

/// The CDR's definition API, as far as a load reads it.
pub trait DefinitionPort {
    /// A call that did not return the template.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Fetches the OPT 1.4 of `template_id`
    /// (`GET /definition/template/adl1.4/{template_id}`), as served.
    fn operational_template(
        &self,
        template_id: &str,
    ) -> impl Future<Output = Result<String, Self::Error>> + Send;
}

/// The guideline a load compiles: its canonical bytes, which the program
/// is keyed by, and the model the reader read them onto.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    /// The canonical bytes.
    pub canonical: &'a [u8],
    /// The guideline.
    pub guideline: &'a Guideline,
}

/// The ports and settings a load runs with.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a, D, T> {
    /// The CDR's definition API.
    pub definitions: &'a D,
    /// The terminology server.
    pub terminology: &'a T,
    /// The terminology mapping of the `terminology` runtime setting.
    pub mapping: &'a SystemMapping,
    /// Whether a value in another terminology is translated.
    pub translate: bool,
}

/// Why a load did not produce a program.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CompileError<D: std::error::Error + 'static, T: std::error::Error + 'static> {
    /// The guideline is refused, with every diagnostic.
    #[error("the guideline is refused with {} diagnostic(s)", .0.len())]
    Refused(Vec<Diagnostic>),
    /// The OPT of a template id could not be fetched.
    #[error("the template {template_id} could not be fetched")]
    Definition {
        /// The template id.
        template_id: String,
        /// The failed call.
        #[source]
        source: D,
    },
    /// The value set check of a binding did not reach an answer.
    #[error("{path}: the value set check of {url:?} failed")]
    Terminology {
        /// The canonical URL.
        url: String,
        /// The JSON path of the code.
        path: String,
        /// The failed call.
        #[source]
        source: T,
    },
}

/// Compiles one guideline.
///
/// # Errors
///
/// Returns [`CompileError::Refused`] with every diagnostic when any check
/// fails, and the other variants when a port call fails.
pub async fn compile<D, T>(
    source: Source<'_>,
    context: Context<'_, D, T>,
) -> Result<Program, CompileError<D::Error, T::Error>>
where
    D: DefinitionPort + Sync,
    T: TerminologyPort + Sync,
{
    if source.canonical.len() > MAX_ARTEFACT_BYTES {
        return Err(CompileError::Refused(vec![Diagnostic {
            path: String::new(),
            fault: Fault::TooLarge {
                bytes: source.canonical.len(),
            },
        }]));
    }
    let guideline = source.guideline;
    let definition = &guideline.definition;
    let mut diagnostics = Vec::new();
    let template_ids: BTreeSet<&str> = definition
        .data_bindings
        .iter()
        .flatten()
        .filter_map(|(_, binding)| binding.template_id.as_deref())
        .collect();
    let mut templates = BTreeMap::new();
    let mut hashes = BTreeMap::new();
    for template_id in template_ids {
        let xml = context
            .definitions
            .operational_template(template_id)
            .await
            .map_err(|source| CompileError::Definition {
                template_id: template_id.to_owned(),
                source,
            })?;
        hashes.insert(template_id.to_owned(), ContentHash::of(xml.as_bytes()));
        // NOTE: docs/architecture.md section 6.8: an OPT that does not read is
        // a refusal of the guideline, named by its template id.
        match openehr_its::opt14::from_xml(&xml) {
            Ok(template) => {
                templates.insert(template_id.to_owned(), template);
            }
            Err(_) => diagnostics.push(Diagnostic {
                path: "/definition/data_bindings".to_owned(),
                fault: Fault::TemplateUnreadable {
                    template_id: template_id.to_owned(),
                },
            }),
        }
    }
    let defined = defined_codes(guideline);
    let bound = bindings::bind(definition, &templates, &mut diagnostics);
    let compiled = rules::compile_rules(guideline, &bound, &defined, &mut diagnostics);
    let term_bindings = term_bindings(guideline);
    diagnostics.extend(unbound(guideline, &compiled.reached));
    let terminology = match crate::terminology::compile::compile(
        &term_bindings,
        &compiled.reached,
        context.mapping,
        context.translate,
        context.terminology,
    )
    .await
    {
        Ok(terminology) => Some(terminology),
        Err(LoadError::Refused(refusals)) => {
            diagnostics.extend(refusals.into_iter().map(|refusal| Diagnostic {
                path: refusal_path(&refusal).to_owned(),
                fault: Fault::Terminology(refusal),
            }));
            None
        }
        Err(LoadError::Call { url, path, source }) => {
            return Err(CompileError::Terminology { url, path, source });
        }
    };
    let Some(terminology) = terminology.filter(|_| diagnostics.is_empty()) else {
        return Err(CompileError::Refused(diagnostics));
    };
    Ok(Program {
        key: ProgramKey {
            artefact: ContentHash::of(source.canonical),
            templates: hashes,
        },
        id: guideline.id.clone(),
        engine_version: env!("CARGO_PKG_VERSION").to_owned(),
        bindings: bound.bindings,
        variables: compiled.variables,
        locals: compiled.locals,
        pre_conditions: compiled.pre_conditions,
        default_actions: compiled.default_actions,
        rules: compiled.rules,
        templates: compiled.templates,
        terminology,
    })
}

/// A template whose OPT the CDR now serves with another hash than the
/// program compiled against.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the template {template_id} changed since the program compiled")]
pub struct TemplateChanged {
    /// The template id.
    pub template_id: String,
    /// The hash the program compiled against.
    pub compiled: ContentHash,
    /// The hash the CDR serves.
    pub served: ContentHash,
}

/// Why a program is refused at a recheck of its templates.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RecheckError<D: std::error::Error + 'static> {
    /// The CDR serves another OPT for a template id: the artefact is refused
    /// like a retired one until it is compiled and approved again (6.8).
    #[error("{} template(s) changed", .0.len())]
    Changed(Vec<TemplateChanged>),
    /// The OPT of a template id could not be fetched.
    #[error("the template {template_id} could not be fetched")]
    Definition {
        /// The template id.
        template_id: String,
        /// The failed call.
        #[source]
        source: D,
    },
}

/// Fetches every OPT `program` compiled against and checks its hash.
///
/// # Errors
///
/// Returns [`RecheckError::Changed`] with every changed template, and
/// [`RecheckError::Definition`] when a fetch fails.
pub async fn recheck<D: DefinitionPort + Sync>(
    program: &Program,
    definitions: &D,
) -> Result<(), RecheckError<D::Error>> {
    let mut changed = Vec::new();
    for (template_id, compiled) in &program.key.templates {
        let xml = definitions
            .operational_template(template_id)
            .await
            .map_err(|source| RecheckError::Definition {
                template_id: template_id.clone(),
                source,
            })?;
        let served = ContentHash::of(xml.as_bytes());
        if &served != compiled {
            changed.push(TemplateChanged {
                template_id: template_id.clone(),
                compiled: compiled.clone(),
                served,
            });
        }
    }
    if changed.is_empty() {
        Ok(())
    } else {
        Err(RecheckError::Changed(changed))
    }
}

/// Returns the gt-codes the guideline's terminology defines in its original
/// language.
fn defined_codes(guideline: &Guideline) -> BTreeSet<String> {
    guideline
        .ontology
        .term_definitions
        .get(&guideline.language.original_language.code_string)
        .map(|definitions| definitions.terms.keys().cloned().collect())
        .unwrap_or_default()
}

/// Returns the two-level term bindings of the patched `TERMINOLOGY`
/// (FerroTASK #323) as the terminology classification reads them, each
/// code list with its JSON path.
fn term_bindings(guideline: &Guideline) -> TermBindings {
    let mut table = TermBindings::new();
    for (terminology_id, binding) in guideline.ontology.term_bindings.iter().flatten() {
        for (gt_code, codes) in binding.bindings.iter().flatten() {
            table = table.with(
                terminology_id.clone(),
                gt_code.clone(),
                codes.codes.clone().unwrap_or_default(),
                format!("/ontology/term_bindings/{terminology_id}/bindings/{gt_code}/codes"),
            );
        }
    }
    table
}

fn refusal_path(refusal: &crate::terminology::compile::Refusal) -> &str {
    use crate::terminology::compile::Refusal;
    match refusal {
        Refusal::UnmappedTerminology { path, .. }
        | Refusal::Unclassified { path, .. }
        | Refusal::UnknownValueSet { path, .. } => path,
    }
}

/// Refuses every gt-code an `is_a` reaches that the term bindings bind under
/// no terminology: such an `is_a` could only read unknown (section 6.8).
fn unbound(guideline: &Guideline, reached: &BTreeSet<String>) -> Vec<Diagnostic> {
    let bound: BTreeSet<&str> = guideline
        .ontology
        .term_bindings
        .iter()
        .flatten()
        .flat_map(|(_, binding)| binding.bindings.iter().flatten().map(|(gt, _)| gt.as_str()))
        .collect();
    reached
        .iter()
        .filter(|code| !bound.contains(code.as_str()))
        .map(|code| Diagnostic {
            path: "/ontology/term_bindings".to_owned(),
            fault: Fault::IsAWithoutBinding { code: code.clone() },
        })
        .collect()
}
