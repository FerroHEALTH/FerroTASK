// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The terminology cases of the evaluator (`docs/architecture.md` section
//! 5.4): the CKID analyte binding and the warfarin `!is_a`.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::decision::{Outcome, TerminologyNote};
use ferrotask_engine::gdl2::evaluate::{Collected, EvalError, Read};
use ferrotask_engine::gdl2::program::Program;
use ferrotask_engine::terminology::compile::{TermBindings, compile};
use ferrotask_engine::terminology::evaluate::Missing;
use ferrotask_engine::terminology::mapping::{SystemEntry, SystemMapping};
use ferrotask_testkit::terminology::{Call, Failing, FixtureTerminology};
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;

use super::{Data, NPU, coded, entry, free_text, input, outcome, q, run_with};
use crate::gdl2::build::{
    CODED, Gdl, QUANTITY, assert, bin, call, compiled, int, local, quantity, set, var,
};

/// The CKID shape: an analyte binding whose `is_a` predicate selects the
/// creatinine entry, with NPU configured.
async fn analyte(port: &FixtureTerminology) -> Program {
    let mut program = compiled(
        &Gdl::new()
            .define("gt0052")
            .binding(
                "gt0001",
                "INPUT",
                &[("gt0010", QUANTITY), ("gt0011", CODED)],
                vec![assert(bin(
                    OperatorKind::IsA,
                    var("gt0011"),
                    local("gt0052"),
                ))],
            )
            .rule(
                "gt0100",
                2,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    var("gt0010"),
                    quantity(0.5, "mg/dL"),
                )]),
                vec![],
            )
            .rule(
                "gt0101",
                1,
                Some(vec![bin(
                    OperatorKind::Equality,
                    call(FunctionKind::Count, vec![var("gt0010")]),
                    int(0),
                )]),
                vec![],
            ),
    )
    .await
    .unwrap();
    let mapping = SystemMapping::deployed(
        Some("test-1"),
        BTreeMap::from([("NPU".to_owned(), SystemEntry::new(NPU))]),
    )
    .unwrap();
    let bindings = TermBindings::new().with(
        "NPU",
        "gt0052",
        vec!["NPU::NPU01796".to_owned()],
        "/ontology/term_bindings/NPU/bindings/gt0052/codes",
    );
    program.terminology = compile(
        &bindings,
        &BTreeSet::from(["gt0052".to_owned()]),
        &mapping,
        false,
        port,
    )
    .await
    .unwrap();
    program
}

#[tokio::test]
async fn the_creatinine_entry_is_kept_and_another_analyte_dropped() {
    let port = FixtureTerminology::new().with_subsumption(NPU, "NPU01796", "NPU01796");
    let program = analyte(&port).await;
    let data = Data(Read::Entries(vec![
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
    ]));
    let evaluated = run_with(&program, &data, &port).await.unwrap();
    assert_eq!(
        Outcome::Fired,
        outcome(&evaluated, "gt0100").0,
        "one creatinine entry, not ambiguous"
    );
}

#[tokio::test]
async fn a_loinc_analyte_makes_the_creatinine_variable_unknown() {
    let port = FixtureTerminology::new();
    let program = analyte(&port).await;
    let data = Data(Read::Entries(vec![entry(
        "v1",
        vec![
            (QUANTITY, q(0.9, "mg/dL")),
            (CODED, coded("LOINC", "2160-0")),
        ],
    )]));
    let evaluated = run_with(&program, &data, &port).await.unwrap();
    assert_eq!(Outcome::Unknown, outcome(&evaluated, "gt0100").0);
    assert_eq!(
        Outcome::Unknown,
        outcome(&evaluated, "gt0101").0,
        "count over an unknown binding"
    );
    assert_eq!(
        Vec::<Call>::new(),
        port.calls(),
        "no call for another terminology"
    );
    assert!(evaluated.record.notes.iter().any(
        |n| matches!(n, TerminologyNote::UnknownEntry { binding, .. } if binding == "gt0001")
    ));
}

#[tokio::test]
async fn a_free_text_creatinine_entry_is_excluded_counted_and_named() {
    let port = FixtureTerminology::new();
    let program = analyte(&port).await;
    let data = Data(Read::Entries(vec![entry(
        "v1",
        vec![
            (QUANTITY, q(0.9, "mg/dL")),
            (CODED, free_text("Creatinine")),
        ],
    )]));
    let evaluated = run_with(&program, &data, &port).await.unwrap();
    assert_eq!(
        Outcome::Fired,
        outcome(&evaluated, "gt0101").0,
        "count gives 0"
    );
    assert_eq!(
        1,
        evaluated.record.excluded("gt0001", Missing::Uncoded),
        "1 uncoded entry excluded"
    );
    assert_eq!(
        1,
        evaluated
            .tally
            .missing(&program.id, "gt0001", Missing::Uncoded)
    );
    assert_eq!(Vec::<Call>::new(), port.calls());
}

#[tokio::test]
async fn a_failed_subsumes_call_fails_the_evaluation() {
    let port = FixtureTerminology::new().failing(Failing::Subsumes);
    let program = analyte(&FixtureTerminology::new()).await;
    let data = Data(Read::Entries(vec![entry(
        "v1",
        vec![
            (QUANTITY, q(0.9, "mg/dL")),
            (CODED, coded("NPU", "NPU01796")),
        ],
    )]));
    assert!(matches!(
        run_with(&program, &data, &port).await,
        Err(EvalError::Terminology(_))
    ));
}

#[tokio::test]
async fn not_is_a_on_free_text_warfarin_is_unknown_with_no_call() {
    let port = FixtureTerminology::new();
    let mut program = compiled(&input().define("gt0052").rule(
        "gt0100",
        1,
        Some(vec![bin(
            OperatorKind::IsNotA,
            var("gt0011"),
            local("gt0052"),
        )]),
        vec![],
    ))
    .await
    .unwrap();
    let mapping = SystemMapping::shipped();
    program.terminology = compile(
        &TermBindings::new().with(
            "SNOMED-CT",
            "gt0052",
            vec!["SNOMED-CT::372862008".to_owned()],
            "/ontology/term_bindings/SNOMED-CT/bindings/gt0052/codes",
        ),
        &BTreeSet::from(["gt0052".to_owned()]),
        &mapping,
        false,
        &port,
    )
    .await
    .unwrap();
    for entries in [
        vec![entry("v1", vec![(CODED, free_text("warfarin"))])],
        vec![],
    ] {
        let data = Data(Read::Entries(entries));
        let evaluated = run_with(&program, &data, &port).await.unwrap();
        assert_eq!(Outcome::Unknown, outcome(&evaluated, "gt0100").0);
        assert!(evaluated.record.notes.iter().any(|n| matches!(n, TerminologyNote::Condition { rule, missing: Some(_), .. } if rule == "gt0100")));
    }
    assert_eq!(Vec::<Call>::new(), port.calls());
}
#[tokio::test]
async fn an_is_a_pre_condition_on_free_text_leaves_the_guideline_not_applying() {
    let port = FixtureTerminology::new();
    let mut program = compiled(
        &input()
            .define("gt0052")
            .pre(bin(OperatorKind::IsA, var("gt0011"), local("gt0052")))
            .rule("gt0100", 1, None, vec![set("gt0020", quantity(1.0, "g"))]),
    )
    .await
    .unwrap();
    program.terminology = compile(
        &TermBindings::new().with(
            "SNOMED-CT",
            "gt0052",
            vec!["SNOMED-CT::372862008".to_owned()],
            "/ontology/term_bindings/SNOMED-CT/bindings/gt0052/codes",
        ),
        &BTreeSet::from(["gt0052".to_owned()]),
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await
    .unwrap();
    let data = Data(Read::Entries(vec![entry(
        "v1",
        vec![(CODED, free_text("warfarin"))],
    )]));
    let evaluated = run_with(&program, &data, &port).await.unwrap();
    assert!(!evaluated.applies);
    assert_eq!(Outcome::Unknown, outcome(&evaluated, "pre_conditions/0").0);
    assert_eq!(Vec::<Collected>::new(), evaluated.outputs);
}
