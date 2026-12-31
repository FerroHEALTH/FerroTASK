// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Data requirements and inputs (CDS 3.0.0 draft, master06; master03,
//! Inputs, parameters and the signature).
//!
//! Each requirement is checked and compiled by `ferrotask_engine::retrieve`,
//! whose refusals map onto `L-DATA-ARCHETYPE`, `L-DATA-PATH`,
//! `L-DATA-RMTYPE`, `L-DATA-EVENTS` and `L-DATA-SHAPE`; `L-INPUT` is
//! checked here. The selection expressions are typed with the expressions.

use ferrotask_engine::retrieve::compile::{CompiledRequirement, Fault, Reader};
use openehr_cds::draft::cds_3_0::data::cardinality_kind::CardinalityKind;
use openehr_lang::v1_1::el::types::ElType;
use openehr_rm::Generation;
use openehr_rm::v1_2::model::is_a;

use crate::check::{Ctx, items};
use crate::refusal::LoadCode;

/// The RM release a module's `rm_release` names, among those the engine
/// types against.
pub(crate) fn generation(rm_release: &str) -> Option<Generation> {
    [Generation::V1_1, Generation::V1_2]
        .into_iter()
        .find(|generation| generation.spec_version() == rm_release)
}

/// Checks and compiles every data requirement, and checks the inputs.
pub(crate) fn check(ctx: &mut Ctx<'_>) -> Vec<CompiledRequirement> {
    inputs(ctx);
    let Some(rm) = generation(&ctx.module.rm_release) else {
        // NOTE: master13 names no code for an RM release the engine does not
        // hold; the release types every data path, so the path code refuses it.
        ctx.refuse(
            LoadCode::DataRmType,
            "/rm_release",
            format!(
                "`{}` is no RM release the engine types against",
                ctx.module.rm_release
            ),
        );
        return Vec::new();
    };
    let templates = ctx.context.artefacts.templates();
    let mut compiled = Vec::new();
    for (index, requirement) in items(&ctx.module.data_requirements).iter().enumerate() {
        let at = format!("/data_requirements/{index}");
        match CompiledRequirement::compile(requirement, Reader::Retrieve, rm, templates, &at) {
            Ok(requirement) => compiled.push(requirement),
            Err(error) => {
                let code = code(error.fault());
                ctx.refuse(code, error.path(), error.to_string());
            }
        }
    }
    compiled
}

/// The load code of a requirement's refusal (master13, Load refusals).
fn code(fault: &Fault) -> LoadCode {
    match fault {
        Fault::ArchetypeId(_) | Fault::EntryClass(_) => LoadCode::DataArchetype,
        Fault::DuplicateRequirement(_) => LoadCode::NameDuplicate,
        Fault::Path(_)
        | Fault::Subject(_)
        | Fault::TemplateUnknown(_)
        | Fault::ArchetypeUnknown(_)
        | Fault::PathUnresolved(_)
        | Fault::PathRepeats(_) => LoadCode::DataPath,
        Fault::ElementType(_) | Fault::TypeMismatch { .. } => LoadCode::DataRmType,
        Fault::EventsNodes(_) => LoadCode::DataEvents,
        Fault::Enumeration(_) => LoadCode::JsonShape,
        _ => LoadCode::DataShape,
    }
}

/// `L-INPUT`: an input's requirement and element exist, its type conforms
/// to the element's by the requirement's cardinality, and only a list input
/// has a `max`.
fn inputs(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    for (index, input) in items(&module.inputs).iter().enumerate() {
        let at = format!("/inputs/{index}");
        let declared = ferrotask_engine::expression::types::parse_type(&input.r#type).ok();
        let is_list = matches!(declared, Some(ElType::List(_)));
        if input.max.is_some() && !is_list {
            ctx.refuse(
                LoadCode::Input,
                format!("{at}/max"),
                "an input of a type that is no list has no `max`",
            );
        }
        let (requirement_name, element_name) = match (&input.data_requirement, &input.element) {
            (None, None) => continue,
            (Some(requirement), Some(element)) => (requirement, element),
            _ => {
                ctx.refuse(
                    LoadCode::Input,
                    at,
                    "`data_requirement` and `element` are given together",
                );
                continue;
            }
        };
        let Some(requirement) = items(&module.data_requirements)
            .iter()
            .find(|r| r.name == *requirement_name)
        else {
            ctx.refuse(
                LoadCode::Input,
                format!("{at}/data_requirement"),
                format!("`{requirement_name}` names no data requirement"),
            );
            continue;
        };
        let Some(element) = requirement
            .elements
            .iter()
            .find(|e| e.name == *element_name)
        else {
            ctx.refuse(
                LoadCode::Input,
                format!("{at}/element"),
                format!("`{element_name}` names no element"),
            );
            continue;
        };
        let item = match (&requirement.cardinality, &declared) {
            (CardinalityKind::One, Some(declared)) => Some(declared.clone()),
            (CardinalityKind::Many, Some(ElType::List(item))) => Some((**item).clone()),
            _ => None,
        };
        let conforms = item.is_some_and(|item| rm_conforms(&element.rm_type, &item));
        if !conforms {
            ctx.refuse(
                LoadCode::Input,
                format!("{at}/type"),
                format!(
                    "`{}` does not conform to the element type `{}`",
                    input.r#type, element.rm_type
                ),
            );
        }
    }
}

/// Whether a value of the RM type `rm_type` conforms to the EL type
/// `declared`: a model type it is or descends from, or the EL type
/// master04's conversions give it.
pub(crate) fn rm_conforms(rm_type: &str, declared: &ElType) -> bool {
    match declared {
        ElType::Model(name) => is_a(rm_type, name),
        ElType::TerminologyCode => is_a(rm_type, "DV_CODED_TEXT") || rm_type == "CODE_PHRASE",
        ElType::Integer64 => rm_type == "DV_COUNT",
        ElType::Date => rm_type == "DV_DATE",
        ElType::DateTime => rm_type == "DV_DATE_TIME",
        ElType::Any => true,
        _ => false,
    }
}
