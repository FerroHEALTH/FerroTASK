// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Decision tables under their hit policy and rule sets under their policy
//! (CDS 3.0.0 draft master08, "Matching and hit policies" and "Rule sets").

use std::collections::BTreeMap;
use std::rc::Rc;

use openehr_cds::draft::cds_3_0::logic::aggregation_kind::AggregationKind;
use openehr_cds::draft::cds_3_0::logic::decision_table::DecisionTable;
use openehr_cds::draft::cds_3_0::logic::hit_policy::HitPolicy;
use openehr_cds::draft::cds_3_0::logic::rule_set_policy::RuleSetPolicy;
use openehr_cds::draft::cds_3_0::result::rule_outcome::RuleOutcome;
use openehr_cds::draft::cds_3_0::result::rule_outcome_kind::RuleOutcomeKind;
use openehr_cds::draft::cds_3_0::result::table_outcome::TableOutcome;
use openehr_lang::v1_1::el::ElLiteral;
use openehr_lang::v1_1::el::ast::{ExprKind, parse_expression};
use openehr_lang::v1_1::el::value::ElValue;

use crate::cell::{Cell, Comparison, Literal, Test};
use crate::check::items;
use crate::evaluate::compare;
use crate::evaluate::expr::{Fault, Logic, Reasons, Run, interval_value, literal_value, truth};
use crate::evaluate::retrieve::value_state;
use crate::evaluate::time::Truth;
use crate::evaluate::value::State;

/// What one table decided.
pub(crate) struct TableResult {
    /// The state of the table's outputs.
    pub(crate) state: State,
    outputs: BTreeMap<String, State>,
    rows: Vec<String>,
    unknown_rows: Vec<String>,
}

impl TableResult {
    /// Returns the output `name`.
    pub(crate) fn output(&self, name: &str) -> State {
        match &self.state {
            State::Unknown => State::Unknown,
            _ => self.outputs.get(name).cloned().unwrap_or(State::Absent),
        }
    }

    /// Returns the outcome the result records (master10, `TABLE_OUTCOME`).
    pub(crate) fn outcome(&self, table: &str) -> TableOutcome {
        TableOutcome {
            table: table.to_owned(),
            rows: (!self.rows.is_empty()).then(|| self.rows.clone()),
            unknown_rows: (!self.unknown_rows.is_empty()).then(|| self.unknown_rows.clone()),
            state: value_state(&self.state),
        }
    }
}

impl Run<'_> {
    /// The table `name`, decided once per evaluation.
    pub(crate) fn table(&self, name: &str) -> Result<Rc<TableResult>, Fault> {
        if let Some(result) = self.tables.borrow().get(name) {
            return Ok(Rc::clone(result));
        }
        let (index, table) = items(&self.module.module().decision_tables)
            .iter()
            .enumerate()
            .find(|(_, table)| table.name == name)
            .ok_or_else(|| Fault::engine(format!("no table `{name}`")))?;
        let result = Rc::new(self.decide(index, table)?);
        self.tables
            .borrow_mut()
            .insert(name.to_owned(), Rc::clone(&result));
        Ok(result)
    }

    /// Decides one table (master08, "Matching and hit policies").
    fn decide(&self, index: usize, table: &DecisionTable) -> Result<TableResult, Fault> {
        let mut inputs = Vec::with_capacity(table.inputs.len());
        for j in 0..table.inputs.len() {
            inputs.push(self.at(
                &format!("/decision_tables/{index}/inputs/{j}/expression"),
                &Vec::new(),
                &mut Reasons::new(),
            )?);
        }
        let mut states = Vec::with_capacity(table.rows.len());
        for row in &table.rows {
            let mut held = Some(true);
            for (cell, input) in row.input_entries.iter().zip(&inputs) {
                let cell = Cell::parse(cell).map_err(|e| Fault::engine(e.to_string()))?;
                held = Logic::And.apply(held, self.cell(&cell, input));
            }
            states.push(held);
        }
        let unknown_rows: Vec<String> = table
            .rows
            .iter()
            .zip(&states)
            .filter(|(_, state)| state.is_none())
            .map(|(row, _)| row.name.clone())
            .collect();
        let matching: Vec<usize> = states
            .iter()
            .enumerate()
            .filter(|(_, state)| **state == Some(true))
            .map(|(r, _)| r)
            .collect();
        let unknown = |rows: Vec<String>| TableResult {
            state: State::Unknown,
            outputs: BTreeMap::new(),
            rows: Vec::new(),
            unknown_rows: rows,
        };
        let chosen = match &table.hit_policy {
            HitPolicy::Collect => return self.collect(index, table, &matching, unknown_rows),
            _ if !unknown_rows.is_empty() && table.hit_policy != HitPolicy::First => {
                return Ok(unknown(unknown_rows));
            }
            HitPolicy::First => {
                let first_match = matching.first().copied();
                let first_unknown = states.iter().position(Option::is_none);
                match (first_match, first_unknown) {
                    (_, Some(u)) if first_match.is_none_or(|m| u < m) => {
                        return Ok(unknown(unknown_rows));
                    }
                    (m, _) => m,
                }
            }
            HitPolicy::Priority => self.by_priority(index, table, &matching)?,
            _ => matching.first().copied(),
        };
        let Some(row) = chosen else {
            return Ok(TableResult {
                state: State::Absent,
                outputs: BTreeMap::new(),
                rows: Vec::new(),
                unknown_rows,
            });
        };
        let mut outputs = BTreeMap::new();
        for (o, output) in table.outputs.iter().enumerate() {
            let state = self.at(
                &format!("/decision_tables/{index}/rows/{row}/output_entries/{o}"),
                &Vec::new(),
                &mut Reasons::new(),
            )?;
            outputs.insert(output.name.clone(), state);
        }
        let name = table
            .rows
            .get(row)
            .map(|r| r.name.clone())
            .ok_or_else(|| Fault::engine("a row outside the table"))?;
        Ok(TableResult {
            state: combined(outputs.values()),
            outputs,
            rows: vec![name],
            unknown_rows,
        })
    }

    /// The `priority` policy: the matching row whose first output entry
    /// comes earliest in that output's `priority_values`.
    fn by_priority(
        &self,
        index: usize,
        table: &DecisionTable,
        matching: &[usize],
    ) -> Result<Option<usize>, Fault> {
        let priorities: Vec<ElValue> = table
            .outputs
            .first()
            .and_then(|output| output.priority_values.as_ref())
            .into_iter()
            .flatten()
            .filter_map(|text| match parse_expression(text).ok()?.kind {
                ExprKind::Literal(literal) => Some(literal_value(&literal)),
                _ => None,
            })
            .collect();
        let mut best: Option<(usize, usize)> = None;
        for &row in matching {
            let entry = self.at(
                &format!("/decision_tables/{index}/rows/{row}/output_entries/0"),
                &Vec::new(),
                &mut Reasons::new(),
            )?;
            let rank = entry.present().and_then(|value| {
                priorities
                    .iter()
                    .position(|p| self.equal(value, p) == Some(true))
            });
            let rank = rank.unwrap_or(usize::MAX);
            if best.is_none_or(|(_, seen)| rank < seen) {
                best = Some((row, rank));
            }
        }
        Ok(best.map(|(row, _)| row))
    }

    /// The `collect` policy: every matching row's entries, or their
    /// aggregate.
    fn collect(
        &self,
        index: usize,
        table: &DecisionTable,
        matching: &[usize],
        unknown_rows: Vec<String>,
    ) -> Result<TableResult, Fault> {
        if !unknown_rows.is_empty() {
            return Ok(TableResult {
                state: State::Unknown,
                outputs: BTreeMap::new(),
                rows: Vec::new(),
                unknown_rows,
            });
        }
        let mut outputs = BTreeMap::new();
        for (o, output) in table.outputs.iter().enumerate() {
            let mut entries = Vec::with_capacity(matching.len());
            let mut missing = false;
            for &row in matching {
                match self.at(
                    &format!("/decision_tables/{index}/rows/{row}/output_entries/{o}"),
                    &Vec::new(),
                    &mut Reasons::new(),
                )? {
                    State::Present(value) => entries.push(value),
                    // NOTE: CDS master04 rule 8: an absent or unknown item makes an aggregate
                    // unknown; a list output that would hold one is unknown too.
                    State::Absent | State::Unknown => missing = true,
                }
            }
            let state = if missing {
                State::Unknown
            } else {
                match &table.aggregation {
                    None => State::Present(ElValue::List(entries)),
                    Some(AggregationKind::Count) => i32::try_from(entries.len())
                        .map_or(State::Unknown, |n| State::Present(ElValue::Integer(n))),
                    Some(kind) => {
                        let name = match kind {
                            AggregationKind::Sum => "sum",
                            AggregationKind::Min => "min",
                            _ => "max",
                        };
                        crate::evaluate::context::call(
                            self,
                            name,
                            vec![State::Present(ElValue::List(entries))],
                            &[],
                            &mut Reasons::new(),
                        )?
                    }
                }
            };
            outputs.insert(output.name.clone(), state);
        }
        let rows = matching
            .iter()
            .filter_map(|&row| table.rows.get(row).map(|r| r.name.clone()))
            .collect();
        Ok(TableResult {
            state: combined(outputs.values()),
            outputs,
            rows,
            unknown_rows,
        })
    }

    /// One input entry against its input (master08, "Input entries").
    fn cell(&self, cell: &Cell, input: &State) -> Truth {
        let Cell::Tests(tests) = cell else {
            return Some(true);
        };
        // NOTE: CDS master08, "Input entries": a cell other than `-` against an absent or
        // unknown input gives unknown.
        let value = input.present()?;
        self.any_test(tests, value)
    }

    /// Whether any of `tests` holds for `value`.
    fn any_test(&self, tests: &[Test], value: &ElValue) -> Truth {
        let mut found = Some(false);
        for test in tests {
            let held = match test {
                Test::Equal(literal) => self.literal(literal).and_then(|l| self.equal(value, &l)),
                Test::Compare(comparison, literal) => self.literal(literal).and_then(|l| {
                    let function = match comparison {
                        Comparison::Less => "less_than",
                        Comparison::LessOrEqual => "less_than_or_equal",
                        Comparison::Greater => "greater_than",
                        Comparison::GreaterOrEqual => "greater_than_or_equal",
                    };
                    self.held(compare::relation(self, function, value, &l), "cell")
                }),
                Test::Interval(interval) => interval_value(interval)
                    .ok()
                    .and_then(|interval| self.in_interval(value, &interval)),
                Test::Not(inner) => self.any_test(inner, value).map(|held| !held),
            };
            found = Logic::Or.apply(found, held);
        }
        found
    }

    /// The value of a cell literal: an EL literal, a code reference, or a
    /// parameter's value in force.
    fn literal(&self, literal: &Literal) -> Option<ElValue> {
        match literal {
            Literal::El(literal) => Some(literal_value(literal)),
            Literal::Code(name) => Some(literal_value(&ElLiteral::TermCode(format!(
                "#{}",
                name.trim_start_matches('#')
            )))),
            Literal::Parameter(name) => self.parameters.get(name).cloned(),
        }
    }
}

/// The state of a table's outputs: unknown when one is, else absent when
/// one is, else present.
fn combined<'s>(states: impl Iterator<Item = &'s State>) -> State {
    let mut state = State::Present(ElValue::Boolean(true));
    for output in states {
        match output {
            State::Unknown => return State::Unknown,
            State::Absent => state = State::Absent,
            State::Present(_) => {}
        }
    }
    state
}

/// The rule outcomes and the items each emitting rule emits.
pub(crate) struct Decided {
    pub(crate) outcomes: Vec<RuleOutcome>,
    /// Each emitted name with the rules that emitted it, in emission order.
    pub(crate) emitted: Vec<(String, Vec<String>)>,
}

/// Decides every rule set (master08, "Rule sets").
pub(crate) fn rule_sets(run: &Run<'_>) -> Result<Decided, Fault> {
    let mut outcomes = Vec::new();
    let mut emitted: Vec<(String, Vec<String>)> = Vec::new();
    for (i, set) in items(&run.module.module().rule_sets).iter().enumerate() {
        let mut order: Vec<usize> = (0..set.rules.len()).collect();
        order
            .sort_by_key(|&j| std::cmp::Reverse(set.rules.get(j).map_or(i32::MIN, |r| r.priority)));
        let mut by_rule: BTreeMap<usize, (RuleOutcomeKind, Reasons)> = BTreeMap::new();
        let mut decided = false;
        for j in order {
            let Some(rule) = set.rules.get(j) else {
                continue;
            };
            if decided {
                by_rule.insert(j, (RuleOutcomeKind::NotReached, Reasons::new()));
                continue;
            }
            let mut why = Reasons::new();
            let state = run.at(
                &format!("/rule_sets/{i}/rules/{j}/condition"),
                &Vec::new(),
                &mut why,
            )?;
            let kind = match truth(&state) {
                Some(true) => RuleOutcomeKind::Fired,
                Some(false) => RuleOutcomeKind::NotFired,
                None => RuleOutcomeKind::Unknown,
            };
            if set.policy == RuleSetPolicy::First && kind != RuleOutcomeKind::NotFired {
                decided = true;
            }
            if kind == RuleOutcomeKind::Fired {
                for name in &rule.emits {
                    match emitted.iter_mut().find(|(seen, _)| seen == name) {
                        Some((_, rules)) => rules.push(rule.name.clone()),
                        None => emitted.push((name.clone(), vec![rule.name.clone()])),
                    }
                }
            }
            by_rule.insert(j, (kind, why));
        }
        for (j, (outcome, why)) in by_rule {
            let Some(rule) = set.rules.get(j) else {
                continue;
            };
            let reasons = (outcome == RuleOutcomeKind::Unknown && !why.is_empty())
                .then(|| why.into_iter().collect());
            outcomes.push(RuleOutcome {
                rule_set: set.name.clone(),
                rule: rule.name.clone(),
                outcome,
                reasons,
            });
        }
    }
    Ok(Decided { outcomes, emitted })
}
