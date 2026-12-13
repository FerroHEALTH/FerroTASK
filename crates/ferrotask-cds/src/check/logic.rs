// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Decision tables and rule sets (CDS 3.0.0 draft, master08): the shape of
//! each table and its cells, `L-TABLE-SHAPE`, `L-TABLE-CELL`,
//! `L-TABLE-PRIORITY`, `L-RULE` and `L-EVIDENCE`; and, once the expressions
//! have typed each table input, the cell types, `L-TABLE-OVERLAP` and
//! `L-TABLE-INCOMPLETE`.

use std::collections::{BTreeMap, BTreeSet};

use openehr_cds::draft::cds_3_0::logic::aggregation_kind::AggregationKind;
use openehr_cds::draft::cds_3_0::logic::decision_table::DecisionTable;
use openehr_cds::draft::cds_3_0::logic::hit_policy::HitPolicy;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_lang::v1_1::el::ast::{ExprKind, parse_expression};
use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::{ElInterval, ElLiteral};

use crate::cell::{Cell, Literal, Matched, Span, Test, discrete, elementary, matched};
use crate::check::{Ctx, items};
use crate::refusal::LoadCode;

/// Runs the table and rule checks that need no types.
pub(crate) fn check(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    for (index, table) in items(&module.decision_tables).iter().enumerate() {
        table_shape(ctx, index, table);
    }
    rules(ctx);
}

/// `L-TABLE-SHAPE`, `L-TABLE-CELL`, `L-TABLE-PRIORITY` and the row part of
/// `L-EVIDENCE` for one table.
fn table_shape(ctx: &mut Ctx<'_>, index: usize, table: &DecisionTable) {
    let at = format!("/decision_tables/{index}");
    let mut rows = BTreeSet::new();
    for (row_index, row) in table.rows.iter().enumerate() {
        let row_at = format!("{at}/rows/{row_index}");
        if row.input_entries.len() != table.inputs.len()
            || row.output_entries.len() != table.outputs.len()
        {
            ctx.refuse(
                LoadCode::TableShape,
                row_at.clone(),
                "a row has one input entry per input and one output entry per output",
            );
        }
        if !rows.insert(row.name.as_str()) {
            ctx.refuse(
                LoadCode::TableShape,
                format!("{row_at}/name"),
                format!("the row name `{}` repeats", row.name),
            );
        }
        for (entry_index, entry) in row.input_entries.iter().enumerate() {
            let entry_at = format!("{row_at}/input_entries/{entry_index}");
            match Cell::parse(entry) {
                Ok(cell) => cell_names(ctx, &cell, &entry_at),
                Err(error) => ctx.refuse(LoadCode::TableCell, entry_at, error.to_string()),
            }
        }
        evidence(ctx, items(&row.evidence), &format!("{row_at}/evidence"));
    }
    if let Some(aggregation) = &table.aggregation {
        let numeric = table.outputs.len() == 1
            && (*aggregation == AggregationKind::Count
                || matches!(
                    table.outputs.head().r#type.as_str(),
                    "Integer" | "Integer64" | "Real" | "Double"
                ));
        if table.hit_policy != HitPolicy::Collect || !numeric {
            ctx.refuse(
                LoadCode::TableShape,
                format!("{at}/aggregation"),
                "an aggregation needs `collect` and one output, numeric unless the aggregation is `count`",
            );
        }
    }
    if table.hit_policy == HitPolicy::Priority {
        let first = table.outputs.head();
        let values = items(&first.priority_values);
        let literal_entries = table
            .rows
            .iter()
            .filter_map(|row| row.output_entries.first())
            .filter(|entry| {
                parse_expression(entry).is_ok_and(|expr| matches!(expr.kind, ExprKind::Literal(_)))
            });
        let missing: Vec<&String> = literal_entries
            .filter(|entry| !values.contains(entry))
            .collect();
        if values.is_empty() || !missing.is_empty() {
            ctx.refuse(
                LoadCode::TablePriority,
                format!("{at}/outputs/0/priority_values"),
                "a priority table lists every literal entry of its first output in `priority_values`",
            );
        }
    }
}

/// `L-TABLE-CELL` for a cell parameter that names no parameter, and
/// `L-TERM-REF` for a `#name` that names no code reference.
fn cell_names(ctx: &mut Ctx<'_>, cell: &Cell, at: &str) {
    let module = ctx.module;
    for test in cell.tests() {
        let literal = match test {
            Test::Equal(literal) | Test::Compare(_, literal) => literal,
            Test::Interval(_) | Test::Not(_) => continue,
        };
        match literal {
            Literal::Parameter(name)
                if !items(&module.parameters).iter().any(|p| p.name == *name) =>
            {
                ctx.refuse(
                    LoadCode::TableCell,
                    at,
                    format!("`{name}` names no parameter of the module"),
                );
            }
            Literal::Code(name)
                if !items(&module.terminology.codes)
                    .iter()
                    .any(|code| code.name == *name) =>
            {
                ctx.refuse(
                    LoadCode::TermRef,
                    at,
                    format!("`#{name}` names no code reference"),
                );
            }
            _ => {}
        }
    }
}

/// `L-RULE` and the rule part of `L-EVIDENCE`.
fn rules(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let emittable: BTreeSet<&str> = items(&module.actions)
        .iter()
        .map(|action| action.name.as_str())
        .chain(items(&module.cards).iter().map(|card| card.name.as_str()))
        .collect();
    let mut names = BTreeSet::new();
    for (set_index, set) in items(&module.rule_sets).iter().enumerate() {
        let mut priorities = BTreeSet::new();
        for (rule_index, rule) in set.rules.iter().enumerate() {
            let at = format!("/rule_sets/{set_index}/rules/{rule_index}");
            if !priorities.insert(rule.priority) {
                ctx.refuse(
                    LoadCode::Rule,
                    format!("{at}/priority"),
                    format!("the priority {} repeats", rule.priority),
                );
            }
            if !names.insert(rule.name.as_str()) {
                ctx.refuse(
                    LoadCode::Rule,
                    format!("{at}/name"),
                    format!("the rule name `{}` repeats", rule.name),
                );
            }
            for (i, emitted) in rule.emits.iter().enumerate() {
                if !emittable.contains(emitted.as_str()) {
                    ctx.refuse(
                        LoadCode::Rule,
                        format!("{at}/emits/{i}"),
                        format!("`{emitted}` names no action or card"),
                    );
                }
            }
            evidence(ctx, items(&rule.evidence), &format!("{at}/evidence"));
        }
    }
}

/// `L-EVIDENCE`: each cited name is an evidence reference.
fn evidence(ctx: &mut Ctx<'_>, cited: &[String], at: &str) {
    for (index, name) in cited.iter().enumerate() {
        if !items(&ctx.module.evidence)
            .iter()
            .any(|evidence| evidence.name == *name)
        {
            ctx.refuse(
                LoadCode::Evidence,
                format!("{at}/{index}"),
                format!("`{name}` names no evidence reference"),
            );
        }
    }
}

/// The EL literal a cell literal stands for: itself, the default or deployed
/// value of a parameter, or the code a code reference names.
fn resolver<'a>(
    module: &'a DecisionModule,
    parameters: &'a BTreeMap<String, String>,
) -> impl Fn(&Literal) -> Option<ElLiteral> + 'a {
    move |literal| match literal {
        Literal::El(literal) => Some(literal.clone()),
        Literal::Code(name) => Some(ElLiteral::String(format!("#{name}"))),
        Literal::Parameter(name) => {
            let parameter = items(&module.parameters).iter().find(|p| p.name == *name)?;
            let text = parameters.get(name).unwrap_or(&parameter.default_value);
            match parse_expression(text).ok()?.kind {
                ExprKind::Literal(literal) => Some(literal),
                _ => None,
            }
        }
    }
}

/// The type of a cell literal, against which an input's type is checked.
fn literal_type(ctx: &Ctx<'_>, literal: &Literal) -> Option<ElType> {
    match literal {
        Literal::El(literal) => Some(openehr_lang::v1_1::el::check::literal_type(literal)),
        Literal::Code(_) => Some(ElType::TerminologyCode),
        Literal::Parameter(name) => {
            let parameter = items(&ctx.module.parameters)
                .iter()
                .find(|p| p.name == *name)?;
            ferrotask_engine::expression::types::parse_type(&parameter.r#type).ok()
        }
    }
}

/// Whether a cell literal of type `found` may be tested against an input of
/// type `input`: the same type after master04's promotions and conversions.
fn fits(input: &ElType, found: &ElType) -> bool {
    let coded = |t: &ElType| {
        matches!(t, ElType::TerminologyCode)
            || matches!(t, ElType::Model(name) if name == "DV_CODED_TEXT" || name == "CODE_PHRASE")
    };
    input == found
        || (input.numeric_rank().is_some() && found.numeric_rank().is_some())
        || (coded(input) && coded(found))
        || (matches!(input, ElType::Model(name) if name == "DV_QUANTITY")
            && found.numeric_rank().is_some())
}

/// Checks one table against the types of its inputs: `L-TABLE-CELL` for a
/// test of the wrong type or an order test on an unordered input, then
/// `L-TABLE-OVERLAP` and `L-TABLE-INCOMPLETE`.
pub(crate) fn analyse(
    ctx: &mut Ctx<'_>,
    index: usize,
    table: &DecisionTable,
    inputs: &[Option<ElType>],
) {
    let at = format!("/decision_tables/{index}");
    let mut cells: Vec<Vec<Option<Cell>>> = Vec::new();
    let mut typed = true;
    for (row_index, row) in table.rows.iter().enumerate() {
        let mut parsed = Vec::new();
        for (entry_index, entry) in row.input_entries.iter().enumerate() {
            let cell = Cell::parse(entry).ok();
            if let (Some(cell), Some(Some(input))) = (&cell, inputs.get(entry_index)) {
                let entry_at = format!("{at}/rows/{row_index}/input_entries/{entry_index}");
                typed &= cell_types(ctx, cell, input, &entry_at);
            }
            parsed.push(cell);
        }
        cells.push(parsed);
    }
    if !typed || cells.iter().flatten().any(Option::is_none) {
        return;
    }
    let resolve = resolver(ctx.module, ctx.parameters);
    let sets: Vec<Vec<Matched>> = cells
        .iter()
        .map(|row| {
            row.iter()
                .flatten()
                .map(|cell| match cell {
                    Cell::Any => Matched::All,
                    Cell::Tests(tests) => matched(tests, &resolve),
                })
                .collect()
        })
        .collect();
    overlap(ctx, &at, table, &sets);
    if table.complete == Some(true) {
        completeness(ctx, &at, table, &sets, inputs);
    }
}

/// Checks the tests of one cell against the input's type.
fn cell_types(ctx: &mut Ctx<'_>, cell: &Cell, input: &ElType, at: &str) -> bool {
    let ordered = input.is_ordered()
        || matches!(input, ElType::Model(name) if name == "DV_QUANTITY" || name == "DV_COUNT");
    let mut ok = true;
    for test in cell.tests() {
        let (literal, needs_order) = match test {
            Test::Equal(literal) => (Some(literal), false),
            Test::Compare(_, literal) => (Some(literal), true),
            Test::Interval(ElInterval::Bounded { lower, upper }) => {
                let bound = lower.as_ref().or(upper.as_ref());
                let found =
                    bound.map(|bound| openehr_lang::v1_1::el::check::literal_type(&bound.value));
                if !ordered || found.is_some_and(|found| !fits(input, &found)) {
                    ok = false;
                    ctx.refuse(
                        LoadCode::TableCell,
                        at,
                        format!("the interval does not range over {input}"),
                    );
                }
                (None, false)
            }
            Test::Interval(ElInterval::Tolerance { .. }) | Test::Not(_) => (None, false),
        };
        let Some(literal) = literal else { continue };
        let found = literal_type(ctx, literal);
        if (needs_order && !ordered) || found.as_ref().is_none_or(|found| !fits(input, found)) {
            ok = false;
            ctx.refuse(
                LoadCode::TableCell,
                at,
                format!("a test does not conform to the input type {input}"),
            );
        }
    }
    ok
}

/// `L-TABLE-OVERLAP`: no overlap in a `unique` table, and none between rows
/// of different output entries in an `any` table.
fn overlap(ctx: &mut Ctx<'_>, at: &str, table: &DecisionTable, sets: &[Vec<Matched>]) {
    let checked = match table.hit_policy {
        HitPolicy::Unique => |_: &[String], _: &[String]| true,
        HitPolicy::Any => |a: &[String], b: &[String]| a != b,
        _ => return,
    };
    for (i, a) in sets.iter().enumerate() {
        for (j, b) in sets.iter().enumerate().skip(i + 1) {
            let (Some(row_a), Some(row_b)) = (table.rows.get(i), table.rows.get(j)) else {
                continue;
            };
            let overlapping = a.iter().zip(b).all(|(x, y)| x.intersects(y));
            if overlapping && checked(&row_a.output_entries, &row_b.output_entries) {
                ctx.refuse(
                    LoadCode::TableOverlap,
                    format!("{at}/rows/{j}"),
                    format!("the row `{}` overlaps the row `{}`", row_b.name, row_a.name),
                );
            }
        }
    }
}

/// `L-TABLE-INCOMPLETE`: every combination of input values matches a row.
/// An ordered input ranges over the elementary spans of its cells' bounds,
/// any other over its `allowed_values`.
fn completeness(
    ctx: &mut Ctx<'_>,
    at: &str,
    table: &DecisionTable,
    sets: &[Vec<Matched>],
    inputs: &[Option<ElType>],
) {
    let mut axes: Vec<Vec<Axis>> = Vec::new();
    for (column, input) in table.inputs.iter().enumerate() {
        let column_sets: Vec<&Matched> = sets.iter().filter_map(|row| row.get(column)).collect();
        let spans: Vec<&Span> = column_sets
            .iter()
            .filter_map(|set| match set {
                Matched::Spans(spans) => Some(spans.iter()),
                _ => None,
            })
            .flatten()
            .collect();
        let ordered = inputs
            .get(column)
            .cloned()
            .flatten()
            .is_some_and(|t| t.is_ordered());
        let values_of_input = if ordered {
            elementary(&spans).into_iter().map(Axis::Span).collect()
        } else {
            let allowed = items(&input.allowed_values);
            if allowed.is_empty() {
                ctx.refuse(
                    LoadCode::TableIncomplete,
                    format!("{at}/inputs/{column}/allowed_values"),
                    "a complete table lists the allowed values of an input of an unordered type",
                );
                return;
            }
            let resolve = resolver(ctx.module, ctx.parameters);
            allowed
                .iter()
                .map(|value| match Cell::parse(value) {
                    Ok(Cell::Tests(tests)) => match tests.as_slice() {
                        [Test::Equal(literal)] => {
                            resolve(literal).map_or_else(|| value.clone(), |l| discrete(&l))
                        }
                        _ => value.clone(),
                    },
                    _ => value.clone(),
                })
                .map(Axis::Value)
                .collect()
        };
        axes.push(values_of_input);
    }
    let mut combination = vec![0usize; axes.len()];
    loop {
        let covered = sets.iter().any(|row| {
            row.iter()
                .zip(&combination)
                .zip(&axes)
                .all(|((set, at), axis)| match axis.get(*at) {
                    Some(Axis::Span(span)) => set.covers(span),
                    Some(Axis::Value(value)) => set.holds_value(value),
                    None => false,
                })
        });
        if !covered {
            ctx.refuse(
                LoadCode::TableIncomplete,
                at,
                "a combination of input values matches no row",
            );
            return;
        }
        if !advance(&mut combination, &axes) {
            return;
        }
    }
}

/// One value an input of a complete table ranges over.
enum Axis {
    Span(Span),
    Value(String),
}

/// Moves to the next combination, or returns `false` after the last.
fn advance(combination: &mut [usize], axes: &[Vec<Axis>]) -> bool {
    for (position, axis) in combination.iter_mut().zip(axes) {
        *position += 1;
        if *position < axis.len() {
            return true;
        }
        *position = 0;
    }
    false
}
