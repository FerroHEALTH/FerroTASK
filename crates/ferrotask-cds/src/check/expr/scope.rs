// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The module class's scope (CDS 3.0.0 draft, master04, The type
//! environment): its features, the records of its data requirements and
//! tables, and the public features of each import.

use ferrotask_engine::expression::scope::Scope;
use ferrotask_engine::expression::types::parse_type;
use openehr_cds::draft::cds_3_0::data::cardinality_kind::CardinalityKind;
use openehr_cds::draft::cds_3_0::logic::aggregation_kind::AggregationKind;
use openehr_cds::draft::cds_3_0::logic::hit_policy::HitPolicy;
use openehr_cds::draft::cds_3_0::logic::visibility::Visibility;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_lang::v1_1::el::types::ElType;

use crate::check::items;

/// The declared type of a feature, or `None` when its type name does not
/// read (which the check of its own declaration reports).
pub(super) fn declared(text: &str) -> Option<ElType> {
    parse_type(text).ok()
}

/// Builds the module class's scope: its features, the records of its data
/// requirements and tables, and a qualifier per import holding the public
/// features of the imported module.
pub(crate) fn module_scope(
    module: &DecisionModule,
    imports: &dyn Fn(&str) -> Option<Scope>,
) -> Scope {
    let mut scope = Scope::default();
    for input in items(&module.inputs) {
        if let Some(t) = declared(&input.r#type) {
            scope.variable(&input.name, t);
        }
    }
    for parameter in items(&module.parameters) {
        if let Some(t) = declared(&parameter.r#type) {
            scope.variable(&parameter.name, t);
        }
    }
    for requirement in items(&module.data_requirements) {
        let fields = requirement
            .elements
            .iter()
            .map(|element| (element.name.clone(), ElType::Model(element.rm_type.clone())))
            .collect();
        let row = scope.record(&requirement.name, fields);
        let t = match requirement.cardinality {
            CardinalityKind::Many => ElType::List(Box::new(row)),
            _ => row,
        };
        scope.variable(&requirement.name, t);
    }
    for definition in items(&module.definitions) {
        if let Some(t) = declared(&definition.r#type) {
            scope.variable(&definition.name, t);
        }
    }
    functions(&mut scope, module, |_| true);
    for table in items(&module.decision_tables) {
        let fields = table
            .outputs
            .iter()
            .filter_map(|output| {
                let item = declared(&output.r#type)?;
                let t = match (&table.hit_policy, &table.aggregation) {
                    (HitPolicy::Collect, None) => ElType::List(Box::new(item)),
                    (HitPolicy::Collect, Some(AggregationKind::Count)) => ElType::Integer,
                    _ => item,
                };
                Some((output.name.clone(), t))
            })
            .collect();
        let record = scope.record(&format!("{}#outputs", table.name), fields);
        scope.variable(&table.name, record);
    }
    for output in items(&module.outputs) {
        if let Some(t) = declared(&output.r#type) {
            scope.variable(&output.name, t);
        }
    }
    for import in items(&module.imports) {
        if let Some(imported) = imports(&import.module.value) {
            scope.qualifier(&import.alias, imported);
        }
    }
    scope
}

/// Adds the functions of `module` that `keep` admits.
fn functions(scope: &mut Scope, module: &DecisionModule, keep: impl Fn(&Visibility) -> bool) {
    for function in items(&module.functions)
        .iter()
        .filter(|f| keep(&f.visibility))
    {
        let parameters: Option<Vec<ElType>> = items(&function.parameters)
            .iter()
            .map(|p| declared(&p.r#type))
            .collect();
        if let (Some(parameters), Some(result)) = (parameters, declared(&function.result_type)) {
            scope.function(&function.name, parameters, result);
        }
    }
}

/// The scope an importer sees of `module`: its public definitions and
/// functions only (master03, Imports and visibility).
pub(crate) fn public_scope(module: &DecisionModule) -> Scope {
    let mut scope = Scope::default();
    for definition in items(&module.definitions)
        .iter()
        .filter(|d| d.visibility == Visibility::Public)
    {
        if let Some(t) = declared(&definition.r#type) {
            scope.variable(&definition.name, t);
        }
    }
    functions(&mut scope, module, |visibility| {
        *visibility == Visibility::Public
    });
    scope
}
