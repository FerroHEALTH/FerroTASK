// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Step 1 of an evaluation: each `INPUT` binding read through the data port,
//! its entries put in composition version uid order, its `is_a` predicates
//! tested per entry and its `max` or `min` applied to the entries the tests
//! kept; then every `is_a` the rules hold answered for every entry, so the
//! rule pass makes no call (`docs/architecture.md` sections 5.4, 6.1, 6.4).

use std::collections::BTreeMap;

use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::data_types::text::dv_text::DvText;

use crate::decision::digest::KeyRing;
use crate::decision::{DecisionRecord, EntryRef, Snapshots};
use crate::gdl2::evaluate::value::{Value, relate};
use crate::gdl2::evaluate::{DataPort, Entry, EvalError, Read};
use crate::gdl2::program::{Expr, Origin, Predicate, Program, Relation, Statement};
use crate::terminology::TerminologyPort;
use crate::terminology::evaluate::{Note, Tally, Tested, Truth, condition, select};

/// The entries one binding left after its predicates, or unknown.
#[derive(Debug, Clone)]
pub(crate) enum Bound {
    /// An entry could not be tested, so every element is unknown (5.4).
    Unknown,
    /// The entries kept, in composition version uid order.
    Entries(Vec<Entry>),
}

/// The answer of one `is_a` for one entry of its binding.
pub(crate) type Answer = (Truth, Option<Note>);

/// What step 1 hands the rule pass.
#[derive(Debug, Default)]
pub(crate) struct Inputs {
    /// Each `INPUT` binding's entries, by gt-code.
    pub bindings: BTreeMap<String, Bound>,
    /// Each `is_a` of the rules, by (variable, bound gt-code, negated), one
    /// answer per kept entry of the variable's binding.
    pub answers: BTreeMap<(String, String, bool), Vec<Answer>>,
}

/// What reading needs beside the ports.
pub(crate) struct Reading<'a> {
    pub program: &'a Program,
    pub ehr_id: &'a str,
    pub keys: &'a KeyRing,
    pub snapshots: Snapshots,
}

/// Returns the tested form of the element at `path` of `entry`.
fn tested<'e>(entry: &'e Entry, path: &str) -> Tested<'e> {
    match entry.elements.get(path).and_then(|e| e.value.as_ref()) {
        None => Tested::Absent,
        Some(DataValue::DvText(DvText::DvCodedText(c))) => Tested::Coded {
            terminology_id: &c.defining_code.terminology_id.value,
            code: &c.defining_code.code_string,
        },
        Some(_) => Tested::Uncoded,
    }
}

/// Reads every `INPUT` binding of the program.
///
/// # Errors
///
/// Returns [`EvalError::Data`] for a failed read, [`EvalError::Terminology`]
/// for a failed terminology call, and [`EvalError::Selection`] for a
/// selection that does not match its read.
pub(crate) async fn read<D, T>(
    reading: &Reading<'_>,
    data: &D,
    terminology: &T,
    record: &mut DecisionRecord,
    tally: &mut Tally,
) -> Result<Inputs, EvalError<D::Error, T::Error>>
where
    D: DataPort + Sync,
    T: TerminologyPort + Sync,
{
    let program = reading.program;
    let mut inputs = Inputs::default();
    for (id, binding) in &program.bindings {
        let Some(plan) = binding.read.as_ref() else {
            continue;
        };
        let read = data
            .read(reading.ehr_id, plan)
            .await
            .map_err(|source| EvalError::Data {
                binding: id.clone(),
                source,
            })?;
        // NOTE: docs/architecture.md section 9.1: a 404 for the EHR makes the
        // binding's inputs absent and the evaluation completes.
        let mut entries = match read {
            Read::Entries(entries) => entries,
            Read::NotAvailable => Vec::new(),
            Read::Unknown => {
                inputs.bindings.insert(id.clone(), Bound::Unknown);
                continue;
            }
        };
        entries.sort_by(|a, b| a.composition_version_uid.cmp(&b.composition_version_uid));
        for entry in &entries {
            for (path, element) in &entry.elements {
                record.read(
                    id.clone(),
                    EntryRef {
                        ehr_id: reading.ehr_id.to_owned(),
                        composition_version_uid: entry.composition_version_uid.clone(),
                        path: path.clone(),
                    },
                    &element.canonical,
                    reading.keys,
                    reading.snapshots,
                );
            }
        }
        let mut unknown = false;
        for predicate in &plan.tested {
            let Predicate::IsA {
                path,
                bound,
                negated,
            } = predicate
            else {
                continue;
            };
            let values: Vec<_> = entries.iter().map(|e| tested(e, path)).collect();
            let selected = select(&program.terminology, bound, *negated, &values, terminology)
                .await
                .map_err(EvalError::Terminology)?;
            let refs: Vec<_> = entries
                .iter()
                .map(|e| EntryRef {
                    ehr_id: reading.ehr_id.to_owned(),
                    composition_version_uid: e.composition_version_uid.clone(),
                    path: path.clone(),
                })
                .collect();
            record
                .select(id, &refs, &selected)
                .map_err(|source| EvalError::Selection {
                    binding: id.clone(),
                    source,
                })?;
            tally.count_selected(&program.id, id, &selected);
            unknown |= selected.is_unknown();
            let kept = selected.kept().to_vec();
            entries = entries
                .into_iter()
                .enumerate()
                .filter(|(index, _)| kept.contains(index))
                .map(|(_, entry)| entry)
                .collect();
        }
        if let Some(Predicate::Extreme { path, greatest }) = &plan.extreme {
            match extreme(&entries, path, *greatest) {
                Pick::One(index) => {
                    entries = entries.into_iter().nth(index).into_iter().collect();
                }
                Pick::None => entries.clear(),
                Pick::Unknown => unknown = true,
            }
        }
        inputs.bindings.insert(
            id.clone(),
            if unknown {
                Bound::Unknown
            } else {
                Bound::Entries(entries)
            },
        );
    }
    answer_conditions(program, terminology, &mut inputs)
        .await
        .map_err(EvalError::Terminology)?;
    Ok(inputs)
}

/// What a `max` or `min` predicate picks.
enum Pick {
    /// The entry at this index.
    One(usize),
    /// No entry holds the path.
    None,
    /// Two values do not compare.
    Unknown,
}

/// Picks the entry with the greatest (or least) value at `path`, the first
/// in uid order on a tie.
fn extreme(entries: &[Entry], path: &str, greatest: bool) -> Pick {
    let mut best: Option<(usize, Value)> = None;
    for (index, entry) in entries.iter().enumerate() {
        let Some(value) = entry.elements.get(path).and_then(|e| e.value.clone()) else {
            continue;
        };
        let value = Value::Data(Box::new(value));
        let Some((_, current)) = &best else {
            best = Some((index, value));
            continue;
        };
        let wins = match relate(Relation::Greater, &value, current) {
            Truth::Unknown => return Pick::Unknown,
            Truth::True => greatest,
            Truth::False => !greatest && relate(Relation::Less, &value, current) == Truth::True,
        };
        if wins {
            best = Some((index, value));
        }
    }
    best.map_or(Pick::None, |(index, _)| Pick::One(index))
}

/// Collects every `is_a` in the program's conditions and assignments.
fn collect(expr: &Expr, into: &mut Vec<(String, String, bool)>) {
    match expr {
        Expr::IsA {
            variable,
            bound,
            negated,
        } => into.push((variable.clone(), bound.clone(), *negated)),
        Expr::Arithmetic { left, right, .. }
        | Expr::Relation { left, right, .. }
        | Expr::And { left, right }
        | Expr::Or { left, right } => {
            collect(left, into);
            collect(right, into);
        }
        Expr::Not { operand } | Expr::Negate { operand } | Expr::ForAll { operand, .. } => {
            collect(operand, into);
        }
        Expr::Function { argument, .. } => collect(argument, into),
        Expr::Constant { .. }
        | Expr::Null
        | Expr::Variable { .. }
        | Expr::CurrentDateTime { .. }
        | Expr::Fired { .. }
        | Expr::Aggregate { .. } => {}
    }
}

/// Answers every `is_a` of the program for every kept entry of its
/// variable's binding.
async fn answer_conditions<T: TerminologyPort + Sync>(
    program: &Program,
    terminology: &T,
    inputs: &mut Inputs,
) -> Result<(), crate::terminology::evaluate::IsAError<T::Error>> {
    let mut found = Vec::new();
    for expr in &program.pre_conditions {
        collect(expr, &mut found);
    }
    for assign in &program.default_actions {
        collect(&assign.expression, &mut found);
    }
    for rule in &program.rules {
        for expr in rule.when.iter().flatten() {
            collect(expr, &mut found);
        }
        for statement in &rule.then {
            match statement {
                Statement::Assign(assign) => collect(&assign.expression, &mut found),
                Statement::UseTemplate { assignments, .. } => {
                    for assign in assignments {
                        collect(&assign.expression, &mut found);
                    }
                }
            }
        }
    }
    found.sort();
    found.dedup();
    for key in found {
        let (variable, bound, negated) = &key;
        let Some(info) = program.variables.get(variable) else {
            continue;
        };
        let (Origin::Input { binding }, Some(path)) = (&info.origin, info.path.as_deref()) else {
            continue;
        };
        let Some(Bound::Entries(entries)) = inputs.bindings.get(binding) else {
            continue;
        };
        let mut answers = Vec::with_capacity(entries.len());
        for entry in entries {
            answers.push(
                condition(
                    &program.terminology,
                    bound,
                    *negated,
                    tested(entry, path),
                    terminology,
                )
                .await?,
            );
        }
        inputs.answers.insert(key, answers);
    }
    Ok(())
}
