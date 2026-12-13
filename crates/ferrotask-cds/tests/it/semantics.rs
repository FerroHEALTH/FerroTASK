// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One case per evaluation rule of the CDS 3.0.0 draft: the three-valued
//! rules of master04, the number rules, the temporal functions of master05,
//! each hit policy of master08 with an unknown row, and each rule-set
//! policy with each rule outcome.
//!
//! Each case extends the example module with an optional input `weight`,
//! which the first test case leaves absent, and reads what it evaluates as
//! an output, a table outcome or a rule outcome of the first test case.

#![expect(
    clippy::disallowed_types,
    reason = "the tests build module variants on their JSON form"
)]

use std::collections::BTreeMap;

use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use serde_json::{Value, json};

use crate::evaluation::{evaluate_case, loaded};
use crate::fixture::{add_term, push, variant};

/// Adds the optional input `weight` and each `(name, type, expression)` as
/// an output.
fn with_outputs(module: &mut Value, outputs: &[(&str, &str, &str)]) {
    push(
        module,
        "inputs",
        json!({"_type": "INPUT_DEFINITION", "name": "weight", "type": "Integer", "min": 0}),
    );
    add_term(module, "weight");
    for (name, ty, expression) in outputs {
        push(
            module,
            "outputs",
            json!({
                "_type": "OUTPUT_DEFINITION",
                "name": name,
                "type": ty,
                "expression": expression,
                "action_class": "observation_note"
            }),
        );
        add_term(module, name);
    }
}

/// Evaluates the first test case of the example extended by `change`.
async fn evaluate(change: impl FnOnce(&mut Value)) -> EvaluationResult {
    let module = loaded(&variant(change));
    evaluate_case(&module, 0).await
}

/// The RFC 8785 text of an output value's canonical JSON (master12).
fn written(value: &Value) -> String {
    String::from_utf8(ferrotask_cds::canonical::jcs_data(value).expect("canonical")).expect("UTF-8")
}

/// Evaluates `outputs` and returns each output's state and written value.
async fn outputs(outputs: &[(&str, &str, &str)]) -> BTreeMap<String, (String, Option<String>)> {
    let result = evaluate(|module| with_outputs(module, outputs)).await;
    assert_eq!(result.status.as_str(), "completed", "{:?}", result.messages);
    result
        .outputs
        .into_iter()
        .flatten()
        .map(|o| {
            (
                o.name,
                (o.state.as_str().to_owned(), o.value.as_deref().map(written)),
            )
        })
        .collect()
}

/// Asserts each output's state and value.
fn assert_outputs(
    found: &BTreeMap<String, (String, Option<String>)>,
    expected: &[(&str, &str, Option<&str>)],
) {
    for (name, state, value) in expected {
        let (found_state, found_value) = found.get(*name).expect("the output");
        assert_eq!(
            (found_state.as_str(), found_value.as_deref()),
            (*state, *value),
            "{name}"
        );
    }
}

// NOTE: CDS 3.0.0 draft master04, "Absent and unknown values", rules 2, 4 and 5.
#[tokio::test]
async fn presence_functions_read_absent_and_unknown_apart() {
    let found = outputs(&[
        ("p_present", "Boolean", "is_present(weight)"),
        ("p_absent", "Boolean", "is_absent(weight)"),
        ("p_known", "Boolean", "is_known(weight)"),
        ("p_known_sum", "Boolean", "is_known(weight + 1)"),
        ("p_present_sum", "Boolean", "is_present(weight + 1)"),
        ("p_sum", "Integer", "weight + 1"),
        ("p_equal", "Boolean", "weight = 1"),
        ("p_weight", "Integer", "weight"),
    ])
    .await;
    assert_outputs(
        &found,
        &[
            ("p_present", "present", Some("false")),
            ("p_absent", "present", Some("true")),
            ("p_known", "present", Some("true")),
            ("p_known_sum", "present", Some("false")),
            ("p_present_sum", "unknown", None),
            ("p_sum", "unknown", None),
            ("p_equal", "unknown", None),
            ("p_weight", "absent", None),
        ],
    );
}

// NOTE: CDS 3.0.0 draft master04, "Absent and unknown values", rules 3 and 6: Kleene's
// strong logic with absent read as unknown, and an unknown condition makes a choice
// unknown.
#[tokio::test]
async fn logical_operators_follow_kleene() {
    let found = outputs(&[
        ("k_false_and", "Boolean", "False and weight > 1"),
        ("k_true_or", "Boolean", "True or weight > 1"),
        ("k_true_and", "Boolean", "True and weight > 1"),
        ("k_false_or", "Boolean", "False or weight > 1"),
        ("k_not", "Boolean", "not (weight > 1)"),
        ("k_false_implies", "Boolean", "False implies weight > 1"),
        ("k_unknown_implies", "Boolean", "weight > 1 implies False"),
        ("k_xor", "Boolean", "True xor weight > 1"),
        ("k_choice", "Integer", "weight > 1 ? 1 : 2"),
    ])
    .await;
    assert_outputs(
        &found,
        &[
            ("k_false_and", "present", Some("false")),
            ("k_true_or", "present", Some("true")),
            ("k_true_and", "unknown", None),
            ("k_false_or", "unknown", None),
            ("k_not", "unknown", None),
            ("k_false_implies", "present", Some("true")),
            ("k_unknown_implies", "unknown", None),
            ("k_xor", "unknown", None),
            ("k_choice", "unknown", None),
        ],
    );
}

// NOTE: CDS 3.0.0 draft master04, "Absent and unknown values", rules 7 and 8.
#[tokio::test]
async fn quantifiers_and_count_over_a_requirement() {
    let found = outputs(&[
        (
            "q_all",
            "Boolean",
            "for_all d : diagnoses ¦ in_value_set(d.diagnosis, \"af\")",
        ),
        (
            "q_any",
            "Boolean",
            "there_exists d : diagnoses ¦ in_value_set(d.diagnosis, \"hypertension\")",
        ),
        ("q_count", "Integer", "count(diagnoses)"),
    ])
    .await;
    assert_outputs(
        &found,
        &[
            ("q_all", "present", Some("false")),
            ("q_any", "present", Some("true")),
            ("q_count", "present", Some("2")),
        ],
    );
}

// NOTE: CDS 3.0.0 draft master04, "Numbers": `/` on integers gives a Real, an overflow
// or a division by zero gives unknown with `arithmetic_undefined`, and `round` is half
// away from zero.
#[tokio::test]
async fn numbers_follow_master04() {
    let result = evaluate(|module| {
        with_outputs(
            module,
            &[
                ("n_divide", "Real", "7 / 2"),
                ("n_zero", "Real", "age / (age - age)"),
                ("n_overflow", "Integer", "2147483647 + age"),
                ("n_round", "Real", "round(2.5, 0)"),
                ("n_round_negative", "Real", "round(-2.5, 0)"),
            ],
        );
    })
    .await;
    let found: BTreeMap<_, _> = result
        .outputs
        .iter()
        .flatten()
        .map(|o| {
            (
                o.name.as_str(),
                (o.state.as_str(), o.value.as_deref().map(written)),
            )
        })
        .collect();
    assert_eq!(found["n_divide"], ("present", Some("3.5".to_owned())));
    assert_eq!(found["n_zero"], ("unknown", None));
    assert_eq!(found["n_overflow"], ("unknown", None));
    assert_eq!(found["n_round"], ("present", Some("3".to_owned())));
    assert_eq!(
        found["n_round_negative"],
        ("present", Some("-3".to_owned()))
    );
    assert!(
        result
            .messages
            .iter()
            .flatten()
            .any(|m| m.code == "arithmetic_undefined"),
        "{:?}",
        result.messages
    );
}

// NOTE: CDS 3.0.0 draft master05: plus with the clamped month end, calendar and elapsed
// differences across the spring change in Europe/Amsterdam, the evaluation's today and
// zone, date_of in the zone, and the offset and interval relations.
#[tokio::test]
async fn temporal_functions_follow_master05() {
    let found = outputs(&[
        ("t_plus", "Iso8601_date", "plus(2024-02-29, P1Y)"),
        ("t_minus", "Iso8601_date", "minus(2025-02-28, P1M)"),
        (
            "t_years",
            "Integer",
            "years_between(2008-02-29, 2073-02-28)",
        ),
        (
            "t_days",
            "Integer",
            "days_between(2026-03-28T11:00:00Z, 2026-03-29T09:00:00Z)",
        ),
        (
            "t_hours",
            "Integer64",
            "hours_between(2026-03-28T11:00:00Z, 2026-03-29T09:00:00Z)",
        ),
        ("t_today", "Iso8601_date", "today()"),
        ("t_zone", "String", "time_zone()"),
        ("t_date_of", "Iso8601_date", "date_of(2026-03-30T23:30:00Z)"),
        ("t_within", "Boolean", "within(2026-03-29, 2026-03-31, P2D)"),
        (
            "t_before_within",
            "Boolean",
            "before_within(2026-03-28, 2026-03-31, P2D)",
        ),
        ("t_age", "Integer", "age"),
    ])
    .await;
    assert_outputs(
        &found,
        &[
            (
                "t_plus",
                "present",
                Some(r#"{"_type":"Iso8601_date","value":"2025-02-28"}"#),
            ),
            (
                "t_minus",
                "present",
                Some(r#"{"_type":"Iso8601_date","value":"2025-01-28"}"#),
            ),
            ("t_years", "present", Some("65")),
            ("t_days", "present", Some("0")),
            ("t_hours", "present", Some("22")),
            (
                "t_today",
                "present",
                Some(r#"{"_type":"Iso8601_date","value":"2026-03-31"}"#),
            ),
            ("t_zone", "present", Some("\"Europe/Amsterdam\"")),
            (
                "t_date_of",
                "present",
                Some(r#"{"_type":"Iso8601_date","value":"2026-03-31"}"#),
            ),
            ("t_within", "present", Some("true")),
            ("t_before_within", "present", Some("false")),
            ("t_age", "present", Some("76")),
        ],
    );
}

/// A table over `inputs`, with rows of `(name, cells, output entry)`.
fn table(
    name: &str,
    policy: &str,
    inputs: &[&str],
    rows: &[(&str, &[&str], &str)],
    extra: &Value,
) -> Value {
    let mut table = json!({
        "_type": "DECISION_TABLE",
        "name": name,
        "hit_policy": policy,
        "complete": false,
        "inputs": inputs.iter().enumerate().map(|(i, e)| json!({
            "_type": "TABLE_INPUT", "name": format!("i{i}"), "expression": e
        })).collect::<Vec<_>>(),
        "outputs": [{"_type": "TABLE_OUTPUT", "name": "out", "type": "Integer"}],
        "rows": rows.iter().map(|(row, cells, entry)| json!({
            "_type": "TABLE_ROW", "name": row, "input_entries": cells, "output_entries": [entry]
        })).collect::<Vec<_>>(),
    });
    if let (Some(table), Some(extra)) = (table.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            table.insert(key.clone(), value.clone());
        }
    }
    table
}

// NOTE: CDS 3.0.0 draft master08, "Matching and hit policies": each policy decides, and
// an unknown row makes `unique`, `any`, `priority` and `collect` unknown, and `first`
// unknown only before its first match.
#[tokio::test]
async fn each_hit_policy_decides_and_an_unknown_row_is_never_passed_over() {
    let result = evaluate(|module| {
        with_outputs(module, &[]);
        let tables = [
            table("h_unique", "unique", &["age"], &[("u1", &["< 75"], "0"), ("u2", &[">= 75"], "1")], &json!({})),
            table("h_unique_unknown", "unique", &["weight"], &[("v1", &["< 10"], "0"), ("v2", &[">= 10"], "1")], &json!({})),
            table("h_any", "any", &["age"], &[("a1", &["> 70"], "1"), ("a2", &["> 60"], "1")], &json!({})),
            table("h_first", "first", &["age"], &[("f1", &["< 18"], "1"), ("f2", &[">= 75"], "2"), ("f3", &["-"], "3")], &json!({})),
            table("h_first_unknown", "first", &["weight", "age"], &[("g1", &["> 100", "-"], "1"), ("g2", &["-", ">= 75"], "2")], &json!({})),
            table("h_first_match_then_unknown", "first", &["age", "weight"], &[("m1", &[">= 75", "-"], "1"), ("m2", &["-", "> 100"], "2")], &json!({})),
            table("h_priority", "priority", &["age"], &[("p1", &["> 60"], "1"), ("p2", &["> 70"], "2")], &json!({"outputs": [{"_type": "TABLE_OUTPUT", "name": "out", "type": "Integer", "priority_values": ["2", "1"]}]})),
            table("h_collect", "collect", &["age"], &[("c1", &["> 60"], "1"), ("c2", &["> 70"], "2"), ("c3", &["> 80"], "4")], &json!({})),
            table("h_count", "collect", &["age"], &[("n1", &["> 60"], "1"), ("n2", &["> 70"], "2")], &json!({"aggregation": "count"})),
            table("h_collect_unknown", "collect", &["weight"], &[("d1", &["> 60"], "1")], &json!({"aggregation": "sum"})),
        ];
        for t in tables {
            add_term(module, t["name"].as_str().expect("a name"));
            for row in t["rows"].as_array().expect("rows") {
                add_term(module, row["name"].as_str().expect("a row name"));
            }
            push(module, "decision_tables", t);
        }
        for name in ["i0", "i1", "out"] {
            add_term(module, name);
        }
    })
    .await;
    assert_eq!(result.status.as_str(), "completed", "{:?}", result.messages);
    let outcomes: BTreeMap<&str, (&str, Vec<String>, Vec<String>)> = result
        .table_outcomes
        .iter()
        .flatten()
        .map(|o| {
            (
                o.table.as_str(),
                (
                    o.state.as_str(),
                    o.rows.clone().unwrap_or_default(),
                    o.unknown_rows.clone().unwrap_or_default(),
                ),
            )
        })
        .collect();
    let row = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    assert_eq!(outcomes["h_unique"], ("present", row(&["u2"]), row(&[])));
    assert_eq!(
        outcomes["h_unique_unknown"],
        ("unknown", row(&[]), row(&["v1", "v2"]))
    );
    assert_eq!(outcomes["h_any"], ("present", row(&["a1"]), row(&[])));
    assert_eq!(outcomes["h_first"], ("present", row(&["f2"]), row(&[])));
    assert_eq!(
        outcomes["h_first_unknown"],
        ("unknown", row(&[]), row(&["g1"]))
    );
    assert_eq!(
        outcomes["h_first_match_then_unknown"],
        ("present", row(&["m1"]), row(&["m2"]))
    );
    assert_eq!(outcomes["h_priority"], ("present", row(&["p2"]), row(&[])));
    assert_eq!(
        outcomes["h_collect"],
        ("present", row(&["c1", "c2"]), row(&[]))
    );
    assert_eq!(
        outcomes["h_count"],
        ("present", row(&["n1", "n2"]), row(&[]))
    );
    assert_eq!(
        outcomes["h_collect_unknown"],
        ("unknown", row(&[]), row(&["d1"]))
    );
}

/// A rule of a rule set.
fn rule(name: &str, priority: i32, condition: &str) -> Value {
    json!({
        "_type": "RULE",
        "name": name,
        "priority": priority,
        "condition": condition,
        "emits": ["anticoagulation_card"]
    })
}

// NOTE: CDS 3.0.0 draft master08, "Rule sets": `all` fires every true rule, `first`
// fires the first true rule by priority and leaves the rest not reached, and an unknown
// rule before it decides the set with no emission.
#[tokio::test]
async fn each_rule_set_policy_records_every_outcome() {
    let result = evaluate(|module| {
        with_outputs(module, &[]);
        let sets = [
            (
                "s_all",
                "all",
                vec![
                    rule("all_true", 3, "True"),
                    rule("all_false", 2, "False"),
                    rule("all_unknown", 1, "weight > 1"),
                ],
            ),
            (
                "s_first",
                "first",
                vec![
                    rule("first_false", 1, "False"),
                    rule("first_true", 2, "age > 70"),
                    rule("first_after", 3, "False"),
                ],
            ),
            (
                "s_first_unknown",
                "first",
                vec![
                    rule("unknown_first", 3, "weight > 1"),
                    rule("unknown_then_true", 2, "True"),
                ],
            ),
        ];
        for (name, policy, rules) in sets {
            add_term(module, name);
            for r in &rules {
                add_term(module, r["name"].as_str().expect("a name"));
            }
            push(
                module,
                "rule_sets",
                json!({"_type": "RULE_SET", "name": name, "policy": policy, "rules": rules}),
            );
        }
    })
    .await;
    let outcomes: BTreeMap<&str, (&str, Option<Vec<String>>)> = result
        .rule_outcomes
        .iter()
        .flatten()
        .map(|o| (o.rule.as_str(), (o.outcome.as_str(), o.reasons.clone())))
        .collect();
    assert_eq!(outcomes["all_true"], ("fired", None));
    assert_eq!(outcomes["all_false"], ("not_fired", None));
    assert_eq!(
        outcomes["all_unknown"],
        ("unknown", Some(vec!["weight".to_owned()]))
    );
    assert_eq!(outcomes["first_after"], ("not_fired", None));
    assert_eq!(outcomes["first_true"], ("fired", None));
    assert_eq!(outcomes["first_false"], ("not_reached", None));
    assert_eq!(
        outcomes["unknown_first"],
        ("unknown", Some(vec!["weight".to_owned()]))
    );
    assert_eq!(outcomes["unknown_then_true"], ("not_reached", None));
    let cards: Vec<(&str, Vec<String>)> = result
        .cards
        .iter()
        .flatten()
        .map(|c| (c.name.as_str(), c.rules.iter().cloned().collect()))
        .collect();
    assert_eq!(
        cards,
        [(
            "anticoagulation_card",
            vec![
                "consider_anticoagulation".to_owned(),
                "all_true".to_owned(),
                "first_true".to_owned()
            ]
        )],
        "one card, with every rule that emitted it"
    );
}

// NOTE: CDS 3.0.0 draft master02, "Execution model", steps 3 and 4: a required input
// that is not filled ends with `data_required`, and an applicability condition that is
// not `True` with `not_applicable`.
#[tokio::test]
async fn data_required_and_not_applicable_end_the_evaluation() {
    let result = evaluate(|module| {
        module["test_cases"][0]["inputs"]
            .as_array_mut()
            .expect("inputs")
            .retain(|input| input["name"] != "sex");
    })
    .await;
    assert_eq!(result.status.as_str(), "data_required");
    assert_eq!(result.unmet_requirements, Some(vec!["sex".to_owned()]));
    assert!(result.outputs.is_none() && result.cards.is_none());

    let result = evaluate(|module| {
        module["applicability"] = json!(["has_af", "has_chf"]);
    })
    .await;
    assert_eq!(result.status.as_str(), "not_applicable");
    let states: Vec<&str> = result
        .applicability
        .iter()
        .flatten()
        .map(|c| c.outcome.as_str())
        .collect();
    assert_eq!(states, ["true", "false"]);
    assert!(result.outputs.is_none() && result.cards.is_none());
}

// NOTE: CDS 3.0.0 draft master07, "Failure": a server that fails makes the evaluation
// fail, never `False`.
#[tokio::test]
async fn a_failed_terminology_call_fails_the_evaluation() {
    let result = evaluate(|module| {
        module["test_cases"][0]["terminology"][0]["answer"] = "failure".into();
    })
    .await;
    assert_eq!(result.status.as_str(), "failed");
    let codes: Vec<&str> = result
        .messages
        .iter()
        .flatten()
        .map(|m| m.code.as_str())
        .collect();
    assert!(codes.contains(&"terminology_failure"), "{codes:?}");
    assert!(result.outputs.is_none() && result.cards.is_none());
}

// NOTE: CDS 3.0.0 draft master04, "Quantities": quantities compare and add after UCUM
// conversion into the first one's unit, and units that do not convert give unknown with
// `unit_not_convertible`.
#[tokio::test]
async fn quantities_convert_by_ucum() {
    let quantity = |magnitude: f64, units: &str| json!({"_type": "DV_QUANTITY", "magnitude": magnitude, "units": units});
    let result = evaluate(|module| {
        for name in ["mass_a", "mass_b", "amount"] {
            push(
                module,
                "inputs",
                json!({"_type": "INPUT_DEFINITION", "name": name, "type": "DV_QUANTITY", "min": 0}),
            );
            add_term(module, name);
        }
        with_outputs(
            module,
            &[
                ("u_greater", "Boolean", "mass_a > mass_b"),
                ("u_in_grams", "Real", "magnitude_in(mass_b, \"g\")"),
                ("u_sum", "DV_QUANTITY", "mass_a + mass_b"),
                ("u_not_convertible", "Boolean", "mass_a > amount"),
            ],
        );
        let inputs = module["test_cases"][0]["inputs"]
            .as_array_mut()
            .expect("inputs");
        inputs.push(json!({"_type": "NAMED_VALUE", "name": "mass_a", "value": quantity(1.0, "g")}));
        inputs.push(
            json!({"_type": "NAMED_VALUE", "name": "mass_b", "value": quantity(500.0, "mg")}),
        );
        inputs.push(
            json!({"_type": "NAMED_VALUE", "name": "amount", "value": quantity(2.0, "mmol")}),
        );
    })
    .await;
    assert_eq!(result.status.as_str(), "completed", "{:?}", result.messages);
    let found: BTreeMap<_, _> = result
        .outputs
        .iter()
        .flatten()
        .map(|o| {
            (
                o.name.as_str(),
                (o.state.as_str(), o.value.as_deref().map(written)),
            )
        })
        .collect();
    assert_eq!(found["u_greater"], ("present", Some("true".to_owned())));
    assert_eq!(found["u_in_grams"], ("present", Some("0.5".to_owned())));
    assert_eq!(
        found["u_sum"],
        (
            "present",
            Some(r#"{"_type":"DV_QUANTITY","magnitude":1.5,"units":"g"}"#.to_owned())
        )
    );
    assert_eq!(found["u_not_convertible"], ("unknown", None));
    assert!(
        result
            .messages
            .iter()
            .flatten()
            .any(|m| m.code == "unit_not_convertible"),
        "{:?}",
        result.messages
    );
}
