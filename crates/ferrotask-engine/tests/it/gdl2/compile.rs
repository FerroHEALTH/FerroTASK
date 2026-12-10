// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Compile at load (`docs/architecture.md` section 6.8, FerroTASK #46): the
//! key, the OPT resolution, the refusals each with its JSON path, and the
//! read plan that never carries an `is_a`.

use std::collections::BTreeMap;

use ferrotask_engine::gdl2::compile::fault::{Diagnostic, Fault};
use ferrotask_engine::gdl2::compile::{
    CompileError, MAX_ARTEFACT_BYTES, RecheckError, Source, recheck,
};
use ferrotask_engine::gdl2::program::{
    ContentHash, Expr, Origin, Predicate, Program, Relation, Statement,
};
use ferrotask_engine::gdl2::types::{RmType, Ty};
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;

use crate::gdl2::build::{
    BOOLEAN, CODED, COUNT, Definitions, Gdl, QUANTITY, SCORE, TEMPLATE, assert, assign, bin,
    boolean, call, canonical, compile_with, compiled, int, local, opt, quantity, real, set, string,
    un, use_template, var,
};

/// Returns the diagnostics of a refused load.
async fn refused(gdl: &Gdl) -> Vec<Diagnostic> {
    match compiled(gdl).await {
        Err(CompileError::Refused(diagnostics)) => diagnostics,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn base() -> Gdl {
    Gdl::new()
        .input(
            "gt0001",
            &[
                ("gt0010", QUANTITY),
                ("gt0011", CODED),
                ("gt0012", BOOLEAN),
                ("gt0013", COUNT),
            ],
        )
        .output("gt0002", &[("gt0020", SCORE)])
}

async fn program(gdl: &Gdl) -> Program {
    compiled(gdl).await.expect("the guideline compiles")
}

#[tokio::test]
async fn the_program_is_keyed_by_the_artefact_and_every_opt_hash() {
    let gdl = base();
    let program = program(&gdl).await;
    assert_eq!(ContentHash::of(&canonical(&gdl)), program.key.artefact);
    assert_eq!(
        BTreeMap::from([(TEMPLATE.to_owned(), ContentHash::of(opt().as_bytes()))]),
        program.key.templates
    );
    assert_eq!(64, program.key.artefact.as_str().len());
}

#[tokio::test]
async fn each_bound_element_takes_the_types_its_opt_path_admits() {
    let program = program(&base()).await;
    let types = |code: &str| program.variables[code].types.clone();
    assert_eq!(vec![RmType::DvQuantity], types("gt0010"));
    assert_eq!(vec![RmType::DvText, RmType::DvCodedText], types("gt0011"));
    assert_eq!(
        Origin::Input {
            binding: "gt0001".to_owned()
        },
        program.variables["gt0010"].origin
    );
    assert_eq!(
        Origin::Output {
            binding: "gt0002".to_owned()
        },
        program.variables["gt0020"].origin
    );
}

#[tokio::test]
async fn a_restart_reads_the_program_back_with_no_cdr() {
    let program = program(&base().rule(
        "gt0100",
        1,
        Some(vec![bin(
            OperatorKind::GreaterThan,
            var("gt0010"),
            quantity(1.0, "g"),
        )]),
        vec![set("gt0020", quantity(2.0, "g"))],
    ))
    .await;
    let stored = serde_json::to_vec(&program).unwrap();
    let loaded: Program = serde_json::from_slice(&stored).unwrap();
    assert_eq!(program, loaded);
}

#[tokio::test]
async fn an_upload_over_one_mebibyte_is_refused() {
    let gdl = base();
    let bytes = vec![b' '; MAX_ARTEFACT_BYTES + 1];
    let result = ferrotask_engine::gdl2::compile::compile(
        Source {
            canonical: &bytes,
            guideline: &gdl.guideline,
        },
        ferrotask_engine::gdl2::compile::Context {
            definitions: &Definitions::default(),
            terminology: &ferrotask_testkit::terminology::FixtureTerminology::new(),
            mapping: &ferrotask_engine::terminology::mapping::SystemMapping::shipped(),
            translate: false,
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(CompileError::Refused(d)) if matches!(d.as_slice(), [Diagnostic { fault: Fault::TooLarge { .. }, .. }])
    ));
}

#[tokio::test]
async fn a_changed_opt_refuses_the_program_until_it_compiles_again() {
    let gdl = base();
    let program = program(&gdl).await;
    assert!(recheck(&program, &Definitions::default()).await.is_ok());
    let changed = Definitions(BTreeMap::from([(
        TEMPLATE.to_owned(),
        opt().replace("<concept>", "<concept>changed "),
    )]));
    match recheck(&program, &changed).await {
        Err(RecheckError::Changed(found)) => {
            assert_eq!(1, found.len());
            assert_eq!(TEMPLATE, found[0].template_id);
        }
        other => panic!("expected a changed template, got {other:?}"),
    }
    let again = compile_with(&gdl, &changed).await.unwrap();
    assert_eq!(program.key.artefact, again.key.artefact);
    assert_ne!(
        program.key, again.key,
        "a new OPT is a new key, with no grant"
    );
}

#[tokio::test]
async fn one_load_reports_every_diagnostic_with_its_path() {
    let gdl = base()
        .rule("gt0100", 1, Some(vec![var("gt0099")]), vec![])
        .rule("gt0101", 1, None, vec![set("gt0010", quantity(1.0, "g"))]);
    let diagnostics = refused(&gdl).await;
    let paths: Vec<_> = diagnostics.iter().map(|d| d.path.as_str()).collect();
    assert!(
        paths.contains(&"/definition/rules/gt0100/when/0"),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"/definition/rules/gt0101/then/0"),
        "{paths:?}"
    );
}

#[tokio::test]
async fn a_binding_with_no_template_is_refused() {
    let mut gdl = base();
    if let Some(bindings) = gdl.guideline.definition.data_bindings.as_mut() {
        bindings.get_mut("gt0001").unwrap().template_id = None;
    }
    let diagnostics = refused(&gdl).await;
    assert!(
        diagnostics
            .iter()
            .any(|d| d.path == "/definition/data_bindings/gt0001"
                && d.fault
                    == Fault::NoTemplate {
                        binding: "gt0001".to_owned()
                    })
    );
}

#[tokio::test]
async fn a_path_the_opt_does_not_hold_is_refused() {
    let gdl = Gdl::new().input("gt0001", &[("gt0010", "/data[at0001]/items[at9999]")]);
    let diagnostics = refused(&gdl).await;
    assert_eq!(
        vec![Diagnostic {
            path: "/definition/data_bindings/gt0001/elements/gt0010/path".to_owned(),
            fault: Fault::UnresolvedPath {
                element: "gt0010".to_owned()
            }
        }],
        diagnostics
    );
}

#[tokio::test]
async fn an_archetype_the_opt_does_not_hold_is_refused() {
    let mut gdl = base();
    if let Some(bindings) = gdl.guideline.definition.data_bindings.as_mut() {
        bindings.get_mut("gt0001").unwrap().model_id =
            "openEHR-EHR-OBSERVATION.other.v1".to_owned();
    }
    assert!(
        refused(&gdl)
            .await
            .iter()
            .any(|d| matches!(d.fault, Fault::UnknownArchetype { .. }))
    );
}

#[tokio::test]
async fn a_template_the_cdr_does_not_serve_fails_the_load_with_its_id() {
    let result = compile_with(&base(), &Definitions(BTreeMap::new())).await;
    assert!(matches!(
        result,
        Err(CompileError::Definition { template_id, .. }) if template_id == TEMPLATE
    ));
}

#[tokio::test]
async fn then_assigns_input_is_refused() {
    let gdl = base().rule("gt0100", 1, None, vec![set("gt0010", quantity(1.0, "g"))]);
    assert_eq!(
        vec![Diagnostic {
            path: "/definition/rules/gt0100/then/0".to_owned(),
            fault: Fault::ThenAssignsInput {
                rule: "gt0100".to_owned(),
                variable: "gt0010".to_owned()
            }
        }],
        refused(&gdl).await
    );
}

#[tokio::test]
async fn a_default_action_that_assigns_input_is_refused() {
    let gdl = base().default_action(assign("gt0012", boolean(true)));
    assert_eq!(
        vec![Diagnostic {
            path: "/definition/default_actions/0".to_owned(),
            fault: Fault::ThenAssignsInput {
                rule: "default_actions".to_owned(),
                variable: "gt0012".to_owned()
            }
        }],
        refused(&gdl).await
    );
}

#[tokio::test]
async fn when_reads_unassigned_is_refused() {
    let gdl = base()
        .rule(
            "gt0100",
            2,
            Some(vec![bin(
                OperatorKind::GreaterThan,
                var("gt0020"),
                quantity(1.0, "g"),
            )]),
            vec![],
        )
        .rule("gt0101", 1, None, vec![set("gt0020", quantity(2.0, "g"))]);
    assert_eq!(
        vec![Diagnostic {
            path: "/definition/rules/gt0100/when/0".to_owned(),
            fault: Fault::WhenReadsUnassigned {
                rule: "gt0100".to_owned(),
                variable: "gt0020".to_owned()
            }
        }],
        refused(&gdl).await
    );
}

#[tokio::test]
async fn a_when_reads_what_an_earlier_rule_or_a_default_action_assigns() {
    let gdl = base()
        .define("gt0030")
        .default_action(assign("gt0030", int(0)))
        .rule("gt0100", 2, None, vec![set("gt0020", quantity(2.0, "g"))])
        .rule(
            "gt0101",
            1,
            Some(vec![
                bin(OperatorKind::GreaterThan, var("gt0020"), quantity(1.0, "g")),
                bin(OperatorKind::Equality, var("gt0030"), int(0)),
            ]),
            vec![],
        );
    let program = program(&gdl).await;
    assert_eq!(Origin::Internal, program.variables["gt0030"].origin);
    assert_eq!(Some(Ty::Integer), program.locals["gt0030"].whole);
}

#[tokio::test]
async fn equal_priorities_order_by_gt_code_number_after_higher_priorities() {
    let gdl = base()
        .rule("gt0300", 1, None, vec![])
        .rule("gt0050", 1, None, vec![])
        .rule("gt0200", 5, None, vec![])
        .rule("gt0100", 1, None, vec![])
        .rule("gt10000", 1, None, vec![])
        .rule("gt9999", 1, None, vec![]);
    let order: Vec<_> = program(&gdl)
        .await
        .rules
        .iter()
        .map(|r| r.id.clone())
        .collect();
    assert_eq!(
        vec!["gt0200", "gt0050", "gt0100", "gt0300", "gt9999", "gt10000"],
        order,
        "numeric order, which lexical order would break"
    );
}

#[tokio::test]
async fn fired_of_a_rule_loads_and_of_no_rule_is_refused() {
    let fired = |code: &str| un(OperatorKind::Fired, var(code));
    let gdl = base()
        .rule(
            "gt0100",
            2,
            Some(vec![un(OperatorKind::Not, fired("gt0100"))]),
            vec![],
        )
        .rule(
            "gt0101",
            1,
            Some(vec![fired("gt0100"), fired("gt0102")]),
            vec![],
        )
        .rule("gt0102", 0, None, vec![]);
    assert!(
        compiled(&gdl).await.is_ok(),
        "self and later references load"
    );
    let gdl = base().rule("gt0100", 1, Some(vec![fired("gt0999")]), vec![]);
    assert_eq!(
        vec![Fault::FiredUnknownRule {
            code: "gt0999".to_owned()
        }],
        refused(&gdl)
            .await
            .into_iter()
            .map(|d| d.fault)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn for_all_over_two_bindings_is_refused() {
    let gdl = base().input("gt0003", &[("gt0040", QUANTITY)]).rule(
        "gt0100",
        1,
        Some(vec![un(
            OperatorKind::ForAll,
            bin(OperatorKind::LessThan, var("gt0010"), var("gt0040")),
        )]),
        vec![],
    );
    assert!(refused(&gdl).await.iter().any(|d| d.fault
        == Fault::ForAll {
            bindings: vec!["gt0001".to_owned(), "gt0003".to_owned()]
        }));
}

#[tokio::test]
async fn for_all_over_one_binding_loads() {
    let gdl = base().rule(
        "gt0100",
        1,
        Some(vec![un(
            OperatorKind::ForAll,
            bin(OperatorKind::LessThan, var("gt0010"), quantity(5.0, "g")),
        )]),
        vec![],
    );
    let program = program(&gdl).await;
    assert!(matches!(
        program.rules[0].when.as_deref(),
        Some([Expr::ForAll { binding, .. }]) if binding == "gt0001"
    ));
}

#[tokio::test]
async fn a_rule_with_no_when_compiles_with_none() {
    let program = program(&base().rule("gt0100", 1, None, vec![])).await;
    assert_eq!(None, program.rules[0].when);
}

#[tokio::test]
async fn use_template_names_a_template_and_an_unknown_one_is_refused() {
    let gdl = base()
        .template("gt2022", "{\"summary\": \"{$gt0020}\"}")
        .rule("gt0100", 1, None, vec![use_template("gt2022", vec![])]);
    let program = program(&gdl).await;
    assert!(matches!(
        program.rules[0].then.as_slice(),
        [Statement::UseTemplate { template, .. }] if template == "gt2022"
    ));
    let gdl = base().rule("gt0100", 1, None, vec![use_template("gt2023", vec![])]);
    assert!(refused(&gdl).await.iter().any(|d| d.fault
        == Fault::UnknownTemplate {
            template: "gt2023".to_owned()
        }));
}

#[tokio::test]
async fn an_assertion_in_then_is_refused() {
    let gdl = base().rule(
        "gt0100",
        1,
        None,
        vec![openehr_cds::v2_0::expression::statement::Statement::Assertion(assert(boolean(true)))],
    );
    assert!(
        refused(&gdl)
            .await
            .iter()
            .any(|d| d.fault == Fault::AssertionInThen)
    );
}

#[tokio::test]
async fn an_undefined_gt_code_is_refused() {
    let mut gdl = base().rule("gt0100", 1, None, vec![]);
    if let Some(terms) = gdl.guideline.ontology.term_definitions.get_mut("en") {
        terms.terms.remove("gt0100");
    }
    assert!(refused(&gdl).await.iter().any(|d| d.fault
        == Fault::UndefinedCode {
            code: "gt0100".to_owned()
        }));
}

#[tokio::test]
async fn an_assertion_that_is_not_boolean_is_refused() {
    let gdl = base().rule("gt0100", 1, Some(vec![int(1)]), vec![]);
    assert!(refused(&gdl).await.iter().any(|d| d.fault
        == Fault::NotBoolean {
            found: "Integer".to_owned()
        }));
}

#[tokio::test]
async fn an_operand_of_the_wrong_type_is_refused() {
    let gdl = base().rule(
        "gt0100",
        1,
        Some(vec![bin(
            OperatorKind::GreaterThan,
            var("gt0010"),
            string("heavy"),
        )]),
        vec![],
    );
    assert!(
        refused(&gdl)
            .await
            .iter()
            .any(|d| matches!(d.fault, Fault::Operand { .. }))
    );
}

#[tokio::test]
async fn an_unknown_function_is_refused() {
    let gdl = base().rule(
        "gt0100",
        1,
        Some(vec![bin(
            OperatorKind::GreaterThan,
            call(FunctionKind::Other("tan".to_owned()), vec![real("1.0")]),
            int(0),
        )]),
        vec![],
    );
    assert!(refused(&gdl).await.iter().any(|d| d.fault
        == Fault::UnknownFunction {
            function: "tan".to_owned()
        }));
}

#[tokio::test]
async fn an_aggregate_of_a_non_input_is_refused() {
    let gdl = base()
        .rule("gt0100", 2, None, vec![set("gt0020", quantity(1.0, "g"))])
        .rule(
            "gt0101",
            1,
            Some(vec![bin(
                OperatorKind::Equality,
                call(FunctionKind::Count, vec![var("gt0020")]),
                int(0),
            )]),
            vec![],
        );
    assert!(refused(&gdl).await.iter().any(|d| d.fault
        == Fault::AggregateOperand {
            function: "count".to_owned()
        }));
}

#[tokio::test]
async fn is_a_takes_a_bound_text_element_and_a_local_code() {
    let gdl = base()
        .define("gt0052")
        .term_binding("SNOMED-CT", "gt0052", &["SNOMED-CT::372862008"])
        .rule(
            "gt0100",
            1,
            Some(vec![bin(
                OperatorKind::IsNotA,
                var("gt0011"),
                local("gt0052"),
            )]),
            vec![],
        );
    let program = program(&gdl).await;
    assert!(matches!(
        program.rules[0].when.as_deref(),
        Some([Expr::IsA { variable, bound, negated: true }]) if variable == "gt0011" && bound == "gt0052"
    ));
    let gdl = base().define("gt0052").rule(
        "gt0100",
        1,
        Some(vec![bin(OperatorKind::IsA, var("gt0010"), local("gt0052"))]),
        vec![],
    );
    assert!(
        refused(&gdl)
            .await
            .iter()
            .any(|d| d.fault == Fault::IsAOperand)
    );
}

#[tokio::test]
async fn an_is_a_predicate_stays_out_of_the_read_and_selects_its_element() {
    let gdl = base()
        .define("gt0052")
        .term_binding("SNOMED-CT", "gt0052", &["SNOMED-CT::372862008"])
        .binding(
            "gt0003",
            "INPUT",
            &[("gt0040", QUANTITY), ("gt0041", CODED)],
            vec![
                assert(bin(OperatorKind::IsA, var("gt0041"), local("gt0052"))),
                assert(bin(
                    OperatorKind::GreaterThan,
                    var("gt0040"),
                    quantity(0.0, "mg/dL"),
                )),
                assert(call(FunctionKind::Max, vec![var("gt0040")])),
            ],
        );
    let program = program(&gdl).await;
    let plan = program.bindings["gt0003"].read.clone().unwrap();
    assert!(
        plan.select.contains(&CODED.to_owned()),
        "the tested element is read"
    );
    assert!(
        plan.filter.iter().all(|p| matches!(
            p,
            Predicate::Compare {
                operator: Relation::Greater,
                ..
            }
        )),
        "no is_a in the read: {:?}",
        plan.filter
    );
    assert_eq!(
        vec![Predicate::IsA {
            path: CODED.to_owned(),
            bound: "gt0052".to_owned(),
            negated: false
        }],
        plan.tested
    );
    assert_eq!(
        Some(Predicate::Extreme {
            path: QUANTITY.to_owned(),
            greatest: true
        }),
        plan.extreme
    );
}

#[tokio::test]
async fn a_real_literal_keeps_the_nearest_binary64() {
    let gdl = base().rule(
        "gt0100",
        1,
        Some(vec![bin(
            OperatorKind::LessThan,
            real("2.72399E-4"),
            real("0.1"),
        )]),
        vec![],
    );
    let program = program(&gdl).await;
    let Some([Expr::Relation { left, .. }]) = program.rules[0].when.as_deref() else {
        panic!("one relation");
    };
    assert!(matches!(
        left.as_ref(),
        Expr::Constant { value: ferrotask_engine::gdl2::program::Constant::Real(v) }
            if v.to_bits() == 2.72399E-4_f64.to_bits()
    ));
}

#[tokio::test]
async fn a_pre_condition_reads_inputs_only() {
    let ok = base().pre(bin(OperatorKind::Equality, var("gt0012"), boolean(true)));
    assert_eq!(1, program(&ok).await.pre_conditions.len());
    let gdl = base()
        .rule("gt0100", 1, None, vec![set("gt0020", quantity(1.0, "g"))])
        .pre(bin(
            OperatorKind::GreaterThan,
            var("gt0020"),
            quantity(1.0, "g"),
        ));
    assert!(
        refused(&gdl)
            .await
            .iter()
            .any(|d| d.path == "/definition/pre_conditions/0"
                && d.fault
                    == Fault::WhenReadsUnassigned {
                        rule: "pre_conditions".to_owned(),
                        variable: "gt0020".to_owned()
                    })
    );
}

#[tokio::test]
async fn an_is_a_whose_gt_code_no_term_binding_binds_is_refused() {
    let gdl = base().define("gt0052").rule(
        "gt0100",
        1,
        Some(vec![bin(OperatorKind::IsA, var("gt0011"), local("gt0052"))]),
        vec![],
    );
    assert!(
        refused(&gdl)
            .await
            .iter()
            .any(|d| d.path == "/ontology/term_bindings"
                && d.fault
                    == Fault::IsAWithoutBinding {
                        code: "gt0052".to_owned()
                    })
    );
}

#[tokio::test]
async fn a_template_mention_with_an_unknown_or_foreign_attribute_is_refused() {
    let unknown = base().template("gt2022", "{\"unit\": \"{$gt0010.units}\"}");
    assert!(
        refused(&unknown)
            .await
            .iter()
            .any(|d| d.path == "/definition/templates/gt2022/object"
                && matches!(&d.fault, Fault::Attribute { attribute, .. } if attribute == "units"))
    );
    let foreign = base().template("gt2022", "{\"code\": \"{$gt0010.code}\"}");
    assert!(
        refused(&foreign)
            .await
            .iter()
            .any(|d| matches!(&d.fault, Fault::Attribute { attribute, .. } if attribute == "code"))
    );
    let fine = base().template("gt2022", "{\"unit\": \"{$gt0010.unit}\"}");
    assert!(compiled(&fine).await.is_ok());
}
