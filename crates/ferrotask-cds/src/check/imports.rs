// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Imports and the dependency manifest (CDS 3.0.0 draft, master03, Imports
//! and visibility and `DEPENDENCY_MANIFEST`): `L-IMPORT-UNRESOLVED`,
//! `L-IMPORT-CYCLE`, `L-IMPORT-MODIFIER`, the input names of
//! `L-IMPORT-BINDING` and `L-MANIFEST`. The types of the bindings and the
//! visibility of what an expression reads are checked with the expressions.

use std::collections::{BTreeMap, BTreeSet};

use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind;
use openehr_cds::draft::cds_3_0::module::artefact_pin::ArtefactPin;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_cds::draft::cds_3_0::output::action_kind::ActionKind;

use crate::check::{Ctx, items};
use crate::refusal::LoadCode;
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_tp::canonical::digest_matches;
use ferrotask_tp::id::{definition_id, module_id};

/// Runs the import and manifest checks.
pub(crate) fn check(ctx: &mut Ctx<'_>) {
    imports(ctx);
    modules_manifest(ctx);
    artefacts_manifest(ctx);
}

/// Whether the module's state is `published` or `deprecated`.
fn released(ctx: &Ctx<'_>) -> bool {
    ctx.state.is_some_and(LifecycleState::is_released)
}

/// Each import: no cycle, loaded at its pinned digest, no modifier in a
/// released module, and bindings that name exactly the imported inputs.
fn imports(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let pins: BTreeMap<&str, _> = module_pins(module)
        .map(|(_, pin)| (pin.id.as_str(), pin))
        .collect();
    for (index, import) in items(&module.imports).iter().enumerate() {
        let at = format!("/imports/{index}");
        let id = import.module.value.as_str();
        if id == module.id.value || reaches(ctx, id, &module.id.value) {
            ctx.refuse(
                LoadCode::ImportCycle,
                format!("{at}/module"),
                format!("importing `{id}` closes a cycle"),
            );
            continue;
        }
        if released(ctx) && module_id(id).is_ok_and(|parts| !parts.version.is_release()) {
            ctx.refuse(
                LoadCode::ImportModifier,
                format!("{at}/module"),
                format!("a released module imports `{id}`, which carries a version modifier"),
            );
        }
        let Some(imported) = ctx.loaded.get(id) else {
            ctx.refuse(
                LoadCode::ImportUnresolved,
                format!("{at}/module"),
                format!("`{id}` is not loaded"),
            );
            continue;
        };
        if let Some(digest) = pins.get(id).and_then(|pin| pin.digest.as_ref())
            && !digest_matches(&digest.algorithm, &digest.value, imported.canonical())
        {
            ctx.refuse(
                LoadCode::ImportUnresolved,
                format!("{at}/module"),
                format!("the loaded `{id}` differs from its manifest pin's digest"),
            );
        }
        let inputs: BTreeMap<&str, i32> = items(&imported.module().inputs)
            .iter()
            .map(|input| (input.name.as_str(), input.min.unwrap_or(0)))
            .collect();
        let bound: BTreeSet<&str> = items(&import.input_bindings)
            .iter()
            .map(|binding| binding.target.as_str())
            .collect();
        for (i, binding) in items(&import.input_bindings).iter().enumerate() {
            if !inputs.contains_key(binding.target.as_str()) {
                ctx.refuse(
                    LoadCode::ImportBinding,
                    format!("{at}/input_bindings/{i}/target"),
                    format!("`{id}` has no input `{}`", binding.target),
                );
            }
        }
        for (name, min) in inputs {
            if min > 0 && !bound.contains(name) {
                ctx.refuse(
                    LoadCode::ImportBinding,
                    format!("{at}/input_bindings"),
                    format!("the required input `{name}` of `{id}` is not bound"),
                );
            }
        }
    }
}

/// The module pins of the manifest with their index in `artefacts`.
fn module_pins(module: &DecisionModule) -> impl Iterator<Item = (usize, &ArtefactPin)> {
    items(&module.dependencies.artefacts)
        .iter()
        .enumerate()
        .filter(|(_, pin)| pin.kind == ArtefactKind::Module)
}

/// Whether the loaded module `from` imports `target`, directly or through
/// another loaded module.
fn reaches(ctx: &Ctx<'_>, from: &str, target: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut stack = vec![from.to_owned()];
    while let Some(id) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(loaded) = ctx.loaded.get(&id) else {
            continue;
        };
        for import in items(&loaded.module().imports) {
            if import.module.value == target {
                return true;
            }
            stack.push(import.module.value.clone());
        }
    }
    false
}

/// The transitive import closure: every module reached from the imports,
/// by identifier.
fn closure(ctx: &Ctx<'_>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack: Vec<String> = items(&ctx.module.imports)
        .iter()
        .map(|import| import.module.value.clone())
        .collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(loaded) = ctx.loaded.get(&id) {
            stack.extend(
                items(&loaded.module().imports)
                    .iter()
                    .map(|import| import.module.value.clone()),
            );
        }
    }
    seen
}

/// `L-MANIFEST` for the module pins: the RM release, every module of the
/// closure pinned once, and each digest that of the loaded module.
fn modules_manifest(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let manifest = &module.dependencies;
    if manifest.rm_release != module.rm_release {
        ctx.refuse(
            LoadCode::Manifest,
            "/dependencies/rm_release",
            format!(
                "`{}` differs from the module's `{}`",
                manifest.rm_release, module.rm_release
            ),
        );
    }
    let closure = closure(ctx);
    let direct: BTreeSet<&str> = items(&module.imports)
        .iter()
        .map(|import| import.module.value.as_str())
        .collect();
    let mut pinned = BTreeSet::new();
    for (index, pin) in module_pins(module) {
        let at = format!("/dependencies/artefacts/{index}");
        let id = pin.id.as_str();
        if !pinned.insert(id) {
            ctx.refuse(
                LoadCode::Manifest,
                at.clone(),
                format!("`{id}` is pinned twice"),
            );
        }
        if !closure.contains(id) {
            ctx.refuse(
                LoadCode::Manifest,
                at.clone(),
                format!("`{id}` is in no import of the module"),
            );
        }
        if let (Some(digest), Some(loaded)) = (&pin.digest, ctx.loaded.get(id))
            && !direct.contains(id)
            && !digest_matches(&digest.algorithm, &digest.value, loaded.canonical())
        {
            ctx.refuse(
                LoadCode::Manifest,
                at,
                format!("the loaded `{id}` differs from the pin's digest"),
            );
        }
    }
    for id in closure.iter().filter(|id| !pinned.contains(id.as_str())) {
        ctx.refuse(
            LoadCode::Manifest,
            "/dependencies/artefacts",
            format!("`{id}` of the import closure has no module pin"),
        );
    }
}

/// `L-MANIFEST` for the artefact pins: every archetype, template and work
/// plan the module names is pinned, a template pin's digest is that of the
/// template the CDR serves, and a released module pins only released, and
/// in `published` digested, work plans.
fn artefacts_manifest(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let mut named: Vec<(ArtefactKind, &str, String)> = Vec::new();
    for (index, requirement) in items(&module.data_requirements).iter().enumerate() {
        let at = format!("/data_requirements/{index}");
        named.push((
            ArtefactKind::Archetype,
            &requirement.archetype_id,
            format!("{at}/archetype_id"),
        ));
        if let Some(template) = &requirement.template_id {
            named.push((
                ArtefactKind::OperationalTemplate,
                template,
                format!("{at}/template_id"),
            ));
        }
    }
    for (index, output) in items(&module.outputs).iter().enumerate() {
        if let Some(template) = &output.target_template_id {
            named.push((
                ArtefactKind::OperationalTemplate,
                template,
                format!("/outputs/{index}/target_template_id"),
            ));
        }
    }
    for (index, action) in items(&module.actions).iter().enumerate() {
        if let Some(template) = &action.template_id {
            named.push((
                ArtefactKind::OperationalTemplate,
                template,
                format!("/actions/{index}/template_id"),
            ));
        }
        if let Some(plan) = &action.plan_id
            && action.kind == ActionKind::PlanActivation
        {
            named.push((
                ArtefactKind::WorkPlan,
                plan,
                format!("/actions/{index}/plan_id"),
            ));
        }
    }
    let pins = items(&module.dependencies.artefacts);
    for (kind, id, at) in named {
        if !pins.iter().any(|pin| pin.kind == kind && pin.id == id) {
            ctx.refuse(
                LoadCode::Manifest,
                at,
                format!("`{id}` has no {} pin", kind.as_str()),
            );
        }
    }
    let published = ctx.state == Some(LifecycleState::Published);
    for (index, pin) in pins.iter().enumerate() {
        let at = format!("/dependencies/artefacts/{index}");
        match &pin.kind {
            ArtefactKind::OperationalTemplate => {
                let Some(digest) = &pin.digest else { continue };
                match ctx.context.artefacts.bytes(&pin.id) {
                    Some(bytes) if digest_matches(&digest.algorithm, &digest.value, bytes) => {}
                    Some(_) => ctx.refuse(
                        LoadCode::Manifest,
                        format!("{at}/digest"),
                        format!(
                            "the template `{}` the CDR serves differs from the pin's digest",
                            pin.id
                        ),
                    ),
                    None => ctx.refuse(
                        LoadCode::Manifest,
                        at,
                        format!("the CDR serves no template `{}`", pin.id),
                    ),
                }
            }
            ArtefactKind::WorkPlan => {
                let modified = definition_id(&pin.id).is_ok_and(|parts| {
                    parts.class == DefinitionClass::WorkPlan && !parts.version.is_release()
                });
                if released(ctx) && modified {
                    ctx.refuse(
                        LoadCode::Manifest,
                        format!("{at}/id"),
                        "a released module pins no work plan with a version modifier",
                    );
                }
                if published && pin.digest.is_none() {
                    ctx.refuse(
                        LoadCode::Manifest,
                        at,
                        "a published module digests every work plan pin",
                    );
                }
            }
            ArtefactKind::Archetype | ArtefactKind::Module | ArtefactKind::Other(_) => {}
        }
    }
}
