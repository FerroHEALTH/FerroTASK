// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Term texts and terminology references (CDS 3.0.0 draft, master07):
//! `L-TERM-TEXT`, the code system part of `L-TERM-REF`, `L-TERM-VERSION` and
//! `L-TERM-IDS`. The `#name` and value set parts of `L-TERM-REF` are read
//! from expressions and checked there.

use std::collections::{BTreeMap, BTreeSet};

use crate::check::{Ctx, items};
use crate::refusal::LoadCode;

/// Runs the terminology checks.
pub(crate) fn check(ctx: &mut Ctx<'_>) {
    texts(ctx);
    references(ctx);
}

/// Every term code the module uses, with the pointer of its use: the feature
/// names, the names a person reads (elements, table inputs, outputs and
/// rows, rule sets, rules, actions, cards and terminology references) and
/// the term-coded texts of the intended use, cards and evidence (master07,
/// Term texts: "A feature's term code is its own name").
pub(crate) fn used_term_codes<'a>(ctx: &Ctx<'a>) -> Vec<(&'a str, String)> {
    let module = ctx.module;
    let mut used = ctx.features();
    if let Some(population) = &module.population {
        used.push((population.as_str(), "/population".to_owned()));
    }
    for (index, user) in items(&module.intended_users).iter().enumerate() {
        used.push((user.as_str(), format!("/intended_users/{index}")));
    }
    for (index, requirement) in items(&module.data_requirements).iter().enumerate() {
        for (i, element) in requirement.elements.iter().enumerate() {
            used.push((
                element.name.as_str(),
                format!("/data_requirements/{index}/elements/{i}/name"),
            ));
        }
    }
    for (index, table) in items(&module.decision_tables).iter().enumerate() {
        for (i, input) in table.inputs.iter().enumerate() {
            used.push((
                input.name.as_str(),
                format!("/decision_tables/{index}/inputs/{i}/name"),
            ));
        }
        for (i, output) in table.outputs.iter().enumerate() {
            used.push((
                output.name.as_str(),
                format!("/decision_tables/{index}/outputs/{i}/name"),
            ));
        }
        for (i, row) in table.rows.iter().enumerate() {
            used.push((
                row.name.as_str(),
                format!("/decision_tables/{index}/rows/{i}/name"),
            ));
        }
    }
    for (index, set) in items(&module.rule_sets).iter().enumerate() {
        used.push((set.name.as_str(), format!("/rule_sets/{index}/name")));
        for (i, rule) in set.rules.iter().enumerate() {
            used.push((
                rule.name.as_str(),
                format!("/rule_sets/{index}/rules/{i}/name"),
            ));
        }
    }
    for (index, action) in items(&module.actions).iter().enumerate() {
        used.push((action.name.as_str(), format!("/actions/{index}/name")));
    }
    for (index, card) in items(&module.cards).iter().enumerate() {
        let at = format!("/cards/{index}");
        used.push((card.name.as_str(), format!("{at}/name")));
        used.push((card.summary.as_str(), format!("{at}/summary")));
        if let Some(detail) = &card.detail {
            used.push((detail.as_str(), format!("{at}/detail")));
        }
        used.push((card.source_label.as_str(), format!("{at}/source_label")));
        for (i, suggestion) in items(&card.suggestions).iter().enumerate() {
            used.push((
                suggestion.label.as_str(),
                format!("{at}/suggestions/{i}/label"),
            ));
        }
        for (i, link) in items(&card.links).iter().enumerate() {
            used.push((link.label.as_str(), format!("{at}/links/{i}/label")));
        }
    }
    for (index, evidence) in items(&module.evidence).iter().enumerate() {
        used.push((
            evidence.citation.as_str(),
            format!("/evidence/{index}/citation"),
        ));
    }
    let terminology = &module.terminology;
    for (index, system) in items(&terminology.code_systems).iter().enumerate() {
        used.push((
            system.name.as_str(),
            format!("/terminology/code_systems/{index}/name"),
        ));
    }
    for (index, set) in items(&terminology.value_sets).iter().enumerate() {
        used.push((
            set.name.as_str(),
            format!("/terminology/value_sets/{index}/name"),
        ));
    }
    for (index, code) in items(&terminology.codes).iter().enumerate() {
        used.push((
            code.name.as_str(),
            format!("/terminology/codes/{index}/name"),
        ));
    }
    used
}

/// `L-TERM-TEXT`: a text for every used term code in the original language
/// and in every language the translations claim.
fn texts(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let mut languages = vec![module.original_language.code_string.clone()];
    languages.extend(
        module
            .translations
            .iter()
            .flat_map(|translations| translations.keys().cloned()),
    );
    let sets: BTreeMap<&str, BTreeSet<&str>> = module
        .terminology
        .term_definitions
        .iter()
        .map(|set| {
            (
                set.language.as_str(),
                set.terms.iter().map(|term| term.code.as_str()).collect(),
            )
        })
        .collect();
    let used = used_term_codes(ctx);
    for language in &languages {
        let Some(codes) = sets.get(language.as_str()) else {
            ctx.refuse(
                LoadCode::TermText,
                "/terminology/term_definitions",
                format!("no term set for the language `{language}` the module claims"),
            );
            continue;
        };
        for (code, at) in &used {
            if !codes.contains(code) {
                ctx.refuse(
                    LoadCode::TermText,
                    at.clone(),
                    format!("`{code}` has no text in `{language}`"),
                );
            }
        }
    }
}

/// The code system part of `L-TERM-REF`, `L-TERM-VERSION` and `L-TERM-IDS`.
fn references(ctx: &mut Ctx<'_>) {
    let terminology = &ctx.module.terminology;
    let systems: BTreeMap<&str, bool> = items(&terminology.code_systems)
        .iter()
        .map(|system| (system.name.as_str(), !items(&system.openehr_ids).is_empty()))
        .collect();
    for (index, code) in items(&terminology.codes).iter().enumerate() {
        let message = match systems.get(code.system.as_str()) {
            None => format!("`{}` names no code system reference", code.system),
            // NOTE: CDS master07, Terminology references: a code a module writes names its terminology by an `openehr_ids` value.
            Some(false) => format!(
                "the code system reference `{}` has no `openehr_ids` value",
                code.system
            ),
            Some(true) => continue,
        };
        ctx.refuse(
            LoadCode::TermRef,
            format!("/terminology/codes/{index}/system"),
            message,
        );
    }
    if ctx.state == Some(ferrotask_operator_api::lifecycle::LifecycleState::Published) {
        for (index, system) in items(&terminology.code_systems).iter().enumerate() {
            if system.version.is_none() {
                ctx.refuse(
                    LoadCode::TermVersion,
                    format!("/terminology/code_systems/{index}"),
                    "a published module versions every code system reference",
                );
            }
        }
        for (index, set) in items(&terminology.value_sets).iter().enumerate() {
            if set.version.is_none() {
                ctx.refuse(
                    LoadCode::TermVersion,
                    format!("/terminology/value_sets/{index}"),
                    "a published module versions every value set reference",
                );
            }
        }
    }
    let mut owners: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, system) in items(&terminology.code_systems).iter().enumerate() {
        for (i, id) in items(&system.openehr_ids).iter().enumerate() {
            match owners.get(id.as_str()) {
                Some(first) if *first != index => ctx.refuse(
                    LoadCode::TermIds,
                    format!("/terminology/code_systems/{index}/openehr_ids/{i}"),
                    format!("`{id}` is also an id of the code system reference at index {first}"),
                ),
                _ => {
                    owners.insert(id.as_str(), index);
                }
            }
        }
    }
}
