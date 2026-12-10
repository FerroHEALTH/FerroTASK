// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Data requirements and inputs (CDS 3.0.0 draft, master06; master03,
//! Inputs, parameters and the signature): `L-DATA-ARCHETYPE`, `L-DATA-PATH`,
//! `L-DATA-RMTYPE`, `L-DATA-EVENTS`, `L-DATA-SHAPE` and `L-INPUT`. The
//! selection expressions are typed with the expressions.

use std::collections::BTreeSet;

use openehr_cds::draft::cds_3_0::data::cardinality_kind::CardinalityKind;
use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_cds::draft::cds_3_0::data::reduction_kind::ReductionKind;
use openehr_cds::draft::cds_3_0::data::time_window::TimeWindow;
use openehr_its::opt14::types::CArchetypeRoot;
use openehr_lang::v1_1::el::types::ElType;
use openehr_rm::v1_2::model::is_a;

use crate::artefact::{Resolved, find_root, resolve};
use crate::check::{Ctx, items};
use crate::duration::Duration;
use crate::refusal::LoadCode;

/// The RM entry classes a requirement reads (master06, `Entry_class`).
pub(crate) const ENTRY_CLASSES: [&str; 5] = [
    "OBSERVATION",
    "EVALUATION",
    "INSTRUCTION",
    "ACTION",
    "ADMIN_ENTRY",
];

/// Returns the RM class an archetype identifier names, such as
/// `OBSERVATION` for `openEHR-EHR-OBSERVATION.blood_pressure.v2`.
pub(crate) fn archetype_class(archetype_id: &str) -> Option<&str> {
    let (qualified, _) = archetype_id.split_once('.')?;
    let mut parts = qualified.splitn(3, '-');
    let (_, _, class) = (parts.next()?, parts.next()?, parts.next()?);
    Some(class)
}

/// Runs the data requirement and input checks.
pub(crate) fn check(ctx: &mut Ctx<'_>) {
    for (index, requirement) in items(&ctx.module.data_requirements).iter().enumerate() {
        requirement_checks(ctx, index, requirement);
    }
    inputs(ctx);
}

/// The archetype root a requirement's paths resolve in: its template's
/// root of the archetype when it names a template, else the archetype.
fn root<'a>(ctx: &Ctx<'a>, requirement: &DataRequirement) -> Option<&'a CArchetypeRoot> {
    match &requirement.template_id {
        Some(template) => {
            let template = ctx.context.artefacts.template(template)?;
            find_root(&template.template().definition, &requirement.archetype_id)
        }
        None => ctx.context.artefacts.archetype(&requirement.archetype_id),
    }
}

fn requirement_checks(ctx: &mut Ctx<'_>, index: usize, requirement: &DataRequirement) {
    let at = format!("/data_requirements/{index}");
    let class = archetype_class(&requirement.archetype_id);
    if !class.is_some_and(|class| ENTRY_CLASSES.contains(&class)) {
        ctx.refuse(
            LoadCode::DataArchetype,
            format!("{at}/archetype_id"),
            format!(
                "`{}` names no archetype of an RM entry class",
                requirement.archetype_id
            ),
        );
    }
    shape(ctx, &at, requirement);
    let Some(root) = root(ctx, requirement) else {
        ctx.refuse(
            LoadCode::DataPath,
            format!("{at}/archetype_id"),
            format!(
                "no archetype or template definition of `{}` to resolve the paths in",
                requirement.archetype_id
            ),
        );
        return;
    };
    let mut events: BTreeSet<Option<String>> = BTreeSet::new();
    let mut through_events = false;
    for (element_index, element) in requirement.elements.iter().enumerate() {
        let element_at = format!("{at}/elements/{element_index}");
        let Some(resolved) = element_path(ctx, root, &element.path, &format!("{element_at}/path"))
        else {
            continue;
        };
        if element.path.contains("/events") {
            through_events = true;
            events.insert(resolved.events.clone());
        }
        let conforms = resolved
            .rm_types
            .iter()
            .all(|found| is_a(found, &element.rm_type));
        if !conforms {
            ctx.refuse(
                LoadCode::DataRmType,
                format!("{element_at}/rm_type"),
                format!(
                    "`{}` is not {} or an ancestor of it",
                    element.rm_type,
                    resolved.rm_types.join(", ")
                ),
            );
        }
    }
    if let Some(window) = &requirement.window {
        window_checks(ctx, &at, root, window, &mut events, &mut through_events);
    }
    if class == Some("OBSERVATION") && through_events && events.len() > 1 {
        ctx.refuse(
            LoadCode::DataEvents,
            format!("{at}/elements"),
            "the paths name different events nodes",
        );
    }
}

/// Resolves one element path, refusing it when it does not resolve once to
/// a data value.
fn element_path(
    ctx: &mut Ctx<'_>,
    root: &CArchetypeRoot,
    path: &str,
    at: &str,
) -> Option<Resolved> {
    match resolve(root, path) {
        Err(fault) => {
            ctx.refuse(LoadCode::DataPath, at, fault.to_string());
            None
        }
        Ok(resolved) if resolved.repeats => {
            ctx.refuse(
                LoadCode::DataPath,
                at,
                "the path can match more than one node within a row",
            );
            None
        }
        Ok(resolved)
            if resolved.rm_types.is_empty()
                || !resolved.rm_types.iter().all(|t| is_a(t, "DATA_VALUE")) =>
        {
            ctx.refuse(
                LoadCode::DataPath,
                at,
                "the path does not end at a data value",
            );
            None
        }
        Ok(resolved) => Some(resolved),
    }
}

/// The anchor path and the window's order (`TIME_WINDOW`).
fn window_checks(
    ctx: &mut Ctx<'_>,
    at: &str,
    root: &CArchetypeRoot,
    window: &TimeWindow,
    events: &mut BTreeSet<Option<String>>,
    through_events: &mut bool,
) {
    if let Some(anchor) = &window.anchor_path {
        let anchor_at = format!("{at}/window/anchor_path");
        if let Some(resolved) = element_path(ctx, root, anchor, &anchor_at) {
            if anchor.contains("/events") {
                *through_events = true;
                events.insert(resolved.events.clone());
            }
            if !resolved
                .rm_types
                .iter()
                .all(|t| t == "DV_DATE_TIME" || t == "DV_DATE")
            {
                ctx.refuse(
                    LoadCode::DataShape,
                    anchor_at,
                    "the anchor path ends at no DV_DATE_TIME or DV_DATE",
                );
            }
        }
    }
    if let (Some(start), Some(end)) = (&window.start_offset, &window.end_offset) {
        let ordered = Duration::parse(&start.value)
            .zip(Duration::parse(&end.value))
            .is_some_and(|(start, end)| end.least_length_minus(&start) >= 0.0);
        if !ordered {
            ctx.refuse(
                LoadCode::DataShape,
                format!("{at}/window"),
                "the window can be empty",
            );
        }
    }
}

/// The `DATA_REQUIREMENT` and `ORDER_KEY` invariants: unique element names
/// with no `anchor_time`, a `first` reduction with an order, a currency that
/// is not negative and order keys of an ordered element type.
fn shape(ctx: &mut Ctx<'_>, at: &str, requirement: &DataRequirement) {
    let mut names = BTreeSet::new();
    for (index, element) in requirement.elements.iter().enumerate() {
        if element.name == "anchor_time" || !names.insert(element.name.as_str()) {
            ctx.refuse(
                LoadCode::DataShape,
                format!("{at}/elements/{index}/name"),
                format!("the element name `{}` repeats or is reserved", element.name),
            );
        }
    }
    let order = items(&requirement.order);
    if requirement.reduction == Some(ReductionKind::First) && order.is_empty() {
        ctx.refuse(
            LoadCode::DataShape,
            format!("{at}/reduction"),
            "a `first` reduction needs an order",
        );
    }
    if let Some(currency) = &requirement.currency
        && (currency.value.starts_with('-') || Duration::parse(&currency.value).is_none())
    {
        ctx.refuse(
            LoadCode::DataShape,
            format!("{at}/currency"),
            "the currency is negative or no duration",
        );
    }
    for (index, key) in order.iter().enumerate() {
        let key_at = format!("{at}/order/{index}/element");
        if key.element == "anchor_time" {
            continue;
        }
        match requirement
            .elements
            .iter()
            .find(|element| element.name == key.element)
        {
            None => ctx.refuse(
                LoadCode::DataShape,
                key_at,
                format!("`{}` names no element", key.element),
            ),
            Some(element) if !openehr_rm::v1_2::model::conforms_to_ordered(&element.rm_type) => {
                ctx.refuse(
                    LoadCode::DataShape,
                    key_at,
                    format!("`{}` is of no ordered type", key.element),
                );
            }
            Some(_) => {}
        }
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
