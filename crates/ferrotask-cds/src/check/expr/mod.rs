// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The module's expressions (CDS 3.0.0 draft, master04): every expression
//! parsed and typed in the module class's scope through
//! `ferrotask_engine::expression`, with `L-EXPR-PARSE`, `L-EXPR-PROFILE`,
//! `L-EXPR-NAME`, `L-EXPR-TYPE`, `L-EXPR-TEMPORAL`, `L-EXPR-QUANTITY` and
//! `L-EXPR-INTERVAL` mapped from its errors; `L-EXPR-CYCLE` over the
//! definition and call graph; `L-IMPORT-VISIBILITY`, the types of
//! `L-IMPORT-BINDING`, `L-PARAM`, the value set and code names of
//! `L-TERM-REF`, the output entries of `L-TABLE-SHAPE`, the dynamic values
//! of `L-ACTION`; and the typed table checks.

mod scope;
pub(crate) mod values;

use crate::check::expr::scope::{declared, module_scope, public_scope};
use crate::check::expr::values::{actions, parameters};

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::expression::check as check_expression;
use ferrotask_engine::expression::scope::Scope;
use ferrotask_engine::expression::types::parse_type;
use ferrotask_engine::expression::{Checked, ExpressionError, ExpressionErrorKind};
use openehr_cds::draft::cds_3_0::logic::visibility::Visibility;
use openehr_lang::v1_1::el::ast::{Expr, ExprKind};
use openehr_lang::v1_1::el::types::ElType;

use crate::check::{Ctx, items, logic};
use crate::refusal::LoadCode;

/// Every typed expression of a loaded module, by the JSON pointer of the
/// member that holds its text, so an evaluation reads each tree as checked
/// at load and parses nothing.
#[derive(Debug, Default)]
pub struct Expressions {
    checked: BTreeMap<String, Checked>,
}

impl Expressions {
    /// Returns the checked expression of the member at `pointer`, such as
    /// `/definitions/0/expression`.
    #[must_use]
    pub fn get(&self, pointer: &str) -> Option<&Checked> {
        self.checked.get(pointer)
    }

    /// Returns every checked expression with its pointer.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Checked)> {
        self.checked
            .iter()
            .map(|(pointer, checked)| (pointer.as_str(), checked))
    }
}

/// One expression site: where its text is, the scope it reads and what it
/// must give.
pub(super) struct Site<'a> {
    at: String,
    source: &'a str,
    expect: Expect,
    /// The code a type mismatch is refused with.
    mismatch: LoadCode,
}

pub(super) enum Expect {
    Boolean,
    Type(ElType),
    Any,
}

/// The state of the expression pass.
pub(super) struct Pass<'s> {
    scope: &'s Scope,
    checked: BTreeMap<String, Checked>,
}

impl Pass<'_> {
    /// Checks one site in `scope`, recording its refusal or keeping its tree.
    pub(super) fn site(
        &mut self,
        ctx: &mut Ctx<'_>,
        site: Site<'_>,
        scope: &Scope,
    ) -> Option<ElType> {
        let result = match &site.expect {
            Expect::Boolean => check_expression(site.source, scope, &ElType::Boolean),
            Expect::Type(t) => check_expression(site.source, scope, t),
            Expect::Any => check_expression(site.source, scope, &ElType::Any),
        };
        match result {
            Ok(checked) => {
                let t = checked.ty().clone();
                self.checked.insert(site.at, checked);
                Some(t)
            }
            Err(error) => {
                refuse(ctx, &site.at, &error, site.mismatch);
                None
            }
        }
    }
}

/// Maps an expression error onto its load code.
pub(super) fn refuse(ctx: &mut Ctx<'_>, at: &str, error: &ExpressionError, mismatch: LoadCode) {
    let code = match &error.kind {
        ExpressionErrorKind::Parse(_) => LoadCode::ExprParse,
        ExpressionErrorKind::Profile { .. } => LoadCode::ExprProfile,
        ExpressionErrorKind::Name {
            qualifier: Some(alias),
            name,
        } if private_import(ctx, alias, name) => LoadCode::ImportVisibility,
        ExpressionErrorKind::Name { .. } => LoadCode::ExprName,
        ExpressionErrorKind::Type(_) | ExpressionErrorKind::Declared { .. } => mismatch,
        ExpressionErrorKind::Temporal { .. } => LoadCode::ExprTemporal,
        ExpressionErrorKind::Quantity => LoadCode::ExprQuantity,
        ExpressionErrorKind::Interval { .. } => LoadCode::ExprInterval,
        ExpressionErrorKind::Shadow { .. } => LoadCode::NameDuplicate,
    };
    ctx.refuse(code, at, error.to_string());
}

/// Whether `name` is a feature of the module the alias imports that is not
/// public to an importer.
fn private_import(ctx: &Ctx<'_>, alias: &str, name: &str) -> bool {
    let Some(import) = items(&ctx.module.imports)
        .iter()
        .find(|import| import.alias == alias)
    else {
        return false;
    };
    let Some(imported) = ctx.loaded.get(&import.module.value) else {
        return false;
    };
    let module = imported.module();
    let public = items(&module.definitions)
        .iter()
        .any(|d| d.name == name && d.visibility == Visibility::Public)
        || items(&module.functions)
            .iter()
            .any(|f| f.name == name && f.visibility == Visibility::Public);
    !public
}

/// Runs the expression checks and returns the typed trees.
pub(crate) fn check(ctx: &mut Ctx<'_>) -> Expressions {
    let module = ctx.module;
    let loaded = ctx.loaded;
    let imports = |id: &str| {
        loaded
            .get(id)
            .map(|imported| public_scope(imported.module()))
    };
    let scope = module_scope(module, &imports);
    let mut pass = Pass {
        scope: &scope,
        checked: BTreeMap::new(),
    };
    declarations(ctx);
    sites(ctx, &mut pass);
    tables(ctx, &mut pass);
    bindings(ctx, &mut pass);
    parameters(ctx);
    actions(ctx, &mut pass);
    terminology_names(ctx, &pass);
    cycles(ctx, &pass);
    Expressions {
        checked: pass.checked,
    }
}

/// `L-EXPR-TYPE` for a declared type name that names no type.
fn declarations(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let mut named: Vec<(String, &str)> = Vec::new();
    for (i, x) in items(&module.inputs).iter().enumerate() {
        named.push((format!("/inputs/{i}/type"), &x.r#type));
    }
    for (i, x) in items(&module.parameters).iter().enumerate() {
        named.push((format!("/parameters/{i}/type"), &x.r#type));
    }
    for (i, x) in items(&module.definitions).iter().enumerate() {
        named.push((format!("/definitions/{i}/type"), &x.r#type));
    }
    for (i, x) in items(&module.functions).iter().enumerate() {
        named.push((format!("/functions/{i}/result_type"), &x.result_type));
        for (j, p) in items(&x.parameters).iter().enumerate() {
            named.push((format!("/functions/{i}/parameters/{j}/type"), &p.r#type));
        }
    }
    for (i, x) in items(&module.outputs).iter().enumerate() {
        named.push((format!("/outputs/{i}/type"), &x.r#type));
    }
    for (i, table) in items(&module.decision_tables).iter().enumerate() {
        for (j, output) in table.outputs.iter().enumerate() {
            named.push((
                format!("/decision_tables/{i}/outputs/{j}/type"),
                &output.r#type,
            ));
        }
    }
    for (at, text) in named {
        if let Err(error) = parse_type(text) {
            ctx.refuse(
                LoadCode::ExprType,
                at,
                format!("`{text}` names no type: {error}"),
            );
        }
    }
}

/// The applicability conditions, definitions, functions, selections, rule
/// conditions and outputs.
fn sites(ctx: &mut Ctx<'_>, pass: &mut Pass<'_>) {
    let module = ctx.module;
    let scope = pass.scope;
    for (i, condition) in items(&module.applicability).iter().enumerate() {
        let site = Site {
            at: format!("/applicability/{i}"),
            source: condition,
            expect: Expect::Boolean,
            mismatch: LoadCode::ExprType,
        };
        pass.site(ctx, site, scope);
    }
    for (i, definition) in items(&module.definitions).iter().enumerate() {
        let Some(t) = declared(&definition.r#type) else {
            continue;
        };
        let site = Site {
            at: format!("/definitions/{i}/expression"),
            source: &definition.expression,
            expect: Expect::Type(t),
            mismatch: LoadCode::ExprType,
        };
        pass.site(ctx, site, scope);
    }
    for (i, function) in items(&module.functions).iter().enumerate() {
        let Some(t) = declared(&function.result_type) else {
            continue;
        };
        let mut inner = scope.clone();
        for parameter in items(&function.parameters) {
            if let Some(pt) = declared(&parameter.r#type) {
                inner.variable(&parameter.name, pt);
            }
        }
        let site = Site {
            at: format!("/functions/{i}/body"),
            source: &function.body,
            expect: Expect::Type(t),
            mismatch: LoadCode::ExprType,
        };
        pass.site(ctx, site, &inner);
    }
    for (i, requirement) in items(&module.data_requirements).iter().enumerate() {
        let mut inner = scope.clone();
        for element in &requirement.elements {
            inner.variable(&element.name, ElType::Model(element.rm_type.clone()));
        }
        for (j, selection) in items(&requirement.selection).iter().enumerate() {
            let site = Site {
                at: format!("/data_requirements/{i}/selection/{j}"),
                source: selection,
                expect: Expect::Boolean,
                mismatch: LoadCode::ExprType,
            };
            pass.site(ctx, site, &inner);
        }
    }
    for (i, set) in items(&module.rule_sets).iter().enumerate() {
        for (j, rule) in set.rules.iter().enumerate() {
            let site = Site {
                at: format!("/rule_sets/{i}/rules/{j}/condition"),
                source: &rule.condition,
                expect: Expect::Boolean,
                mismatch: LoadCode::ExprType,
            };
            pass.site(ctx, site, scope);
        }
    }
    for (i, output) in items(&module.outputs).iter().enumerate() {
        let Some(t) = declared(&output.r#type) else {
            continue;
        };
        let site = Site {
            at: format!("/outputs/{i}/expression"),
            source: &output.expression,
            expect: Expect::Type(t),
            mismatch: LoadCode::ExprType,
        };
        pass.site(ctx, site, scope);
    }
}

/// Each table's inputs, typed for its cells, and its output entries, which
/// must be of the output's type (`L-TABLE-SHAPE`).
fn tables(ctx: &mut Ctx<'_>, pass: &mut Pass<'_>) {
    let module = ctx.module;
    let scope = pass.scope;
    for (i, table) in items(&module.decision_tables).iter().enumerate() {
        let inputs: Vec<Option<ElType>> = table
            .inputs
            .iter()
            .enumerate()
            .map(|(j, input)| {
                let site = Site {
                    at: format!("/decision_tables/{i}/inputs/{j}/expression"),
                    source: &input.expression,
                    expect: Expect::Any,
                    mismatch: LoadCode::ExprType,
                };
                pass.site(ctx, site, scope)
            })
            .collect();
        for (r, row) in table.rows.iter().enumerate() {
            for (o, entry) in row.output_entries.iter().enumerate() {
                let Some(t) = table
                    .outputs
                    .get(o)
                    .and_then(|output| declared(&output.r#type))
                else {
                    continue;
                };
                let site = Site {
                    at: format!("/decision_tables/{i}/rows/{r}/output_entries/{o}"),
                    source: entry,
                    expect: Expect::Type(t),
                    mismatch: LoadCode::TableShape,
                };
                pass.site(ctx, site, scope);
            }
        }
        logic::analyse(ctx, i, table, &inputs);
    }
}

/// The types of the import bindings (`L-IMPORT-BINDING`).
fn bindings(ctx: &mut Ctx<'_>, pass: &mut Pass<'_>) {
    let module = ctx.module;
    let scope = pass.scope;
    for (i, import) in items(&module.imports).iter().enumerate() {
        let Some(imported) = ctx.loaded.get(&import.module.value) else {
            continue;
        };
        let imported = imported.clone();
        for (j, binding) in items(&import.input_bindings).iter().enumerate() {
            let Some(input) = items(&imported.module().inputs)
                .iter()
                .find(|input| input.name == binding.input)
            else {
                continue;
            };
            let Some(t) = declared(&input.r#type) else {
                continue;
            };
            let site = Site {
                at: format!("/imports/{i}/input_bindings/{j}/expression"),
                source: &binding.expression,
                expect: Expect::Type(t),
                mismatch: LoadCode::ImportBinding,
            };
            pass.site(ctx, site, scope);
        }
    }
}

/// The expression part of `L-TERM-REF`: each `#name` names a code reference
/// and each value set name passed to `in_value_set` a value set reference.
fn terminology_names(ctx: &mut Ctx<'_>, pass: &Pass<'_>) {
    let terminology = &ctx.module.terminology;
    let codes: BTreeSet<&str> = items(&terminology.codes)
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    let sets: BTreeSet<&str> = items(&terminology.value_sets)
        .iter()
        .map(|v| v.name.as_str())
        .collect();
    let mut found = Vec::new();
    for (at, checked) in &pass.checked {
        walk(checked.tree(), &mut |expr| match &expr.kind {
            ExprKind::Literal(openehr_lang::v1_1::el::ElLiteral::TermCode(code)) => {
                let name = code.trim_start_matches('#');
                if !codes.contains(name) {
                    found.push((at.clone(), format!("`{code}` names no code reference")));
                }
            }
            ExprKind::Feature {
                scoper: None,
                name,
                args: Some(args),
            } if name == "in_value_set" => {
                if let Some(ExprKind::Literal(openehr_lang::v1_1::el::ElLiteral::String(set))) =
                    args.get(1).map(|a| &a.kind)
                    && !sets.contains(set.as_str())
                {
                    found.push((at.clone(), format!("`{set}` names no value set reference")));
                }
            }
            _ => {}
        });
    }
    for (at, detail) in found {
        ctx.refuse(LoadCode::TermRef, at, detail);
    }
}

/// Visits every node of a tree.
fn walk(expr: &Expr, visit: &mut dyn FnMut(&Expr)) {
    visit(expr);
    let mut children: Vec<&Expr> = Vec::new();
    match &expr.kind {
        ExprKind::Feature { scoper, args, .. } => {
            children.extend(scoper.as_deref());
            children.extend(args.iter().flatten());
        }
        ExprKind::Binary { left, right, .. } => children.extend([&**left, &**right]),
        ExprKind::Unary { operand, .. } | ExprKind::Attached(operand) => children.push(operand),
        ExprKind::Quantified {
            collection,
            condition,
            ..
        } => children.extend([&**collection, &**condition]),
        ExprKind::Tuple(items) => children.extend(items),
        ExprKind::Conditional {
            condition,
            then,
            otherwise,
        } => children.extend([&**condition, &**then, &**otherwise]),
        ExprKind::Matches { subject, .. } => children.push(subject),
        ExprKind::ConditionTable {
            branches,
            otherwise,
        } => {
            children.extend(branches.iter().flat_map(|(c, r)| [c, r]));
            children.extend(otherwise.as_deref());
        }
        ExprKind::CaseTable {
            subject,
            branches,
            otherwise,
        } => {
            children.push(subject);
            children.extend(branches.iter().map(|(_, r)| r));
            children.extend(otherwise.as_deref());
        }
        _ => {}
    }
    for child in children {
        walk(child, visit);
    }
}

/// `L-EXPR-CYCLE`: the graph of definitions and functions by the module
/// features each reads is acyclic (master04, Definitions and functions).
fn cycles(ctx: &mut Ctx<'_>, pass: &Pass<'_>) {
    let module = ctx.module;
    let mut nodes: BTreeMap<&str, (String, BTreeSet<String>)> = BTreeMap::new();
    for (i, definition) in items(&module.definitions).iter().enumerate() {
        let at = format!("/definitions/{i}/expression");
        let reads = pass
            .checked
            .get(&at)
            .map(|c| c.features().clone())
            .unwrap_or_default();
        nodes.insert(&definition.name, (at, reads));
    }
    for (i, function) in items(&module.functions).iter().enumerate() {
        let at = format!("/functions/{i}/body");
        let reads = pass
            .checked
            .get(&at)
            .map(|c| c.features().clone())
            .unwrap_or_default();
        nodes.insert(&function.name, (at, reads));
    }
    let mut reported = BTreeSet::new();
    for start in nodes.keys() {
        let mut stack: Vec<&str> = nodes
            .get(start)
            .map(|(_, reads)| reads.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let mut seen = BTreeSet::new();
        while let Some(name) = stack.pop() {
            if name == *start {
                if reported.insert(*start)
                    && let Some((at, _)) = nodes.get(start)
                {
                    ctx.refuse(
                        LoadCode::ExprCycle,
                        at.clone(),
                        format!("`{start}` reaches itself"),
                    );
                }
                break;
            }
            if seen.insert(name)
                && let Some((_, reads)) = nodes.get(name)
            {
                stack.extend(reads.iter().map(String::as_str));
            }
        }
    }
}
