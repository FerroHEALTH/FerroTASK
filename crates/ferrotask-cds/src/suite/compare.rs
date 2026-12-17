// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The comparison of a case's result with its stated expectations
//! (master11, "Comparison rules").

use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::output_value::OutputValue;
use openehr_cds::draft::cds_3_0::test::test_case::TestCase;

use super::{Difference, Expectation};
use crate::check::items;

/// Compares a result with a case's stated expectations (master11,
/// "Comparison rules"), in the order of the rules.
pub(super) fn compare(case: &TestCase, result: &EvaluationResult) -> Vec<Difference> {
    let mut differences = Vec::new();
    if let Some(expected) = &case.expected_status
        && *expected != result.status
    {
        let detail = items(&result.messages)
            .iter()
            .map(|m| format!("{}: {}", m.code, m.detail.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ");
        differences.push(Difference::new(
            Expectation::Status,
            None,
            format!(
                "status {}, expected {} ({detail})",
                result.status.as_str(),
                expected.as_str()
            ),
        ));
    }
    for expected in items(&case.expected_outputs) {
        let actual = items(&result.outputs)
            .iter()
            .find(|o| o.name == expected.name);
        match actual {
            None => differences.push(Difference::new(
                Expectation::Output,
                Some(&expected.name),
                format!("no output `{}`", expected.name),
            )),
            Some(actual) => differences.extend(output(expected, actual)),
        }
    }
    differences.extend(outcomes(case, result));
    differences.extend(emitted(case, result));
    differences
}

/// Compares the rule and table outcomes a case states (master11,
/// "Comparison rules": equal outcome, equal row names).
fn outcomes(case: &TestCase, result: &EvaluationResult) -> Vec<Difference> {
    let mut differences = Vec::new();
    for expected in items(&case.expected_rule_outcomes) {
        let actual = items(&result.rule_outcomes)
            .iter()
            .find(|o| o.rule_set == expected.rule_set && o.rule == expected.rule);
        let message = match actual {
            Some(actual)
                if actual.outcome == expected.outcome
                    && (expected.reasons.is_none() || expected.reasons == actual.reasons) =>
            {
                continue;
            }
            Some(actual) => format!(
                "rule `{}` {} {:?}, expected {} {:?}",
                expected.rule,
                actual.outcome.as_str(),
                actual.reasons,
                expected.outcome.as_str(),
                expected.reasons
            ),
            None => format!("no outcome of rule `{}`", expected.rule),
        };
        differences.push(Difference::new(
            Expectation::RuleOutcome,
            Some(&expected.rule),
            message,
        ));
    }
    for expected in items(&case.expected_table_outcomes) {
        let actual = items(&result.table_outcomes)
            .iter()
            .find(|o| o.table == expected.table);
        let message = match actual {
            Some(actual)
                if actual.state == expected.state
                    && items(&actual.rows) == items(&expected.rows) =>
            {
                continue;
            }
            Some(actual) => format!(
                "table `{}` {} {:?}, expected {} {:?}",
                expected.table,
                actual.state.as_str(),
                items(&actual.rows),
                expected.state.as_str(),
                items(&expected.rows)
            ),
            None => format!("no outcome of table `{}`", expected.table),
        };
        differences.push(Difference::new(
            Expectation::TableOutcome,
            Some(&expected.table),
            message,
        ));
    }
    differences
}

/// Compares the actions and cards a case states (master11, "Comparison
/// rules": the same names, in the same order).
fn emitted(case: &TestCase, result: &EvaluationResult) -> Vec<Difference> {
    let mut differences = Vec::new();
    let names =
        |list: &Option<Vec<openehr_cds::draft::cds_3_0::result::emitted_item::EmittedItem>>| {
            items(list)
                .iter()
                .map(|item| item.name.clone())
                .collect::<Vec<_>>()
        };
    if let Some(expected) = &case.expected_actions
        && names(&result.actions) != *expected
    {
        differences.push(Difference::new(
            Expectation::Actions,
            None,
            format!(
                "actions {:?}, expected {expected:?}",
                names(&result.actions)
            ),
        ));
    }
    if let Some(expected) = &case.expected_cards
        && names(&result.cards) != *expected
    {
        differences.push(Difference::new(
            Expectation::Cards,
            None,
            format!("cards {:?}, expected {expected:?}", names(&result.cards)),
        ));
    }
    differences
}

/// Compares one output (master11, "Comparison rules": output state and
/// value).
fn output(expected: &OutputValue, actual: &OutputValue) -> Vec<Difference> {
    let mut differences = Vec::new();
    if expected.state != actual.state {
        differences.push(Difference::new(
            Expectation::Output,
            Some(&expected.name),
            format!(
                "output `{}` {}, expected {}",
                expected.name,
                actual.state.as_str(),
                expected.state.as_str()
            ),
        ));
    }
    if let Some(value) = &expected.value
        && !same_value(value, actual.value.as_deref())
    {
        differences.push(Difference::new(
            Expectation::Output,
            Some(&expected.name),
            format!(
                "output `{}` is {:?}, expected {value:?}",
                expected.name, actual.value
            ),
        ));
    }
    differences
}
/// Whether two values in canonical JSON are equal by their RFC 8785 form,
/// which writes a number by its value (master12, Reals).
#[expect(
    clippy::disallowed_types,
    reason = "an OUTPUT_VALUE holds its value as canonical JSON (master10), the seam of the generated model"
)]
fn same_value(expected: &serde_json::Value, actual: Option<&serde_json::Value>) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    match (
        ferrotask_tp::canonical::jcs_data(expected),
        ferrotask_tp::canonical::jcs_data(actual),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}
