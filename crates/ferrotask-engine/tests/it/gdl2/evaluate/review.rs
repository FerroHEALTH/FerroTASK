// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluator cases of the second code review: every assignment the
//! compiler admits commits a value, the RM's `precision` of -1, the root
//! cause of an unknown output, rendered values escaped, order-free Kleene,
//! and what the record states of skipped and ambiguous reads.

use std::error::Error as _;

use ferrotask_engine::decision::{Cause, Outcome, Reason, TerminologyNote};
use ferrotask_engine::gdl2::evaluate::{EvalError, Failure, OutputData, Read};
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::data_types::text::dv_text::DvText;

use super::{coded, entry, free_text, input, outcome, output, q, run};
use crate::gdl2::build::{
    BOOLEAN, CODED, COUNT, Gdl, QUANTITY, TEXT, bin, boolean, call, compiled, dv_quantity, local,
    quantity, set, string, use_template, var,
};

#[tokio::test]
async fn every_assignment_the_compiler_admits_commits_a_value() {
    let program = compiled(
        &Gdl::new()
            .define("gt0052")
            .input("gt0001", &[("gt0010", QUANTITY)])
            .output(
                "gt0002",
                &[
                    ("gt0021", COUNT),
                    ("gt0022", BOOLEAN),
                    ("gt0023", TEXT),
                    ("gt0024", CODED),
                ],
            )
            .rule(
                "gt0100",
                1,
                None,
                vec![
                    set("gt0021", call(FunctionKind::Count, vec![var("gt0010")])),
                    set("gt0022", boolean(true)),
                    set("gt0023", string("a note")),
                    set("gt0024", local("gt0052")),
                ],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![entry("v1", vec![(QUANTITY, q(1.0, "g"))])]).await;
    let known = |element: &str| match output(&evaluated, element) {
        Some(OutputData::Known(value)) => *value,
        other => panic!("{element} is known, got {other:?}"),
    };
    assert!(matches!(known("gt0021"), DataValue::DvCount(c) if c.magnitude == 1));
    assert!(matches!(known("gt0022"), DataValue::DvBoolean(b) if b.value));
    assert!(matches!(known("gt0023"), DataValue::DvText(DvText::DvText(t)) if t.value == "a note"));
    assert!(matches!(
        known("gt0024"),
        DataValue::DvText(DvText::DvCodedText(c)) if c.defining_code.code_string == "gt0052"
    ));
}

#[tokio::test]
async fn a_quantity_whose_precision_is_minus_one_has_no_limit() {
    let program = compiled(&input().rule("gt0100", 1, None, vec![set("gt0020", var("gt0010"))]))
        .await
        .unwrap();
    let mut unlimited = dv_quantity(1.234_567, "g");
    unlimited.precision = Some(-1);
    let evaluated = run(
        &program,
        vec![entry(
            "v1",
            vec![(QUANTITY, DataValue::DvQuantity(unlimited))],
        )],
    )
    .await;
    match output(&evaluated, "gt0020") {
        Some(OutputData::Known(value)) => match *value {
            DataValue::DvQuantity(q) => {
                assert_eq!(
                    (1.234_567_f64.to_bits(), Some(-1)),
                    (q.magnitude.to_bits(), q.precision)
                );
            }
            _ => panic!("a quantity"),
        },
        other => panic!("a known output, got {other:?}"),
    }
}

#[tokio::test]
async fn an_unknown_output_names_the_binding_that_made_it_so() {
    let program = compiled(
        &Gdl::new()
            .input("gt0001", &[("gt0010", QUANTITY)])
            .output("gt0002", &[("gt0022", BOOLEAN)])
            .rule(
                "gt0100",
                1,
                None,
                vec![set(
                    "gt0022",
                    bin(OperatorKind::GreaterThan, var("gt0010"), quantity(1.0, "g")),
                )],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(
        Some(OutputData::Unknown {
            because_of: Cause::Binding {
                binding: "gt0001".to_owned()
            }
        }),
        output(&evaluated, "gt0022")
    );
}

#[tokio::test]
async fn a_rendered_value_is_escaped_inside_its_json_string() {
    let program = compiled(
        &input()
            .template("gt2022", "{\"note\": \"{$gt0011}\"}")
            .rule("gt0100", 1, None, vec![use_template("gt2022", vec![])]),
    )
    .await
    .unwrap();
    let evaluated = run(
        &program,
        vec![entry(
            "v1",
            vec![(CODED, free_text("say \"hi\", \\ \"x\": 1"))],
        )],
    )
    .await;
    let text = evaluated.renderings[0].text.clone().unwrap();
    let parsed: std::collections::BTreeMap<String, String> = serde_json::from_str(&text).unwrap();
    assert_eq!(
        Some(&"say \"hi\", \\ \"x\": 1".to_owned()),
        parsed.get("note")
    );
    assert_eq!(1, parsed.len(), "the value adds no member");
}

#[tokio::test]
async fn kleene_and_records_the_same_outcome_in_either_operand_order() {
    let repeated = || bin(OperatorKind::GreaterThan, var("gt0010"), quantity(1.0, "g"));
    let program = compiled(
        &input()
            .rule(
                "gt0100",
                2,
                Some(vec![bin(OperatorKind::And, repeated(), boolean(false))]),
                vec![],
            )
            .rule(
                "gt0101",
                1,
                Some(vec![bin(OperatorKind::And, boolean(false), repeated())]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let two = vec![
        entry("v1", vec![(QUANTITY, q(2.0, "g"))]),
        entry("v2", vec![(QUANTITY, q(3.0, "g"))]),
    ];
    let evaluated = run(&program, two).await;
    assert_eq!(outcome(&evaluated, "gt0100"), outcome(&evaluated, "gt0101"));
    assert_eq!(Outcome::NotFired, outcome(&evaluated, "gt0100").0);
}

#[tokio::test]
async fn an_aggregate_records_each_entry_it_skips_for_an_absent_element() {
    let program = compiled(&input().rule(
        "gt0100",
        1,
        Some(vec![bin(
            OperatorKind::Equality,
            call(FunctionKind::Count, vec![var("gt0010")]),
            crate::gdl2::build::int(1),
        )]),
        vec![],
    ))
    .await
    .unwrap();
    let evaluated = run(
        &program,
        vec![
            entry("v1", vec![(QUANTITY, q(2.0, "g"))]),
            entry("v2", vec![(CODED, coded("LOINC", "2160-0"))]),
        ],
    )
    .await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0100").0);
    assert!(evaluated.record.notes.iter().any(|n| matches!(
        n,
        TerminologyNote::Skipped { binding, entry } if binding == "gt0001" && entry.composition_version_uid == "v2"
    )));
}

#[tokio::test]
async fn an_ambiguous_read_in_a_then_is_recorded_with_its_count() {
    let program = compiled(&input().rule("gt0100", 1, None, vec![set("gt0020", var("gt0010"))]))
        .await
        .unwrap();
    let evaluated = run(
        &program,
        vec![
            entry("v1", vec![(QUANTITY, q(2.0, "g"))]),
            entry("v2", vec![(QUANTITY, q(3.0, "g"))]),
        ],
    )
    .await;
    assert_eq!(
        (
            Outcome::Ambiguous,
            Reason::Ambiguous {
                binding: "gt0001".to_owned(),
                entries: 2
            }
        ),
        outcome(&evaluated, "gt0100/then")
    );
}

#[tokio::test]
async fn a_failure_carries_its_cause() {
    let program = compiled(&input().define("gt0030").rule(
        "gt0100",
        1,
        None,
        vec![set(
            "gt0030",
            call(
                FunctionKind::Round,
                vec![crate::gdl2::build::real("1.0E19")],
            ),
        )],
    ))
    .await
    .unwrap();
    let data = super::Data(Read::Entries(Vec::new()));
    let error = super::run_with(
        &program,
        &data,
        &ferrotask_testkit::terminology::FixtureTerminology::new(),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        EvalError::Failure {
            failure: Failure::Round,
            ..
        }
    ));
    let source = error.source().map(ToString::to_string);
    assert_eq!(Some(Failure::Round.to_string()), source);
}
