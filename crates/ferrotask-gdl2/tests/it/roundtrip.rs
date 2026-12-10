// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The property that printing a tree and reading the text gives the same
//! tree, over expressions built from every admitted operand and operator.

use ferrotask_gdl2::expression::parse_condition;
use ferrotask_gdl2::expression::print::print_expression;
use proptest::prelude::*;

fn leaf() -> impl Strategy<Value = String> {
    prop_oneof![
        (
            1_u32..9999,
            "[A-Za-z ]{0,12}",
            prop::option::of("(magnitude|value|unit|precision|code|year)")
        )
            .prop_map(|(code, label, attribute)| {
                let label = if label.is_empty() {
                    String::new()
                } else {
                    format!("|{label}|")
                };
                let attribute = attribute.map(|a| format!(".{a}")).unwrap_or_default();
                format!("$gt{code:04}{label}{attribute}")
            }),
        Just("$currentDateTime".to_owned()),
        (0_u32..100_000).prop_map(|n| n.to_string()),
        (0_u32..1000, 0_u32..1000).prop_map(|(a, b)| format!("{a}.{b}")),
        (1_u32..9, 1_u32..9, any::<bool>())
            .prop_map(|(a, b, neg)| format!("{a}.{b}E{}{b}", if neg { "-" } else { "" })),
        Just("e".to_owned()),
        "[a-z ]{0,10}".prop_map(|s| format!("'{s}'")),
        (0_u32..300, "(mg|kg|mm\\[Hg\\]|%|/min|kg/m2)").prop_map(|(n, u)| format!("{n},{u}")),
        (0_u32..9, 1_u32..99, "[A-Za-z]{1,8}")
            .prop_map(|(v, c, t)| format!("{v}|local::at{c:04}|{t}|")),
        (1_u32..99, "[A-Za-z]{1,8}").prop_map(|(c, t)| format!("local::at{c:04}|{t}|")),
        (1_u32..99).prop_map(|c| format!("ICD10::I{c}")),
        Just("true".to_owned()),
        Just("false".to_owned()),
        (1_u32..99).prop_map(|c| format!("fired($gt{c:04})")),
        (2000_u32..2030, 1_u32..13, 1_u32..29).prop_map(|(y, m, d)| format!("({y}-{m:02}-{d:02})")),
    ]
}

fn expression() -> impl Strategy<Value = String> {
    leaf().prop_recursive(5, 48, 4, |inner| {
        prop_oneof![
            (inner.clone(), "(\\+|-|\\*|/|\\^|&&|\\|\\|)", inner.clone())
                .prop_map(|(a, op, b)| format!("{a} {op} {b}")),
            (inner.clone(), "(==|!=|<|>|<=|>=|is_a|!is_a)", inner.clone())
                .prop_map(|(a, op, b)| format!("({a} {op} {b})")),
            inner.clone().prop_map(|a| format!("({a})")),
            inner.clone().prop_map(|a| format!("!({a})")),
            inner.clone().prop_map(|a| format!("-({a})")),
            inner.clone().prop_map(|a| format!("∀({a})")),
            (
                inner.clone(),
                "(abs|ceil|exp|floor|log|log10|log1p|round|sqrt|sin|cos|max|min|count|sum)"
            )
                .prop_map(|(a, f)| format!("{f}({a})")),
            (1_u32..9999).prop_map(|c| format!("($gt{c:04} == null)")),
        ]
    })
}

proptest! {
    #[test]
    fn printing_then_reading_gives_the_same_tree(text in expression()) {
        let tree = parse_condition(&text).map_err(|e| TestCaseError::fail(format!("{text}: {e}")))?;
        let printed = print_expression(&tree.expression);
        let again = parse_condition(&printed).map_err(|e| TestCaseError::fail(format!("{printed}: {e}")))?;
        prop_assert_eq!(again, tree, "{} printed as {}", text, printed);
    }
}
