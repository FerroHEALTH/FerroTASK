// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluator (`docs/architecture.md` sections 6.1 to 6.6, FerroTASK
//! #48): one pass by priority, the sequential `when`, Kleene logic with
//! absent and unknown values carried through, aggregates over no entries,
//! uncoded and absent elements, UCUM, `libm`, unknown outputs never handed
//! on, and the decision record of every evaluation.

use std::collections::BTreeSet;
use std::future::Future;

use ferrotask_engine::decision::digest::{DigestKey, KeyRing};
use ferrotask_engine::decision::{
    Actor, ArtefactRef, Automation, AutomationClass, Cause, Outcome, Reason, Snapshots,
};
use ferrotask_engine::gdl2::evaluate::{
    Collected, DataPort, ElementValue, Entry, EvalError, Evaluated, Evaluation, Failure,
    OutputData, Read, evaluate,
};
use ferrotask_engine::gdl2::program::{Program, ReadPlan};
use ferrotask_engine::halt::{Halted, Halts};
use ferrotask_testkit::terminology::{FixtureError, FixtureTerminology};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::data_types::basic::dv_boolean::DvBoolean;
use openehr_rm::v1_1::data_types::text::dv_coded_text::DvCodedText;
use openehr_rm::v1_1::data_types::text::dv_text::{DvText, DvTextData};

use crate::gdl2::build::{
    BOOLEAN, CODED, Gdl, QUANTITY, SCORE, assert, bin, boolean, call, compiled, dv_quantity, int,
    phrase, quantity, real, set, un, use_template, var,
};

/// A test-only URI for NPU, which the FHIR R4 registry does not name.
const NPU: &str = "urn:oid:1.2.208.176.2.1";

/// A data port that answers every read of the one input binding with `0`.
#[derive(Debug, Clone)]
struct Data(Read);

#[derive(Debug, thiserror::Error)]
#[error("the fixture read failed")]
struct ReadFailed;

impl DataPort for Data {
    type Error = ReadFailed;

    fn read(
        &self,
        _ehr_id: &str,
        _plan: &ReadPlan,
    ) -> impl Future<Output = Result<Read, ReadFailed>> + Send {
        std::future::ready(Ok(self.0.clone()))
    }
}

fn element(value: DataValue) -> ElementValue {
    ElementValue {
        canonical: serde_json::to_vec(&value).unwrap(),
        value: Some(value),
        null_flavor: None,
    }
}

fn entry(uid: &str, elements: Vec<(&str, DataValue)>) -> Entry {
    Entry {
        composition_version_uid: uid.to_owned(),
        elements: elements
            .into_iter()
            .map(|(path, value)| (path.to_owned(), element(value)))
            .collect(),
    }
}

fn q(magnitude: f64, units: &str) -> DataValue {
    DataValue::DvQuantity(dv_quantity(magnitude, units))
}

fn coded(terminology: &str, code: &str) -> DataValue {
    DataValue::DvText(DvText::DvCodedText(DvCodedText {
        value: format!("text of {code}"),
        hyperlink: None,
        formatting: None,
        mappings: None,
        language: None,
        encoding: None,
        defining_code: phrase(terminology, code),
    }))
}

fn free_text(text: &str) -> DataValue {
    DataValue::DvText(DvText::DvText(DvTextData {
        value: text.to_owned(),
        hyperlink: None,
        formatting: None,
        mappings: None,
        language: None,
        encoding: None,
    }))
}

fn yes() -> DataValue {
    DataValue::DvBoolean(DvBoolean { value: true })
}

fn instant() -> jiff::ZonedDateTime {
    Timestamp::from_second(1_765_324_800)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC)
}

/// Evaluates `program` over `data` with `terminology`.
async fn run_with<D: DataPort + Sync>(
    program: &Program,
    data: &D,
    terminology: &FixtureTerminology,
) -> Result<Evaluated, EvalError<D::Error, FixtureError>> {
    run_under(program, data, terminology, &NO_HALTS).await
}

/// Evaluates `program` over `data` with `terminology` under `halts`.
async fn run_under<D: DataPort + Sync>(
    program: &Program,
    data: &D,
    terminology: &FixtureTerminology,
    halts: &Halts,
) -> Result<Evaluated, EvalError<D::Error, FixtureError>> {
    let keys = KeyRing::new(DigestKey::new("k1", &[7u8; 32]).unwrap());
    let instant = instant();
    evaluate(
        Evaluation {
            program,
            artefact: ArtefactRef {
                id: "ferrotask_test".to_owned(),
                version_label: "v1".to_owned(),
                content_hash: program.key.artefact.as_str().to_owned(),
            },
            ehr_id: "ehr-under-test",
            instant: &instant,
            keys: &keys,
            snapshots: Snapshots::Off,
            automation: Automation {
                class: AutomationClass::A2a,
                grant: None,
            },
            actor: Actor::Process {
                process: "test".to_owned(),
                approver: "approver".to_owned(),
            },
            halts,
        },
        data,
        terminology,
    )
    .await
}

/// Evaluates over one input binding `gt0001` holding `entries`.
async fn run(program: &Program, entries: Vec<Entry>) -> Evaluated {
    let data = Data(Read::Entries(entries));
    run_with(program, &data, &FixtureTerminology::new())
        .await
        .unwrap()
}

fn input() -> Gdl {
    Gdl::new()
        .input(
            "gt0001",
            &[("gt0010", QUANTITY), ("gt0011", CODED), ("gt0012", BOOLEAN)],
        )
        .output("gt0002", &[("gt0020", SCORE)])
}

fn outcome(evaluated: &Evaluated, rule: &str) -> (Outcome, Reason) {
    let found = evaluated
        .record
        .rules
        .iter()
        .find(|r| r.rule == rule)
        .unwrap_or_else(|| panic!("{rule} is in the record"));
    (found.outcome, found.reason.clone())
}

fn output(evaluated: &Evaluated, element: &str) -> Option<OutputData> {
    evaluated
        .outputs
        .iter()
        .find(|o| o.element == element)
        .map(|o: &Collected| o.data.clone())
}

fn magnitude(data: Option<OutputData>) -> f64 {
    match data {
        Some(OutputData::Known(value)) => match *value {
            DataValue::DvQuantity(q) => q.magnitude,
            _ => panic!("a quantity"),
        },
        other => panic!("a known output, got {other:?}"),
    }
}

/// A data port whose every read fails, so a case that reaches it fails.
#[derive(Debug, Clone, Copy)]
struct Unreadable;

impl DataPort for Unreadable {
    type Error = ReadFailed;

    fn read(
        &self,
        _ehr_id: &str,
        _plan: &ReadPlan,
    ) -> impl Future<Output = Result<Read, ReadFailed>> + Send {
        std::future::ready(Err(ReadFailed))
    }
}

#[tokio::test]
async fn a_halted_artefact_and_the_global_halt_refuse_the_evaluation_before_any_read() {
    let program =
        compiled(&input().rule("gt0100", 1, None, vec![set("gt0020", quantity(1.0, "g"))]))
            .await
            .unwrap();
    let hash = program.key.artefact.as_str().to_owned();
    let terminology = FixtureTerminology::new();
    for (halts, expected) in [
        (Halts::none().with_artefact(hash.clone()), Halted::Artefact),
        (Halts::global(), Halted::Global),
    ] {
        let refused = run_under(&program, &Unreadable, &terminology, &halts)
            .await
            .unwrap_err();
        assert!(
            matches!(refused, EvalError::Halted(halted) if halted == expected),
            "{expected:?}: {refused:?}"
        );
    }
    let other = Halts::none().with_artefact("another artefact's hash");
    let refused = run_under(&program, &Unreadable, &terminology, &other)
        .await
        .unwrap_err();
    assert!(
        matches!(refused, EvalError::Data { .. }),
        "another artefact's halt does not hold this one, which reads: {refused:?}"
    );
    let data = Data(Read::Entries(vec![]));
    run_under(&program, &data, &terminology, &Halts::none())
        .await
        .expect("a released switch evaluates again, with no restart");
}

#[tokio::test]
async fn rules_run_once_by_priority_with_the_gt_code_tie_break() {
    let program = compiled(
        &input()
            .rule("gt0300", 1, None, vec![set("gt0020", quantity(3.0, "g"))])
            .rule("gt0100", 1, None, vec![set("gt0020", quantity(1.0, "g"))])
            .rule("gt0200", 9, None, vec![set("gt0020", quantity(2.0, "g"))]),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    let order: Vec<_> = evaluated
        .record
        .rules
        .iter()
        .map(|r| r.rule.as_str())
        .collect();
    assert_eq!(vec!["gt0200", "gt0100", "gt0300"], order);
    assert_eq!(
        3.0,
        magnitude(output(&evaluated, "gt0020")),
        "the last assignment stands"
    );
}

#[tokio::test]
async fn a_rule_with_no_when_fires_and_a_false_assertion_fires_nothing() {
    let program = compiled(
        &input()
            .rule(
                "gt0100",
                2,
                Some(vec![boolean(false)]),
                vec![set("gt0020", quantity(1.0, "g"))],
            )
            .rule("gt0101", 1, None, vec![]),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(
        (Outcome::NotFired, Reason::False { assertion: 0 }),
        outcome(&evaluated, "gt0100")
    );
    assert_eq!(
        (Outcome::Fired, Reason::NoCondition),
        outcome(&evaluated, "gt0101")
    );
    assert_eq!(None, output(&evaluated, "gt0020"));
}

#[tokio::test]
async fn a_when_reads_the_last_value_an_earlier_rule_assigned() {
    let program = compiled(
        &input()
            .define("gt0030")
            .default_action(crate::gdl2::build::assign("gt0030", int(1)))
            .rule("gt0100", 3, None, vec![set("gt0030", int(2))])
            .rule(
                "gt0101",
                2,
                Some(vec![bin(OperatorKind::Equality, var("gt0030"), int(2))]),
                vec![set("gt0020", quantity(5.0, "g"))],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0101").0);
}

#[tokio::test]
async fn fired_is_true_only_for_an_earlier_rule() {
    let fired = |code: &str| un(OperatorKind::Fired, var(code));
    let program = compiled(
        &input()
            .rule("gt0100", 3, None, vec![])
            .rule(
                "gt0101",
                2,
                Some(vec![
                    fired("gt0100"),
                    un(OperatorKind::Not, fired("gt0101")),
                    un(OperatorKind::Not, fired("gt0102")),
                ]),
                vec![],
            )
            .rule("gt0102", 1, Some(vec![fired("gt0102")]), vec![]),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0101").0);
    assert_eq!(Outcome::NotFired, outcome(&evaluated, "gt0102").0);
}

#[tokio::test]
async fn an_operator_on_an_absent_value_is_unknown_under_kleene() {
    let program = compiled(
        &input()
            .rule(
                "gt0100",
                3,
                Some(vec![un(
                    OperatorKind::Not,
                    bin(
                        OperatorKind::And,
                        boolean(false),
                        bin(OperatorKind::GreaterThan, var("gt0010"), quantity(1.0, "g")),
                    ),
                )]),
                vec![],
            )
            .rule(
                "gt0101",
                2,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    var("gt0010"),
                    quantity(1.0, "g"),
                )]),
                vec![],
            )
            .rule(
                "gt0102",
                1,
                Some(vec![bin(
                    OperatorKind::Or,
                    bin(OperatorKind::GreaterThan, var("gt0010"), quantity(1.0, "g")),
                    boolean(true),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0100").0);
    assert_eq!(
        (
            Outcome::Unknown,
            Reason::Unknown {
                assertion: 0,
                inputs: vec!["gt0010".to_owned()],
                cause: Cause::Binding {
                    binding: "gt0001".to_owned()
                }
            }
        ),
        outcome(&evaluated, "gt0101")
    );
    assert_eq!(
        Outcome::Fired,
        outcome(&evaluated, "gt0102").0,
        "unknown || true is true"
    );
}

#[tokio::test]
async fn an_output_assigned_from_an_absent_value_is_unknown_and_never_handed_on() {
    let program = compiled(&input().rule(
        "gt0100",
        1,
        None,
        vec![set("gt0020", call(FunctionKind::Max, vec![var("gt0010")]))],
    ))
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(
        Some(OutputData::Unknown {
            because_of: Cause::Binding {
                binding: "gt0001".to_owned()
            }
        }),
        output(&evaluated, "gt0020")
    );
    assert!(matches!(
        evaluated.record.outputs.as_slice(),
        [ferrotask_engine::decision::Output {
            value: ferrotask_engine::decision::OutputValue::Unknown { .. },
            ..
        }]
    ));
}

#[tokio::test]
async fn aggregates_over_no_entries_give_zero_counts_and_absent_extremes() {
    let count = |v: &str| call(FunctionKind::Count, vec![var(v)]);
    let program = compiled(
        &input()
            .rule(
                "gt0100",
                2,
                Some(vec![bin(OperatorKind::Equality, count("gt0010"), int(0))]),
                vec![],
            )
            .rule(
                "gt0101",
                1,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    call(FunctionKind::Max, vec![var("gt0010")]),
                    quantity(1.0, "g"),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0100").0);
    assert_eq!(Outcome::Unknown, outcome(&evaluated, "gt0101").0);
}

#[tokio::test]
async fn a_repeated_element_is_ambiguous_outside_an_aggregate() {
    let program = compiled(
        &input()
            .rule(
                "gt0100",
                2,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    var("gt0010"),
                    quantity(1.0, "g"),
                )]),
                vec![],
            )
            .rule(
                "gt0101",
                1,
                Some(vec![bin(
                    OperatorKind::Equality,
                    call(FunctionKind::Count, vec![var("gt0010")]),
                    int(2),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(
        &program,
        vec![
            entry("v2", vec![(QUANTITY, q(2.0, "g"))]),
            entry("v1", vec![(QUANTITY, q(3.0, "g"))]),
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
        outcome(&evaluated, "gt0100")
    );
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0101").0);
}

#[tokio::test]
async fn quantities_compare_by_ucum_and_unknown_when_not_commensurable() {
    let program = compiled(
        &input()
            .rule(
                "gt0100",
                2,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    var("gt0010"),
                    quantity(500.0, "mg"),
                )]),
                vec![],
            )
            .rule(
                "gt0101",
                1,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    var("gt0010"),
                    quantity(1.0, "umol/L"),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![entry("v1", vec![(QUANTITY, q(1.0, "g"))])]).await;
    assert_eq!(
        Outcome::Fired,
        outcome(&evaluated, "gt0100").0,
        "1 g > 500 mg"
    );
    let evaluated = run(
        &program,
        vec![entry("v1", vec![(QUANTITY, q(1.0, "mg/dL"))])],
    )
    .await;
    assert_eq!(
        Outcome::Unknown,
        outcome(&evaluated, "gt0101").0,
        "mg/dL against umol/L"
    );
}

#[tokio::test]
async fn round_out_of_range_is_a_typed_failure() {
    let program = compiled(&input().define("gt0030").rule(
        "gt0100",
        1,
        None,
        vec![set(
            "gt0030",
            call(FunctionKind::Round, vec![real("1.0E19")]),
        )],
    ))
    .await
    .unwrap();
    let data = Data(Read::Entries(Vec::new()));
    let result = run_with(&program, &data, &FixtureTerminology::new()).await;
    assert!(matches!(
        result,
        Err(EvalError::Failure { rule, failure: Failure::Round }) if rule == "gt0100"
    ));
}

#[tokio::test]
async fn transcendental_functions_take_libm_bit_patterns() {
    let program = compiled(
        &input()
            .define("gt0030")
            .rule(
                "gt0100",
                1,
                None,
                vec![set("gt0030", call(FunctionKind::Exp, vec![real("1.0")]))],
            )
            .rule(
                "gt0101",
                0,
                Some(vec![bin(
                    OperatorKind::Equality,
                    var("gt0030"),
                    real("2.7182818284590455"),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(
        0x4005_BF0A_8B14_576A,
        libm::exp(1.0).to_bits(),
        "the pinned libm pattern of exp(1)"
    );
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0101").0);
}

#[tokio::test]
async fn for_all_takes_each_entry_under_kleene_and_no_entry_as_unknown() {
    let below = |limit: f64| {
        un(
            OperatorKind::ForAll,
            bin(OperatorKind::LessThan, var("gt0010"), quantity(limit, "g")),
        )
    };
    let program = compiled(
        &input()
            .rule("gt0100", 2, Some(vec![below(5.0)]), vec![])
            .rule("gt0101", 1, Some(vec![below(2.5)]), vec![]),
    )
    .await
    .unwrap();
    let two = vec![
        entry("v1", vec![(QUANTITY, q(2.0, "g"))]),
        entry("v2", vec![(QUANTITY, q(3.0, "g"))]),
    ];
    let evaluated = run(&program, two).await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0100").0);
    assert_eq!(Outcome::NotFired, outcome(&evaluated, "gt0101").0);
    let evaluated = run(&program, vec![]).await;
    assert_eq!(
        Outcome::Unknown,
        outcome(&evaluated, "gt0100").0,
        "no vacuous true"
    );
    let mixed = vec![
        entry("v1", vec![(QUANTITY, q(2.0, "g"))]),
        entry("v2", vec![(QUANTITY, q(3.0, "mg/dL"))]),
    ];
    assert_eq!(
        Outcome::Unknown,
        outcome(&run(&program, mixed).await, "gt0100").0
    );
}

#[tokio::test]
async fn two_use_template_statements_give_two_renderings_in_order() {
    let program = compiled(
        &input()
            .template("gt2022", "{\"total\": \"{$gt0020}\"}")
            .rule(
                "gt0100",
                1,
                None,
                vec![
                    set("gt0020", quantity(1.0, "g")),
                    use_template("gt2022", vec![]),
                    set("gt0020", quantity(2.0, "g")),
                    use_template("gt2022", vec![]),
                ],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    let texts: Vec<_> = evaluated
        .renderings
        .iter()
        .map(|r| r.text.clone().unwrap())
        .collect();
    assert_eq!(vec!["{\"total\": \"1,g\"}", "{\"total\": \"2,g\"}"], texts);
}

#[tokio::test]
async fn a_pre_condition_that_does_not_hold_leaves_the_guideline_not_applying() {
    let program = compiled(
        &input()
            .pre(bin(OperatorKind::Equality, var("gt0012"), boolean(true)))
            .rule("gt0100", 1, None, vec![set("gt0020", quantity(1.0, "g"))]),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert!(!evaluated.applies);
    assert_eq!(Vec::<Collected>::new(), evaluated.outputs);
    let evaluated = run(&program, vec![entry("v1", vec![(BOOLEAN, yes())])]).await;
    assert!(evaluated.applies);
    assert_eq!(1.0, magnitude(output(&evaluated, "gt0020")));
}

#[tokio::test]
async fn a_cdr_404_makes_the_inputs_absent_and_the_evaluation_completes() {
    let program = compiled(&input().rule(
        "gt0100",
        1,
        Some(vec![bin(
            OperatorKind::Equality,
            call(FunctionKind::Count, vec![var("gt0010")]),
            int(0),
        )]),
        vec![],
    ))
    .await
    .unwrap();
    let data = Data(Read::NotAvailable);
    let evaluated = run_with(&program, &data, &FixtureTerminology::new())
        .await
        .unwrap();
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0100").0);
}

#[tokio::test]
async fn any_read_order_gives_the_same_outputs_and_record() {
    let program = compiled(&input().rule(
        "gt0100",
        1,
        Some(vec![bin(
            OperatorKind::Equality,
            call(FunctionKind::Count, vec![var("gt0010")]),
            int(3),
        )]),
        vec![set("gt0020", call(FunctionKind::Max, vec![var("gt0010")]))],
    ))
    .await
    .unwrap();
    let entries = [
        entry("v1", vec![(QUANTITY, q(2.0, "g"))]),
        entry("v2", vec![(QUANTITY, q(4.0, "g"))]),
        entry("v3", vec![(QUANTITY, q(3.0, "g"))]),
    ];
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut seen = BTreeSet::new();
    for order in orders {
        let evaluated = run(
            &program,
            order.iter().map(|i| entries[*i].clone()).collect(),
        )
        .await;
        seen.insert(serde_json::to_string(&evaluated.record).unwrap());
        assert_eq!(4.0, magnitude(output(&evaluated, "gt0020")));
    }
    assert_eq!(1, seen.len(), "one record for every read order");
}

#[tokio::test]
async fn precision_rounds_the_output_as_it_leaves_the_evaluation() {
    let mut score = dv_quantity(21.25, "kg/m2");
    score.precision = Some(1);
    let constant = openehr_cds::v2_0::expression::expression_item::ExpressionItem::QuantityConstant(
        openehr_cds::v2_0::expression::quantity_constant::QuantityConstant {
            name: "21.25,kg/m2".to_owned(),
            value: score,
        },
    );
    let program = compiled(&input().rule("gt0100", 1, None, vec![set("gt0020", constant)]))
        .await
        .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(
        21.3_f64.to_bits(),
        magnitude(output(&evaluated, "gt0020")).to_bits()
    );
}

#[tokio::test]
async fn sum_over_no_entries_is_zero() {
    let program = compiled(
        &Gdl::new()
            .input("gt0001", &[("gt0013", crate::gdl2::build::COUNT)])
            .rule(
                "gt0100",
                1,
                Some(vec![bin(
                    OperatorKind::Equality,
                    call(FunctionKind::Sum, vec![var("gt0013")]),
                    int(0),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    assert_eq!(
        Outcome::Fired,
        outcome(&run(&program, vec![]).await, "gt0100").0
    );
}

#[tokio::test]
async fn a_max_predicate_keeps_the_greatest_entry_and_the_first_uid_on_a_tie() {
    let program = compiled(
        &Gdl::new()
            .binding(
                "gt0001",
                "INPUT",
                &[("gt0010", QUANTITY), ("gt0012", BOOLEAN)],
                vec![assert(call(FunctionKind::Max, vec![var("gt0010")]))],
            )
            .rule(
                "gt0100",
                1,
                Some(vec![bin(
                    OperatorKind::Equality,
                    var("gt0012"),
                    boolean(true),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let no = DataValue::DvBoolean(DvBoolean { value: false });
    let evaluated = run(
        &program,
        vec![
            entry("v3", vec![(QUANTITY, q(5.0, "g")), (BOOLEAN, no.clone())]),
            entry("v1", vec![(QUANTITY, q(9.0, "g")), (BOOLEAN, yes())]),
            entry("v2", vec![(QUANTITY, q(9000.0, "mg")), (BOOLEAN, no)]),
        ],
    )
    .await;
    assert_eq!(
        Outcome::Fired,
        outcome(&evaluated, "gt0100").0,
        "v1 wins the tie over v2"
    );
}

#[tokio::test]
async fn a_template_local_assignment_holds_only_within_its_rendering() {
    let program = compiled(
        &input()
            .define("gt0040")
            .template("gt2022", "{\"note\": \"{$gt0040}\"}")
            .rule(
                "gt0100",
                1,
                None,
                vec![
                    use_template(
                        "gt2022",
                        vec![crate::gdl2::build::assign(
                            "gt0040",
                            crate::gdl2::build::string("first"),
                        )],
                    ),
                    use_template("gt2022", vec![]),
                ],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(
        Ok("{\"note\": \"first\"}".to_owned()),
        evaluated.renderings[0].text
    );
    assert_eq!(
        Err("gt0040".to_owned()),
        evaluated.renderings[1].text,
        "absent outside it"
    );
}

mod terminology;

#[tokio::test]
async fn a_non_finite_result_is_unknown_and_never_reaches_round() {
    let program = compiled(
        &input()
            .define("gt0030")
            .rule(
                "gt0100",
                2,
                None,
                vec![set(
                    "gt0030",
                    call(
                        FunctionKind::Round,
                        vec![call(FunctionKind::Log, vec![real("-1.0")])],
                    ),
                )],
            )
            .rule(
                "gt0101",
                1,
                Some(vec![bin(OperatorKind::GreaterThan, var("gt0030"), int(5))]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    assert_eq!(
        (
            Outcome::Unknown,
            Reason::Unknown {
                assertion: 0,
                inputs: vec!["gt0030".to_owned()],
                cause: Cause::NonFinite
            }
        ),
        outcome(&evaluated, "gt0101")
    );
}

mod review;

/// No switch is on.
static NO_HALTS: Halts = Halts::none();
