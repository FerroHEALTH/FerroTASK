// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Outputs, actions and cards (CDS 3.0.0 draft, master09) and the automation
//! ceiling (master03, Automation ceiling and action classes): `L-OUTPUT`,
//! `L-ACTION`, `L-CARD`, `L-CARD-TEXT`, `L-AUTOMATION` and the target part
//! of `L-DATA-PATH`. The expressions of outputs and dynamic values are typed
//! with the expressions.

use std::collections::BTreeSet;
use std::str::FromStr;

use ferrotask_engine::retrieve::compile::ENTRY_CLASSES;
use ferrotask_engine::retrieve::compile::definition::composition_types;
use openehr_base::v1_3::base_types::identification::archetype_id::ArchetypeId;

use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_cds::draft::cds_3_0::output::action_definition::ActionDefinition;
use openehr_cds::draft::cds_3_0::output::action_kind::ActionKind;
use openehr_cds::draft::cds_3_0::output::output_definition::OutputDefinition;
use openehr_cds::draft::cds_3_0::output::rm_entry_class::RmEntryClass;

use crate::check::data::generation;
use crate::check::{Ctx, items};
use crate::refusal::LoadCode;
use ferrotask_tp::id::{DefinitionClass, definition_id, is_name};

/// The summary length CDS Hooks admits is under 140 characters (master09,
/// `CARD_DEFINITION`).
const SUMMARY_LIMIT: usize = 140;

/// Runs the output, action, card and automation checks.
pub(crate) fn check(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    for (index, output) in items(&module.outputs).iter().enumerate() {
        output_checks(ctx, index, output);
    }
    for (index, action) in items(&module.actions).iter().enumerate() {
        action_checks(ctx, index, action);
    }
    cards(ctx);
    ceiling(ctx);
}

/// The RM types at a composition path of a template, or why there are none.
pub(crate) fn target_types(
    ctx: &Ctx<'_>,
    template_id: &str,
    path: &str,
) -> Result<BTreeSet<String>, String> {
    let template = ctx
        .context
        .artefacts
        .templates()
        .get(template_id)
        .ok_or_else(|| format!("the CDR serves no template `{template_id}`"))?;
    let rm = generation(&ctx.module.rm_release)
        .ok_or_else(|| "no RM release types the path".to_owned())?;
    composition_types(template, path, rm, "").map_err(|error| error.fault().to_string())
}

/// Whether a value of the output type `output_type` can be written at a node
/// of `rm_type` (master09, `OUTPUT_TARGET`).
fn writable(output_type: &str, rm_type: &str) -> bool {
    match output_type {
        "Integer" | "Integer64" => rm_type == "DV_COUNT",
        "Boolean" => rm_type == "DV_BOOLEAN",
        "String" => rm_type == "DV_TEXT",
        other => other == rm_type,
    }
}

/// The RM entry class the last archetype predicate of an entry class names
/// along a composition path.
fn entry_class_of(path: &str) -> Option<String> {
    path.split('/')
        .filter_map(|segment| segment.split_once('[')?.1.strip_suffix(']'))
        .filter_map(|predicate| ArchetypeId::from_str(predicate).ok())
        .map(|archetype| archetype.rm_entity().to_owned())
        .rfind(|class| ENTRY_CLASSES.contains(&class.as_str()))
}

fn output_checks(ctx: &mut Ctx<'_>, index: usize, output: &OutputDefinition) {
    let at = format!("/outputs/{index}");
    if let Some(precision) = output.precision {
        let numeric = matches!(output.r#type.as_str(), "Real" | "DV_QUANTITY");
        if !(0..=15).contains(&precision) || !numeric {
            ctx.refuse(
                LoadCode::Output,
                format!("{at}/precision"),
                "a precision is 0 to 15 and only on a `Real` or `DV_QUANTITY` output",
            );
        }
    }
    if let Some(target) = &output.target {
        match &output.rm_class {
            None => ctx.refuse(
                LoadCode::Output,
                format!("{at}/rm_class"),
                "an output with a target has an RM class",
            ),
            Some(rm_class)
                if entry_class_of(&target.path).as_deref()
                    != Some(rm_class.as_str().to_uppercase().as_str()) =>
            {
                ctx.refuse(
                    LoadCode::Output,
                    format!("{at}/rm_class"),
                    "the RM class is not that of the entry holding the target path",
                );
            }
            Some(_) => {}
        }
        match target_types(ctx, &target.template_id, &target.path) {
            Err(why) => ctx.refuse(LoadCode::DataPath, format!("{at}/target/path"), why),
            Ok(types)
                if !types
                    .iter()
                    .all(|rm_type| writable(&output.r#type, rm_type)) =>
            {
                ctx.refuse(
                    LoadCode::Output,
                    format!("{at}/target/path"),
                    format!(
                        "an output of type `{}` cannot be written at {}",
                        output.r#type,
                        types
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
            }
            Ok(_) => {}
        }
    }
    let score_ok = matches!(
        output.rm_class,
        Some(RmEntryClass::Observation | RmEntryClass::Evaluation)
    );
    match &output.action_class {
        ActionClass::Score if !score_ok || output.target.is_none() => {
            ctx.refuse(
                LoadCode::Output,
                format!("{at}/rm_class"),
                "a score is an OBSERVATION or EVALUATION",
            );
            ctx.refuse(
                LoadCode::Automation,
                format!("{at}/action_class"),
                "a score output has the RM class OBSERVATION or EVALUATION and a target",
            );
        }
        ActionClass::WorklistPriority
            if output.rm_class.is_some()
                || output.target.is_some()
                || output.r#type != "DV_CODED_TEXT" =>
        {
            ctx.refuse(
                LoadCode::Output,
                format!("{at}/action_class"),
                "a worklist priority has no RM class, no target and the type DV_CODED_TEXT",
            );
            ctx.refuse(
                LoadCode::Automation,
                format!("{at}/action_class"),
                "a worklist_priority output has no RM class, no target and the type DV_CODED_TEXT",
            );
        }
        _ => {}
    }
}

fn action_checks(ctx: &mut Ctx<'_>, index: usize, action: &ActionDefinition) {
    let at = format!("/actions/{index}");
    match action.kind {
        ActionKind::DraftEntry
            if action.template_id.is_none()
                || action.rm_class.is_none()
                || action.plan_id.is_some() =>
        {
            ctx.refuse(
                LoadCode::Action,
                at.clone(),
                "a draft entry has a template and an RM class and no plan",
            );
        }
        ActionKind::PlanActivation if action.plan_id.is_none() || action.template_id.is_some() => {
            ctx.refuse(
                LoadCode::Action,
                at.clone(),
                "a plan activation has a plan and no template",
            );
        }
        _ => {}
    }
    if let Some(plan) = &action.plan_id {
        if !definition_id(plan).is_ok_and(|parts| parts.class == DefinitionClass::WorkPlan) {
            ctx.refuse(
                LoadCode::Action,
                format!("{at}/plan_id"),
                format!("`{plan}` does not match the work-plan-id rule"),
            );
        }
        let pinned = items(&ctx.module.dependencies.artefacts)
            .iter()
            .any(|pin| pin.kind == ArtefactKind::WorkPlan && pin.id == *plan);
        if !pinned {
            ctx.refuse(
                LoadCode::Action,
                format!("{at}/plan_id"),
                format!("`{plan}` names no pinned work plan"),
            );
        }
        crate::check::expr::values::plan_checks(ctx, &at, action, plan);
    }
    if action.kind == ActionKind::DraftEntry
        && let Some(template) = &action.template_id
    {
        for (i, value) in items(&action.values).iter().enumerate() {
            if let Err(why) = target_types(ctx, template, &value.target) {
                ctx.refuse(LoadCode::Action, format!("{at}/values/{i}/target"), why);
            }
        }
    }
}

/// `L-CARD` and `L-CARD-TEXT`.
fn cards(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let actions: BTreeSet<&str> = items(&module.actions)
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    let codes: BTreeSet<&str> = items(&module.terminology.codes)
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    let mut placeholders_used = false;
    for (index, card) in items(&module.cards).iter().enumerate() {
        let at = format!("/cards/{index}");
        if !items(&card.suggestions).is_empty() && card.selection_behavior.is_none() {
            ctx.refuse(
                LoadCode::Card,
                format!("{at}/selection_behavior"),
                "a card with suggestions has a selection behaviour",
            );
        }
        for (i, suggestion) in items(&card.suggestions).iter().enumerate() {
            for (j, action) in items(&suggestion.actions).iter().enumerate() {
                if !actions.contains(action.as_str()) {
                    ctx.refuse(
                        LoadCode::Card,
                        format!("{at}/suggestions/{i}/actions/{j}"),
                        format!("`{action}` names no action"),
                    );
                }
            }
        }
        for (i, reason) in items(&card.override_reasons).iter().enumerate() {
            if !codes.contains(reason.as_str()) {
                ctx.refuse(
                    LoadCode::Card,
                    format!("{at}/override_reasons/{i}"),
                    format!("`{reason}` names no code reference"),
                );
            }
        }
        for set in &module.terminology.term_definitions {
            for term in &set.terms {
                if term.code == card.summary {
                    match placeholders(&term.text) {
                        Ok(found) if !found.is_empty() => {
                            ctx.refuse(
                                LoadCode::CardText,
                                format!("{at}/summary"),
                                "a card summary holds no placeholder",
                            );
                        }
                        Err(why) => ctx.refuse(LoadCode::CardText, format!("{at}/summary"), why),
                        Ok(_) => {}
                    }
                    if term.text.chars().count() >= SUMMARY_LIMIT {
                        ctx.refuse(
                            LoadCode::CardText,
                            format!("{at}/summary"),
                            format!("the `{}` summary has 140 characters or more", set.language),
                        );
                    }
                }
                if card.detail.as_ref() == Some(&term.code) {
                    match placeholders(&term.text) {
                        Ok(found) => {
                            placeholders_used |= !found.is_empty();
                            for name in found {
                                if !renderable_name(ctx, &name) {
                                    ctx.refuse(
                                        LoadCode::CardText,
                                        format!("{at}/detail"),
                                        format!("the placeholder `{name}` names no definition or output of a renderable type"),
                                    );
                                }
                            }
                        }
                        Err(why) => ctx.refuse(LoadCode::CardText, format!("{at}/detail"), why),
                    }
                }
            }
        }
    }
    let has_not_available = module
        .terminology
        .term_definitions
        .iter()
        .all(|set| set.terms.iter().any(|term| term.code == "not_available"));
    if placeholders_used && !has_not_available {
        ctx.refuse(
            LoadCode::CardText,
            "/terminology/term_definitions",
            "a module that uses a placeholder defines the term `not_available`",
        );
    }
}

/// Whether a placeholder names a definition or output whose declared type
/// is a primitive type or an RM data value type (master07, Placeholders in
/// card texts).
fn renderable_name(ctx: &Ctx<'_>, name: &str) -> bool {
    let module = ctx.module;
    let declared = items(&module.definitions)
        .iter()
        .find(|definition| definition.name == name)
        .map(|definition| definition.r#type.as_str())
        .or_else(|| {
            items(&module.outputs)
                .iter()
                .find(|o| o.name == name)
                .map(|o| o.r#type.as_str())
        });
    declared.is_some_and(|declared| {
        matches!(
            declared,
            "Integer"
                | "Integer64"
                | "Real"
                | "Double"
                | "String"
                | "Boolean"
                | "Iso8601_date"
                | "Iso8601_date_time"
                | "Iso8601_time"
                | "Iso8601_duration"
                | "Terminology_code"
        ) || openehr_rm::v1_2::model::is_a(declared, "DATA_VALUE")
    })
}

/// Reads a card text by the `card-text` rule and returns its placeholders.
fn placeholders(text: &str) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find(['{', '}']) {
        let (_, tail) = rest.split_at(index);
        if let Some(after) = tail.strip_prefix("{{").or_else(|| tail.strip_prefix("}}")) {
            rest = after;
            continue;
        }
        let Some(inner) = tail.strip_prefix('{') else {
            return Err("a card text holds a lone `}`".to_owned());
        };
        let Some((name, after)) = inner.split_once('}') else {
            return Err("a card text holds an unclosed `{`".to_owned());
        };
        if !is_name(name) {
            return Err(format!("`{{{name}}}` is no placeholder"));
        }
        found.push(name.to_owned());
        rest = after;
    }
    Ok(found)
}

/// The ceiling part of `L-AUTOMATION`: `unattended_derived` needs a `score`
/// or `worklist_priority` output.
fn ceiling(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let derived = module.intended_use.automation_ceiling == AutomationCeiling::UnattendedDerived;
    let has_derived = items(&module.outputs).iter().any(|output| {
        matches!(
            output.action_class,
            ActionClass::Score | ActionClass::WorklistPriority
        )
    });
    if derived && !has_derived {
        ctx.refuse(
            LoadCode::Automation,
            "/intended_use/automation_ceiling",
            "a ceiling of unattended_derived needs a score or worklist_priority output",
        );
    }
}
