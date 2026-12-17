// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load checks of the CDS 3.0.0 draft (master13, Load refusals), run over
//! a module the codec has read. Each child module owns the checks of one
//! chapter, and every check records its refusals and lets the others run, so
//! a refused module reports every failing check.

mod data;
mod enums;
pub(crate) mod expr;
pub(crate) mod header;
mod imports;
mod logic;
mod names;
mod outputs;
mod terminology;

use ferrotask_engine::retrieve::compile::CompiledRequirement;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;

use crate::load::LoadContext;
use crate::refusal::{Findings, LoadCode};
use crate::set::ModuleSet;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_tp::id::{ModuleIdParts, module_id};

/// What every check reads: the module, its parsed identifier, its canonical
/// bytes, the deployment's sources and the modules already loaded.
pub(crate) struct Ctx<'a> {
    pub(crate) module: &'a DecisionModule,
    pub(crate) id: Option<ModuleIdParts>,
    pub(crate) state: Option<LifecycleState>,
    pub(crate) canonical: &'a [u8],
    pub(crate) context: &'a LoadContext<'a>,
    pub(crate) loaded: &'a ModuleSet,
    pub(crate) parameters: &'a std::collections::BTreeMap<String, String>,
    findings: Findings,
}

impl<'a> Ctx<'a> {
    /// Starts the checks of one module.
    pub(crate) fn new(
        module: &'a DecisionModule,
        canonical: &'a [u8],
        context: &'a LoadContext<'a>,
        loaded: &'a ModuleSet,
        parameters: &'a std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self {
            module,
            id: module_id(&module.id.value).ok(),
            // NOTE: CDS 3.0.0 draft master03, `Inv_lifecycle_state`: a value outside the five reads as no state, which `L-LIFECYCLE-TEXT` refuses.
            state: module
                .description
                .as_deref()
                .and_then(|description| LifecycleState::named(&description.lifecycle_state)),
            canonical,
            context,
            loaded,
            parameters,
            findings: Findings::default(),
        }
    }

    /// Records a failing check.
    pub(crate) fn refuse(
        &mut self,
        code: LoadCode,
        at: impl Into<String>,
        detail: impl Into<String>,
    ) {
        self.findings.refuse(code, at, detail);
    }

    /// Returns every feature name of the module class with its pointer, in
    /// the order of master03's `Names_unique`: inputs, parameters, data
    /// requirements, definitions, functions, decision tables and outputs.
    pub(crate) fn features(&self) -> Vec<(&'a str, String)> {
        let module = self.module;
        let mut named = Vec::new();
        let lists: [(&str, Vec<&'a str>); 7] = [
            (
                "inputs",
                items(&module.inputs)
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect(),
            ),
            (
                "parameters",
                items(&module.parameters)
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect(),
            ),
            (
                "data_requirements",
                items(&module.data_requirements)
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect(),
            ),
            (
                "definitions",
                items(&module.definitions)
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect(),
            ),
            (
                "functions",
                items(&module.functions)
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect(),
            ),
            (
                "decision_tables",
                items(&module.decision_tables)
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect(),
            ),
            (
                "outputs",
                items(&module.outputs)
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect(),
            ),
        ];
        for (list, names) in lists {
            for (index, name) in names.into_iter().enumerate() {
                named.push((name, format!("/{list}/{index}/name")));
            }
        }
        named
    }

    /// Ends the checks with their findings.
    pub(crate) fn into_findings(self) -> Findings {
        self.findings
    }
}

/// Returns the items of an optional list, none when it is absent.
#[expect(
    clippy::ref_option,
    reason = "every list of the generated model is an `Option<Vec<T>>` field, read in place"
)]
pub(crate) fn items<T>(list: &Option<Vec<T>>) -> &[T] {
    list.as_deref().unwrap_or_default()
}

/// Runs every load check of the module, returning the typed expressions and
/// the compiled data requirements the loaded module keeps.
pub(crate) fn run(ctx: &mut Ctx<'_>) -> (expr::Expressions, Vec<CompiledRequirement>) {
    enums::check(ctx);
    header::check(ctx);
    names::check(ctx);
    kind(ctx);
    imports::check(ctx);
    terminology::check(ctx);
    let requirements = data::check(ctx);
    logic::check(ctx);
    outputs::check(ctx);
    (expr::check(ctx), requirements)
}

/// `L-KIND`: the shape invariants of master03, `DECISION_MODULE`.
fn kind(ctx: &mut Ctx<'_>) {
    use openehr_cds::draft::cds_3_0::module::module_kind::ModuleKind;
    let module = ctx.module;
    let outputs = !items(&module.outputs).is_empty();
    let emitting = !items(&module.actions).is_empty() || !items(&module.cards).is_empty();
    let rules = !items(&module.rule_sets).is_empty();
    let public = items(&module.definitions)
        .iter()
        .any(|definition| definition.public == Some(true))
        || items(&module.functions)
            .iter()
            .any(|function| function.public == Some(true));
    let broken = match &module.kind {
        ModuleKind::Library => (outputs || emitting || rules)
            .then_some("a library has no outputs, actions, cards or rule sets")
            .or((!public).then_some("a library has a public definition or function")),
        ModuleKind::Calculator => (!outputs || emitting || rules)
            .then_some("a calculator has an output and no actions, cards or rule sets"),
        ModuleKind::Decision => (!rules).then_some("a decision module has a rule set"),
        ModuleKind::Other(_) => None,
    };
    if let Some(detail) = broken {
        ctx.refuse(LoadCode::Kind, "/kind", detail);
    }
}
