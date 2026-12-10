// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The members the patched GDL2 text gives the expression model, compiled
//! and evaluated through `openehr-cds`: the variable attribute and path and
//! `NULL_CONSTANT` (FerroTASK #321), the two-level term bindings (#323), and
//! unary minus, `DATE_CONSTANT` and the template object (#335).

use std::future::Future;

use ferrotask_engine::decision::digest::{DigestKey, KeyRing};
use ferrotask_engine::decision::{
    Actor, ArtefactRef, Automation, AutomationClass, Outcome, Snapshots,
};
use ferrotask_engine::gdl2::compile::fault::Fault;
use ferrotask_engine::gdl2::compile::{CompileError, Context, Source, compile};
use ferrotask_engine::gdl2::evaluate::{
    DataPort, ElementValue, Entry, Evaluated, Evaluation, OutputData, Read, evaluate,
};
use ferrotask_engine::gdl2::program::{Predicate, Program, ReadPlan};
use ferrotask_engine::halt::Halts;
use ferrotask_engine::terminology::mapping::{SystemEntry, SystemMapping};
use ferrotask_testkit::terminology::{FixtureError, FixtureTerminology};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::data_types::quantity::date_time::dv_date::DvDate;
use openehr_rm::v1_1::data_types::quantity::date_time::dv_date_time::DvDateTime;
use openehr_rm::v1_1::data_types::text::dv_coded_text::DvCodedText;
use openehr_rm::v1_1::data_types::text::dv_text::DvText;

use crate::gdl2::build::{
    BOOLEAN, CODED, DATE, DATE_TIME, Definitions, Gdl, NoTemplate, QUANTITY, SCORE, assert, attr,
    bin, call, canonical, compiled, date, dv_quantity, int, local, null, path, phrase, quantity,
    real, set, set_attr, string, un, var,
};

const NPU: &str = "urn:oid:1.2.208.176.2.1";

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

fn entry(uid: &str, elements: Vec<(&str, DataValue)>) -> Entry {
    Entry {
        composition_version_uid: uid.to_owned(),
        elements: elements
            .into_iter()
            .map(|(path, value)| {
                (
                    path.to_owned(),
                    ElementValue {
                        canonical: serde_json::to_vec(&value).unwrap(),
                        value: Some(value),
                        null_flavor: None,
                    },
                )
            })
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

fn dv_date(text: &str) -> DataValue {
    DataValue::DvDate(DvDate {
        normal_status: None,
        normal_range: None,
        other_reference_ranges: None,
        magnitude_status: None,
        accuracy: None,
        value: text.to_owned(),
    })
}

fn dv_date_time(text: &str) -> DataValue {
    DataValue::DvDateTime(DvDateTime {
        normal_status: None,
        normal_range: None,
        other_reference_ranges: None,
        magnitude_status: None,
        accuracy: None,
        value: text.to_owned(),
    })
}

async fn run_with(program: &Program, read: Read, port: &FixtureTerminology) -> Evaluated {
    let keys = KeyRing::new(DigestKey::new("k1", &[7u8; 32]).unwrap());
    let instant = Timestamp::from_second(1_765_324_800)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    evaluate(
        Evaluation {
            program,
            artefact: ArtefactRef {
                id: program.id.clone(),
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
            halts: &NO_HALTS,
        },
        &Data(read),
        port,
    )
    .await
    .unwrap()
}

async fn run(program: &Program, entries: Vec<Entry>) -> Evaluated {
    run_with(program, Read::Entries(entries), &FixtureTerminology::new()).await
}

fn outcome(evaluated: &Evaluated, rule: &str) -> Outcome {
    evaluated
        .record
        .rules
        .iter()
        .find(|r| r.rule == rule)
        .unwrap()
        .outcome
}

async fn faults(gdl: &Gdl) -> Vec<Fault> {
    match compiled(gdl).await {
        Err(CompileError::Refused(diagnostics)) => {
            diagnostics.into_iter().map(|d| d.fault).collect()
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn one_rule(gdl: Gdl, when: openehr_cds::v2_0::expression::expression_item::ExpressionItem) -> Gdl {
    gdl.rule("gt0100", 1, Some(vec![when]), vec![])
}

#[tokio::test]
async fn attributes_compute_a_bmi_rounded_to_its_precision() {
    let program = compiled(
        &Gdl::new()
            .input("gt0001", &[("gt0010", QUANTITY), ("gt0011", SCORE)])
            .output("gt0002", &[("gt0020", QUANTITY)])
            .rule(
                "gt0100",
                1,
                None,
                vec![
                    set_attr("gt0020", "unit", string("kg/m2")),
                    set_attr("gt0020", "precision", int(1)),
                    set_attr(
                        "gt0020",
                        "magnitude",
                        bin(
                            OperatorKind::Division,
                            attr("gt0010", "magnitude"),
                            bin(
                                OperatorKind::Exponent,
                                bin(
                                    OperatorKind::Division,
                                    attr("gt0011", "magnitude"),
                                    real("100.0"),
                                ),
                                int(2),
                            ),
                        ),
                    ),
                ],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(
        &program,
        vec![entry(
            "v1",
            vec![(QUANTITY, q(70.0, "kg")), (SCORE, q(175.0, "cm"))],
        )],
    )
    .await;
    let Some(OutputData::Known(value)) = evaluated.outputs.first().map(|o| o.data.clone()) else {
        panic!("a known BMI");
    };
    let DataValue::DvQuantity(bmi) = *value else {
        panic!("a quantity");
    };
    assert_eq!(
        (22.9_f64.to_bits(), "kg/m2"),
        (bmi.magnitude.to_bits(), bmi.units.as_str())
    );
    assert_eq!(Some(1), bmi.precision);
}

#[tokio::test]
async fn an_attribute_the_bound_type_does_not_admit_is_refused() {
    let base = || Gdl::new().input("gt0001", &[("gt0010", QUANTITY), ("gt0012", BOOLEAN)]);
    let units = one_rule(
        base(),
        bin(
            OperatorKind::Equality,
            attr("gt0010", "units"),
            string("kg"),
        ),
    );
    assert!(
        faults(&units)
            .await
            .iter()
            .any(|f| matches!(f, Fault::Attribute { attribute, .. } if attribute == "units"))
    );
    let magnitude = one_rule(
        base(),
        bin(
            OperatorKind::GreaterThan,
            attr("gt0012", "magnitude"),
            int(0),
        ),
    );
    assert!(
        faults(&magnitude)
            .await
            .iter()
            .any(|f| matches!(f, Fault::Attribute { .. }))
    );
}

#[tokio::test]
async fn null_tests_presence_and_takes_only_equality() {
    let program = compiled(
        &Gdl::new()
            .input("gt0001", &[("gt0010", QUANTITY)])
            .pre(bin(OperatorKind::Equality, var("gt0010"), null()))
            .rule(
                "gt0100",
                1,
                Some(vec![bin(OperatorKind::Inequality, var("gt0010"), null())]),
                vec![],
            ),
    )
    .await
    .unwrap();
    assert!(run(&program, vec![]).await.applies, "absent == null");
    assert!(
        !run(&program, vec![entry("v1", vec![(QUANTITY, q(1.0, "g"))])])
            .await
            .applies
    );
    let arithmetic = one_rule(
        Gdl::new().input("gt0001", &[("gt0010", QUANTITY)]),
        bin(
            OperatorKind::GreaterThan,
            bin(OperatorKind::Addition, attr("gt0010", "magnitude"), null()),
            int(1),
        ),
    );
    assert!(
        faults(&arithmetic)
            .await
            .iter()
            .any(|f| matches!(f, Fault::Operand { .. }))
    );
}

#[tokio::test]
async fn a_date_compares_with_a_date_and_a_date_time_at_date_precision() {
    let program = compiled(
        &Gdl::new()
            .input("gt0001", &[("gt0014", DATE), ("gt0015", DATE_TIME)])
            .rule(
                "gt0100",
                2,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    var("gt0014"),
                    date("2020-01-01"),
                )]),
                vec![],
            )
            .rule(
                "gt0101",
                1,
                Some(vec![bin(
                    OperatorKind::GreaterThanOrEqual,
                    var("gt0015"),
                    date("2021-05-01"),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(
        &program,
        vec![entry(
            "v1",
            vec![
                (DATE, dv_date("2021-05-01")),
                (DATE_TIME, dv_date_time("2021-05-01T08:30:00+02:00")),
            ],
        )],
    )
    .await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0100"));
    assert_eq!(
        Outcome::Fired,
        outcome(&evaluated, "gt0101"),
        "the same day at date precision"
    );
    let string = one_rule(
        Gdl::new().input("gt0001", &[("gt0014", DATE)]),
        bin(
            OperatorKind::Equality,
            date("2020-01-01"),
            string("2020-01-01"),
        ),
    );
    assert!(
        faults(&string)
            .await
            .iter()
            .any(|f| matches!(f, Fault::Operand { .. }))
    );
}

#[tokio::test]
async fn unary_minus_negates_integers_reals_and_quantities_and_keeps_unknown() {
    let minus = |e| un(OperatorKind::UnaryMinus, e);
    let program = compiled(
        &Gdl::new()
            .input("gt0001", &[("gt0010", QUANTITY)])
            .rule(
                "gt0100",
                3,
                Some(vec![bin(
                    OperatorKind::LessThan,
                    minus(var("gt0010")),
                    quantity(-1.0, "g"),
                )]),
                vec![],
            )
            .rule(
                "gt0101",
                2,
                Some(vec![bin(
                    OperatorKind::Equality,
                    minus(int(2)),
                    bin(OperatorKind::Subtraction, int(0), int(2)),
                )]),
                vec![],
            )
            .rule(
                "gt0102",
                1,
                Some(vec![bin(
                    OperatorKind::LessThan,
                    minus(real("0.5")),
                    int(0),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![entry("v1", vec![(QUANTITY, q(2.0, "g"))])]).await;
    for rule in ["gt0100", "gt0101", "gt0102"] {
        assert_eq!(Outcome::Fired, outcome(&evaluated, rule), "{rule}");
    }
    assert_eq!(
        Outcome::Unknown,
        outcome(&run(&program, vec![]).await, "gt0100")
    );
    let boolean = one_rule(
        Gdl::new().input("gt0001", &[("gt0012", BOOLEAN)]),
        bin(OperatorKind::Equality, minus(var("gt0012")), var("gt0012")),
    );
    assert!(
        faults(&boolean)
            .await
            .iter()
            .any(|f| matches!(f, Fault::Operand { .. }))
    );
}

#[tokio::test]
async fn an_empty_quantity_sum_is_zero_in_the_declared_unit() {
    let program = compiled(
        &Gdl::new()
            .input("gt0001", &[("gt0010", QUANTITY)])
            .unit("gt0001", "gt0010", "g")
            .rule(
                "gt0100",
                1,
                Some(vec![bin(
                    OperatorKind::Equality,
                    call(FunctionKind::Sum, vec![var("gt0010")]),
                    quantity(0.0, "g"),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    assert_eq!(
        Outcome::Fired,
        outcome(&run(&program, vec![]).await, "gt0100")
    );
}

#[tokio::test]
async fn a_template_object_that_is_no_json_object_is_refused() {
    let gdl = Gdl::new().template("gt2022", "{\"score\": {$gt0020}}");
    assert!(faults(&gdl).await.contains(&Fault::TemplateObject));
}

/// The CKID analyte binding written with a path operand and two NPU
/// bindings read from the model's two-level term bindings.
fn analyte() -> Gdl {
    Gdl::new()
        .define("gt0052")
        .define("gt0053")
        .binding(
            "gt0001",
            "INPUT",
            &[("gt0010", QUANTITY)],
            vec![assert(bin(
                OperatorKind::IsA,
                path("gt0001", CODED),
                local("gt0052"),
            ))],
        )
        .term_binding("NPU", "gt0052", &["NPU::NPU01796"])
        .term_binding("NPU", "gt0053", &["NPU::NPU23745"])
        .rule(
            "gt0100",
            1,
            Some(vec![bin(
                OperatorKind::GreaterThan,
                var("gt0010"),
                quantity(0.5, "mg/dL"),
            )]),
            vec![],
        )
}

async fn compile_npu(gdl: &Gdl, port: &FixtureTerminology) -> Program {
    let mapping = SystemMapping::deployed(
        Some("test-1"),
        std::collections::BTreeMap::from([("NPU".to_owned(), SystemEntry::new(NPU))]),
    )
    .unwrap();
    let bytes = canonical(gdl);
    let result: Result<Program, CompileError<NoTemplate, FixtureError>> = compile(
        Source {
            canonical: &bytes,
            guideline: &gdl.guideline,
        },
        Context {
            definitions: &Definitions::default(),
            terminology: port,
            mapping: &mapping,
            translate: false,
        },
    )
    .await;
    result.unwrap()
}

#[tokio::test]
async fn a_path_predicate_reads_its_element_and_tests_it_after_the_read() {
    let port = FixtureTerminology::new().with_subsumption(NPU, "NPU01796", "NPU01796");
    let program = compile_npu(&analyte(), &port).await;
    let plan = program.bindings["gt0001"].read.clone().unwrap();
    assert!(plan.select.contains(&CODED.to_owned()));
    assert_eq!(
        vec![Predicate::IsA {
            path: CODED.to_owned(),
            bound: "gt0052".to_owned(),
            negated: false
        }],
        plan.tested
    );
    assert!(
        program.terminology.systems_of("gt0052").is_some(),
        "the binding is read from the model"
    );
    let evaluated = run_with(
        &program,
        Read::Entries(vec![
            entry(
                "v1",
                vec![
                    (QUANTITY, q(0.9, "mg/dL")),
                    (CODED, coded("NPU", "NPU01796")),
                ],
            ),
            entry(
                "v2",
                vec![
                    (QUANTITY, q(9.0, "mg/dL")),
                    (CODED, coded("NPU", "NPU23745")),
                ],
            ),
        ]),
        &port,
    )
    .await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0100"));
}

#[tokio::test]
async fn a_path_outside_its_own_binding_s_predicates_is_refused() {
    let in_rule = one_rule(
        Gdl::new().input("gt0001", &[("gt0010", QUANTITY)]),
        bin(
            OperatorKind::Equality,
            path("gt0001", QUANTITY),
            quantity(1.0, "g"),
        ),
    );
    assert!(faults(&in_rule).await.contains(&Fault::PathOperand));
    let other = Gdl::new().define("gt0052").binding(
        "gt0001",
        "INPUT",
        &[("gt0010", QUANTITY)],
        vec![assert(bin(
            OperatorKind::IsA,
            path("gt0009", CODED),
            local("gt0052"),
        ))],
    );
    assert!(faults(&other).await.contains(&Fault::PathOperand));
    let unresolved = Gdl::new().define("gt0052").binding(
        "gt0001",
        "INPUT",
        &[("gt0010", QUANTITY)],
        vec![assert(bin(
            OperatorKind::IsA,
            path("gt0001", "/data[at0001]/items[at9999]"),
            local("gt0052"),
        ))],
    );
    assert!(
        faults(&unresolved)
            .await
            .iter()
            .any(|f| matches!(f, Fault::UnresolvedPath { .. }))
    );
}

#[tokio::test]
async fn the_last_assignment_stands_whole_or_by_attribute() {
    let program = compiled(
        &Gdl::new()
            .output("gt0002", &[("gt0020", QUANTITY), ("gt0021", SCORE)])
            .rule(
                "gt0100",
                1,
                None,
                vec![
                    set("gt0020", quantity(1.0, "g")),
                    set_attr("gt0020", "magnitude", int(2)),
                    set_attr("gt0021", "magnitude", int(3)),
                    set_attr("gt0021", "unit", string("mg")),
                    set("gt0021", quantity(5.0, "g")),
                ],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(&program, vec![]).await;
    let magnitude = |element: &str| match evaluated
        .outputs
        .iter()
        .find(|o| o.element == element)
        .map(|o| o.data.clone())
    {
        Some(OutputData::Known(value)) => match *value {
            DataValue::DvQuantity(q) => (q.magnitude, q.units),
            _ => panic!("a quantity"),
        },
        other => panic!("a known output, got {other:?}"),
    };
    assert_eq!(
        (2.0, "g".to_owned()),
        magnitude("gt0020"),
        "an attribute updates the whole"
    );
    assert_eq!(
        (5.0, "g".to_owned()),
        magnitude("gt0021"),
        "a whole replaces the attributes"
    );
}

#[tokio::test]
async fn zoneless_date_times_compare_with_each_other_and_not_with_an_instant() {
    let program = compiled(
        &Gdl::new()
            .input("gt0001", &[("gt0015", DATE_TIME), ("gt0014", DATE)])
            .rule(
                "gt0100",
                3,
                Some(vec![bin(
                    OperatorKind::GreaterThanOrEqual,
                    var("gt0015"),
                    var("gt0015"),
                )]),
                vec![],
            )
            .rule(
                "gt0101",
                2,
                Some(vec![bin(
                    OperatorKind::LessThan,
                    var("gt0015"),
                    var("currentDateTime"),
                )]),
                vec![],
            )
            .rule(
                "gt0102",
                1,
                Some(vec![bin(
                    OperatorKind::LessThanOrEqual,
                    var("gt0014"),
                    var("gt0014"),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let evaluated = run(
        &program,
        vec![entry(
            "v1",
            vec![
                (DATE_TIME, dv_date_time("2021-05-01T08:30:00")),
                (DATE, dv_date("2021-05-01")),
            ],
        )],
    )
    .await;
    assert_eq!(Outcome::Fired, outcome(&evaluated, "gt0100"));
    assert_eq!(
        Outcome::Unknown,
        outcome(&evaluated, "gt0101"),
        "a local time against an instant"
    );
    assert_eq!(
        Outcome::Fired,
        outcome(&evaluated, "gt0102"),
        "DV_DATE against DV_DATE"
    );
}

/// No switch is on.
static NO_HALTS: Halts = Halts::none();
