// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Names (CDS 3.0.0 draft, master03, The module model; masterA, Names):
//! `L-NAME-GRAMMAR` for every name, alias and term code, and
//! `L-NAME-DUPLICATE` wherever a name must be unique.

use std::collections::BTreeMap;

use ferrotask_engine::expression::scope::is_context_feature;

use crate::check::{Ctx, items};
use crate::refusal::LoadCode;
use ferrotask_tp::id::is_name;

/// Names masterA reserves beside the features of `DECISION_CONTEXT`.
const RESERVED: [&str; 2] = ["anchor_time", "not_available"];

/// Runs the name checks.
pub(crate) fn check(ctx: &mut Ctx<'_>) {
    grammar(ctx);
    features(ctx);
    lists(ctx);
}

/// Every name of the module, with its pointer, and whether it is a term code
/// (which may be `not_available`).
fn all_names(ctx: &Ctx<'_>) -> Vec<(String, String, bool)> {
    let module = ctx.module;
    let mut names = Vec::new();
    let mut push = |at: String, name: &str| names.push((at, name.to_owned(), false));
    for (feature, at) in ctx.features() {
        push(at, feature);
    }
    for (index, import) in items(&module.imports).iter().enumerate() {
        push(format!("/imports/{index}/alias"), &import.alias);
    }
    for (index, requirement) in items(&module.data_requirements).iter().enumerate() {
        for (element_index, element) in requirement.elements.iter().enumerate() {
            push(
                format!("/data_requirements/{index}/elements/{element_index}/name"),
                &element.name,
            );
        }
    }
    for (index, function) in items(&module.functions).iter().enumerate() {
        for (parameter_index, parameter) in items(&function.parameters).iter().enumerate() {
            push(
                format!("/functions/{index}/parameters/{parameter_index}/name"),
                &parameter.name,
            );
        }
    }
    for (index, table) in items(&module.decision_tables).iter().enumerate() {
        for (input_index, input) in table.inputs.iter().enumerate() {
            push(
                format!("/decision_tables/{index}/inputs/{input_index}/name"),
                &input.name,
            );
        }
        for (output_index, output) in table.outputs.iter().enumerate() {
            push(
                format!("/decision_tables/{index}/outputs/{output_index}/name"),
                &output.name,
            );
        }
        for (row_index, row) in table.rows.iter().enumerate() {
            push(
                format!("/decision_tables/{index}/rows/{row_index}/name"),
                &row.name,
            );
        }
    }
    for (index, set) in items(&module.rule_sets).iter().enumerate() {
        push(format!("/rule_sets/{index}/name"), &set.name);
        for (rule_index, rule) in set.rules.iter().enumerate() {
            push(
                format!("/rule_sets/{index}/rules/{rule_index}/name"),
                &rule.name,
            );
        }
    }
    for (index, action) in items(&module.actions).iter().enumerate() {
        push(format!("/actions/{index}/name"), &action.name);
    }
    for (index, card) in items(&module.cards).iter().enumerate() {
        push(format!("/cards/{index}/name"), &card.name);
        for (suggestion_index, suggestion) in items(&card.suggestions).iter().enumerate() {
            push(
                format!("/cards/{index}/suggestions/{suggestion_index}/name"),
                &suggestion.name,
            );
        }
    }
    for (index, evidence) in items(&module.evidence).iter().enumerate() {
        push(format!("/evidence/{index}/name"), &evidence.name);
    }
    let terminology = &module.terminology;
    for (index, system) in items(&terminology.code_systems).iter().enumerate() {
        push(
            format!("/terminology/code_systems/{index}/name"),
            &system.name,
        );
    }
    for (index, set) in items(&terminology.value_sets).iter().enumerate() {
        push(format!("/terminology/value_sets/{index}/name"), &set.name);
    }
    for (index, code) in items(&terminology.codes).iter().enumerate() {
        push(format!("/terminology/codes/{index}/name"), &code.name);
    }
    for (set_index, set) in terminology.term_definitions.iter().enumerate() {
        for (index, term) in set.terms.iter().enumerate() {
            names.push((
                format!("/terminology/term_definitions/{set_index}/terms/{index}/code"),
                term.code.clone(),
                true,
            ));
        }
    }
    names
}

/// `L-NAME-GRAMMAR`: the `name` rule, and no reserved name.
fn grammar(ctx: &mut Ctx<'_>) {
    for (at, name, is_term) in all_names(ctx) {
        if !is_name(&name) {
            ctx.refuse(
                LoadCode::NameGrammar,
                at,
                format!("`{name}` does not match the name rule"),
            );
        } else if (RESERVED.contains(&name.as_str()) && !(is_term && name == "not_available"))
            || (!is_term && is_context_feature(&name))
        {
            ctx.refuse(
                LoadCode::NameGrammar,
                at,
                format!("`{name}` is a reserved name"),
            );
        }
    }
}

/// `L-NAME-DUPLICATE` across the features of the module class and the
/// aliases of its imports (`Names_unique`, `Alias_unique`).
fn features(ctx: &mut Ctx<'_>) {
    let mut named = ctx.features();
    for (index, import) in items(&ctx.module.imports).iter().enumerate() {
        named.push((import.alias.as_str(), format!("/imports/{index}/alias")));
    }
    duplicates(ctx, named);
}

/// `L-NAME-DUPLICATE` within the lists whose class invariants ask for unique
/// names: function parameters, table inputs and outputs, actions and cards
/// together, suggestions, evidence, the references of the terminology, the
/// term codes of a term set and the languages of the term sets.
fn lists(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let mut groups: Vec<Vec<(&str, String)>> = Vec::new();
    for (index, function) in items(&module.functions).iter().enumerate() {
        groups.push(
            items(&function.parameters)
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    (
                        p.name.as_str(),
                        format!("/functions/{index}/parameters/{i}/name"),
                    )
                })
                .collect(),
        );
    }
    for (index, table) in items(&module.decision_tables).iter().enumerate() {
        groups.push(
            table
                .inputs
                .iter()
                .enumerate()
                .map(|(i, input)| {
                    (
                        input.name.as_str(),
                        format!("/decision_tables/{index}/inputs/{i}/name"),
                    )
                })
                .chain(table.outputs.iter().enumerate().map(|(i, output)| {
                    (
                        output.name.as_str(),
                        format!("/decision_tables/{index}/outputs/{i}/name"),
                    )
                }))
                .collect(),
        );
    }
    groups.push(
        items(&module.actions)
            .iter()
            .enumerate()
            .map(|(i, action)| (action.name.as_str(), format!("/actions/{i}/name")))
            .chain(
                items(&module.cards)
                    .iter()
                    .enumerate()
                    .map(|(i, card)| (card.name.as_str(), format!("/cards/{i}/name"))),
            )
            .collect(),
    );
    for (index, card) in items(&module.cards).iter().enumerate() {
        groups.push(
            items(&card.suggestions)
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    (
                        s.name.as_str(),
                        format!("/cards/{index}/suggestions/{i}/name"),
                    )
                })
                .collect(),
        );
    }
    groups.push(
        items(&module.evidence)
            .iter()
            .enumerate()
            .map(|(i, evidence)| (evidence.name.as_str(), format!("/evidence/{i}/name")))
            .collect(),
    );
    terminology_groups(module, &mut groups);
    for group in groups {
        duplicates(ctx, group);
    }
}

/// Refuses each name of `named` that an earlier one already took.
fn duplicates(ctx: &mut Ctx<'_>, named: Vec<(&str, String)>) {
    let mut seen: BTreeMap<&str, String> = BTreeMap::new();
    for (name, at) in named {
        if let Some(first) = seen.get(name) {
            ctx.refuse(
                LoadCode::NameDuplicate,
                at,
                format!("`{name}` is also the name at {first}"),
            );
        } else {
            seen.insert(name, at);
        }
    }
}

/// The terminology's name groups: its references together, its term set
/// languages, and the codes of each term set.
fn terminology_groups<'a>(
    module: &'a openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule,
    groups: &mut Vec<Vec<(&'a str, String)>>,
) {
    let terminology = &module.terminology;
    groups.push(
        items(&terminology.code_systems)
            .iter()
            .enumerate()
            .map(|(i, r)| {
                (
                    r.name.as_str(),
                    format!("/terminology/code_systems/{i}/name"),
                )
            })
            .chain(
                items(&terminology.value_sets)
                    .iter()
                    .enumerate()
                    .map(|(i, r)| (r.name.as_str(), format!("/terminology/value_sets/{i}/name"))),
            )
            .chain(
                items(&terminology.codes)
                    .iter()
                    .enumerate()
                    .map(|(i, r)| (r.name.as_str(), format!("/terminology/codes/{i}/name"))),
            )
            .collect(),
    );
    groups.push(
        terminology
            .term_definitions
            .iter()
            .enumerate()
            .map(|(i, set)| {
                (
                    set.language.as_str(),
                    format!("/terminology/term_definitions/{i}/language"),
                )
            })
            .collect(),
    );
    for (set_index, set) in terminology.term_definitions.iter().enumerate() {
        groups.push(
            set.terms
                .iter()
                .enumerate()
                .map(|(i, term)| {
                    (
                        term.code.as_str(),
                        format!("/terminology/term_definitions/{set_index}/terms/{i}/code"),
                    )
                })
                .collect(),
        );
    }
}
