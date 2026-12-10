// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The GDL2 expression grammar (`docs/architecture.md` section 5.2): every
//! admitted form read into the `openehr-cds` classes and written back, and
//! every refused form refused with its offset.

use ferrotask_gdl2::expression::error::ExpressionErrorKind;
use ferrotask_gdl2::expression::print::{print_expression, print_statement};
use ferrotask_gdl2::expression::{
    parse_action, parse_assignment, parse_condition, parse_predicate,
};
use openehr_cds::v2_0::expression::expression_item::ExpressionItem;
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_cds::v2_0::expression::statement::Statement;

#[expect(
    clippy::panic,
    reason = "a test helper: the panic is the failing assertion"
)]
fn condition(text: &str) -> ExpressionItem {
    parse_condition(text)
        .unwrap_or_else(|e| panic!("{text:?} should parse: {e}"))
        .expression
}

#[expect(
    clippy::panic,
    reason = "a test helper: the panic is the failing assertion"
)]
fn refused(text: &str) -> ExpressionErrorKind {
    parse_condition(text)
        .err()
        .unwrap_or_else(|| panic!("{text:?} should be refused"))
        .kind()
        .clone()
}

#[expect(
    clippy::panic,
    reason = "a test helper: the panic is the failing assertion"
)]
fn binary(item: ExpressionItem) -> (OperatorKind, ExpressionItem, ExpressionItem) {
    match item {
        ExpressionItem::BinaryOperator(b) => (b.operator, *b.left, *b.right),
        other => panic!("expected a binary operator, got {other:?}"),
    }
}

// GDL2 §4.3.3 writes `$gt0003|BMI|.precision = 1`: the label is the name and
// the suffix the attribute (FerroTASK #321).
#[test]
fn a_variable_carries_its_label_as_name_and_its_suffix_as_attribute() {
    let ExpressionItem::Variable(v) = condition("$gt0003|BMI|.magnitude") else {
        panic!("expected a variable");
    };
    assert_eq!(v.code, "gt0003");
    assert_eq!(v.name, "BMI");
    assert_eq!(v.attribute.as_deref(), Some("magnitude"));
    assert_eq!(v.path, None);
}

#[test]
fn current_date_time_is_a_variable() {
    let ExpressionItem::Variable(v) = condition("$currentDateTime.year") else {
        panic!("expected a variable");
    };
    assert_eq!(v.code, "currentDateTime");
    assert_eq!(v.attribute.as_deref(), Some("year"));
}

// GDL2 §4.3.3, QRISK2: a decimal literal is a REAL_CONSTANT named as written
// and valued at the nearest binary64 (FerroTASK #123).
#[test]
fn a_decimal_literal_is_a_real_constant_named_as_written() {
    let ExpressionItem::RealConstant(r) = condition("0.2119377108760385200000000") else {
        panic!("expected a real constant");
    };
    assert_eq!(r.name, "0.2119377108760385200000000");
    assert_eq!(r.value.to_bits(), 0.211_937_710_876_038_52_f64.to_bits());
}

#[test]
fn an_exponent_literal_is_a_real_constant() {
    for (text, value) in [("2.72399E-4", 2.72399e-4_f64), ("1.0E-6", 1.0e-6)] {
        let ExpressionItem::RealConstant(r) = condition(text) else {
            panic!("{text} should be a real constant");
        };
        assert_eq!(r.name, text);
        assert_eq!(r.value.to_bits(), value.to_bits(), "{text}");
    }
}

#[test]
fn an_integer_literal_is_an_integer_constant() {
    let ExpressionItem::IntegerConstant(i) = condition("100") else {
        panic!("expected an integer constant");
    };
    assert_eq!(i.value, 100);
}

#[test]
fn an_integer_beyond_the_integer_range_is_refused() {
    assert_eq!(
        refused("2147483648"),
        ExpressionErrorKind::IntegerOutOfRange
    );
}

#[test]
fn multiplication_binds_tighter_than_addition() {
    let item = condition("$gt0001 + $gt0002 * 2");
    let (op, _, right) = binary(item);
    assert_eq!(op, OperatorKind::Addition);
    assert_eq!(binary(right).0, OperatorKind::Multiplication);
}

#[test]
fn exponent_groups_to_the_right() {
    let item = condition("2 ^ 3 ^ 2");
    let (op, left, right) = binary(item);
    assert_eq!(op, OperatorKind::Exponent);
    assert!(matches!(left, ExpressionItem::IntegerConstant(_)));
    assert_eq!(binary(right).0, OperatorKind::Exponent);
}

#[test]
fn subtraction_groups_to_the_left() {
    let item = condition("10 - 3 - 2");
    let (_, left, right) = binary(item);
    assert_eq!(binary(left).0, OperatorKind::Subtraction);
    assert!(matches!(right, ExpressionItem::IntegerConstant(_)));
}

#[test]
fn and_binds_tighter_than_or() {
    let item = condition("$gt0001 == 1 || $gt0002 == 2 && $gt0003 == 3");
    let (op, _, right) = binary(item);
    assert_eq!(op, OperatorKind::Or);
    assert_eq!(binary(right).0, OperatorKind::And);
}

#[test]
fn a_comparison_does_not_chain() {
    assert_eq!(
        refused("1 < $gt0001 < 3"),
        ExpressionErrorKind::UnexpectedToken
    );
}

#[test]
fn coded_text_ordinal_and_code_phrase_constants_read() {
    let (_, _, right) = binary(condition("$gt0009 != 1|local::at0028|Present|"));
    let ExpressionItem::OrdinalConstant(o) = right else {
        panic!("expected an ordinal");
    };
    assert_eq!(o.value.value, 1);
    assert_eq!(o.value.symbol.defining_code.code_string, "at0028");
    assert_eq!(o.value.symbol.value, "Present");

    let (op, _, right) = binary(condition("$gt0107 is_a local::gt0105|Atrial fibrillation|"));
    assert_eq!(op, OperatorKind::IsA);
    assert!(matches!(right, ExpressionItem::CodedTextConstant(_)));

    let (op, _, right) = binary(condition("$gt0107 !is_a ICD10::I48"));
    assert_eq!(op, OperatorKind::IsNotA);
    assert!(matches!(right, ExpressionItem::CodePhraseConstant(_)));
}

#[test]
fn a_quantity_constant_reads_its_magnitude_and_units() {
    let (_, _, right) = binary(condition("$gt0052 <= 250.5,mm[Hg]"));
    let ExpressionItem::QuantityConstant(q) = right else {
        panic!("expected a quantity");
    };
    assert_eq!(q.value.units, "mm[Hg]");
    assert_eq!(q.value.magnitude.to_bits(), 250.5_f64.to_bits());
    assert_eq!(q.value.precision, Some(1));
}

#[test]
fn a_string_and_a_boolean_read() {
    let (_, _, right) = binary(condition("$gt0026 == 'female'"));
    assert!(matches!(right, ExpressionItem::StringConstant(s) if s.value == "female"));
    let (_, _, right) = binary(condition("$gt0025 == true"));
    assert!(matches!(right, ExpressionItem::BooleanConstant(b) if b.value));
}

#[test]
fn a_date_time_constant_reads_and_a_malformed_one_is_refused() {
    let (_, _, right) = binary(condition("$gt0001 > (2013-04-20T10:00:00)"));
    assert!(matches!(right, ExpressionItem::DateTimeConstant(_)));
    assert_eq!(
        refused("$gt0001 > (2013-13-20T10:00:00)"),
        ExpressionErrorKind::InvalidDateTime
    );
}

// FerroTASK #321: null is an operand of == and != only.
#[test]
fn null_reads_as_an_operand_of_equality() {
    let (op, _, right) = binary(condition("$gt0015|Coeliac disease diagnosis| == null"));
    assert_eq!(op, OperatorKind::Equality);
    assert!(matches!(right, ExpressionItem::NullConstant(_)));
    assert!(matches!(
        binary(condition("$gt0015 != null")).2,
        ExpressionItem::NullConstant(_)
    ));
}

#[test]
fn null_outside_equality_is_refused() {
    for text in ["$gt0001 > null", "null + 1", "!null", "abs(null)"] {
        assert_eq!(
            refused(text),
            ExpressionErrorKind::NullOutsideEquality,
            "{text}"
        );
    }
    let refusal = parse_assignment("$gt0001 = null")
        .err()
        .map(|e| e.kind().clone());
    assert_eq!(refusal, Some(ExpressionErrorKind::NullOutsideEquality));
}

// FerroTASK #134: fired($gtNNNN) is FIRED over a VARIABLE, and !fired its NOT.
#[test]
fn fired_and_not_fired_read_and_write_back() {
    let ExpressionItem::UnaryOperator(u) = condition("fired($gt0026)") else {
        panic!("expected a unary operator");
    };
    assert_eq!(u.operator, OperatorKind::Fired);
    assert!(matches!(&*u.operand, ExpressionItem::Variable(v) if v.code == "gt0026"));

    let item = condition("!fired($gt0026)");
    let ExpressionItem::UnaryOperator(u) = &item else {
        panic!("expected a unary operator");
    };
    assert_eq!(u.operator, OperatorKind::Not);
    assert_eq!(print_expression(&item), "!fired($gt0026)");
}

#[test]
fn fired_of_anything_but_a_gt_code_is_refused() {
    for text in [
        "fired(1)",
        "fired($currentDateTime)",
        "fired($gt0001.value)",
    ] {
        assert_eq!(refused(text), ExpressionErrorKind::InvalidFired, "{text}");
    }
}

// FerroTASK #311: FOR_ALL is written '∀' only, and for_all is unknown.
#[test]
fn the_universal_quantifier_reads_in_its_one_form() {
    let ExpressionItem::UnaryOperator(u) = condition("∀($gt0004.magnitude < 140)") else {
        panic!("expected a unary operator");
    };
    assert_eq!(u.operator, OperatorKind::ForAll);
    assert_eq!(
        refused("for_all($gt0004.magnitude < 140)"),
        ExpressionErrorKind::UnknownName("for_all".to_owned())
    );
}

#[test]
fn every_function_kind_reads() {
    for (name, kind) in [
        ("abs", FunctionKind::Abs),
        ("ceil", FunctionKind::Ceil),
        ("exp", FunctionKind::Exp),
        ("floor", FunctionKind::Floor),
        ("log", FunctionKind::Log),
        ("log10", FunctionKind::Log10),
        ("log1p", FunctionKind::Log1p),
        ("round", FunctionKind::Round),
        ("sqrt", FunctionKind::Sqrt),
        ("sin", FunctionKind::Sin),
        ("cos", FunctionKind::Cos),
        ("max", FunctionKind::Max),
        ("min", FunctionKind::Min),
        ("count", FunctionKind::Count),
        ("sum", FunctionKind::Sum),
    ] {
        let ExpressionItem::FunctionCall(f) = condition(&format!("{name}($gt0001.magnitude)"))
        else {
            panic!("{name} should be a function call");
        };
        assert_eq!(f.function, kind, "{name}");
    }
}

#[test]
fn an_unknown_function_is_refused() {
    assert_eq!(
        refused("tan($gt0001)"),
        ExpressionErrorKind::UnknownName("tan".to_owned())
    );
}

// GDL2 §2.3 as patched by FerroTASK #45: a predicate may take an archetype
// path, held as a VARIABLE with the binding's gt-code (FerroTASK #321).
#[test]
fn a_predicate_takes_an_archetype_path() {
    let assertion = parse_predicate(
        "/data[at0001]/items[at0002.1] is_a local::gt0105|Atrial fibrillation|",
        "gt0006",
    )
    .expect("the §2.3 predicate should parse");
    let (_, left, _) = binary(assertion.expression);
    let ExpressionItem::Variable(v) = left else {
        panic!("expected a path variable");
    };
    assert_eq!(v.path.as_deref(), Some("/data[at0001]/items[at0002.1]"));
    assert_eq!(v.code, "gt0006");

    let assertion =
        parse_predicate("max(/data/events/time)", "gt0006").expect("max(path) should parse");
    assert!(
        matches!(assertion.expression, ExpressionItem::FunctionCall(f) if f.function == FunctionKind::Max)
    );
}

#[test]
fn a_path_outside_a_predicate_is_refused() {
    assert_eq!(
        refused("/data[at0001]/items[at0002.1] is_a local::gt0105"),
        ExpressionErrorKind::PathOutsidePredicate
    );
}

// FerroTASK #231: both use_template forms read and write back.
#[test]
fn use_template_reads_in_both_forms_and_writes_back() {
    let Statement::UseTemplate(u) =
        parse_action("use_template ($gt2022)").expect("use_template should parse")
    else {
        panic!("expected use_template");
    };
    assert_eq!(u.template_id, "gt2022");
    assert_eq!(u.assignments, None);

    let text = "use_template($gt2022($gt0001.magnitude = 5;$gt0002 = 'x'))";
    let statement = parse_action(text).expect("use_template with assignments should parse");
    let Statement::UseTemplate(u) = &statement else {
        panic!("expected use_template");
    };
    assert_eq!(u.assignments.as_ref().map(Vec::len), Some(2));
    assert_eq!(print_statement(&statement), text);
}

#[test]
fn an_assignment_reads_its_target_and_expression() {
    let Statement::Assignment(a) =
        parse_action("$gt0003|BMI|.magnitude = $gt0007.magnitude/($gt0005.magnitude/100)^2")
            .expect("the §4.3.3 BMI assignment should parse")
    else {
        panic!("expected an assignment");
    };
    assert_eq!(a.variable.attribute.as_deref(), Some("magnitude"));
    assert_eq!(binary(a.expression).0, OperatorKind::Division);
}

#[test]
fn an_assignment_to_a_constant_is_refused() {
    let refusal = parse_assignment("1 = $gt0001")
        .err()
        .map(|e| e.kind().clone());
    assert_eq!(refusal, Some(ExpressionErrorKind::InvalidAssignmentTarget));
}

#[test]
fn malformed_text_is_refused_with_its_offset() {
    let e = parse_condition("$gt0001 == 1 )").expect_err("a stray parenthesis should be refused");
    assert_eq!(e.kind(), &ExpressionErrorKind::TrailingText);
    assert_eq!(e.offset(), 13);
    assert_eq!(
        refused("$gt0001|open == 1"),
        ExpressionErrorKind::UnclosedLabel
    );
    assert_eq!(refused("'open"), ExpressionErrorKind::UnclosedText);
    assert_eq!(refused("$xy01 == 1"), ExpressionErrorKind::InvalidVariable);
    assert_eq!(refused("$gt0001 == "), ExpressionErrorKind::UnexpectedEnd);
    assert_eq!(
        refused("$gt0001 # 1"),
        ExpressionErrorKind::UnexpectedCharacter('#')
    );
}

#[test]
fn printing_then_reading_gives_the_same_tree() {
    for text in [
        "($gt0001 + 2) * 3",
        "$gt0001 - ($gt0002 - 3)",
        "(2 ^ 3) ^ 2",
        "!($gt0001 == 1 && $gt0002 == 2)",
        "$gt0030.magnitude + $gt0004|Smoking category 1|.value * 0.2119377108760385200000000",
        "∀($gt0004.magnitude < 140,mm[Hg])",
        "fired($gt0005) || !fired($gt0006)",
        "-($gt0001 + 2) * -3",
        "e ^ (0 - 2)",
        "$gt0001 > (2013-04-20)",
    ] {
        let tree = condition(text);
        let printed = print_expression(&tree);
        assert_eq!(condition(&printed), tree, "{text} printed as {printed}");
    }
}

// FerroTASK #335: a prefix '-' is UNARY_MINUS, binding as '!' does, so the
// corpus form `(-1)` is a parenthesised negation.
#[test]
fn a_prefix_minus_is_a_unary_minus() {
    for text in ["(-1)", "( - 1 )", "-$gt0001.magnitude"] {
        let ExpressionItem::UnaryOperator(u) = condition(text) else {
            panic!("{text} should be a unary minus");
        };
        assert_eq!(u.operator, OperatorKind::UnaryMinus, "{text}");
    }
    let ExpressionItem::UnaryOperator(u) = condition("(-1),1") else {
        panic!("a negated quantity should be a unary minus");
    };
    assert!(matches!(&*u.operand, ExpressionItem::QuantityConstant(_)));
}

#[test]
fn unary_minus_binds_tighter_than_exponent() {
    let (op, left, _) = binary(condition("-2 ^ 2"));
    assert_eq!(op, OperatorKind::Exponent);
    assert!(matches!(left, ExpressionItem::UnaryOperator(_)));
}

#[test]
fn a_negative_ordinal_is_an_ordinal_constant() {
    let Statement::Assignment(a) = parse_action("$gt0018|Age, yr|=-2|local::at0006|50 to 59|")
        .expect("a negative ordinal should parse")
    else {
        panic!("expected an assignment");
    };
    let ExpressionItem::OrdinalConstant(o) = &a.expression else {
        panic!("expected an ordinal constant");
    };
    assert_eq!(o.value.value, -2);
}

// FerroTASK #335: `e` is a REAL_CONSTANT whose value is Euler's number.
#[test]
fn e_is_eulers_number() {
    let (_, left, _) = binary(condition("e ^ $gt0016.magnitude"));
    let ExpressionItem::RealConstant(r) = left else {
        panic!("e should be a real constant");
    };
    assert_eq!(r.name, "e");
    assert_eq!(r.value.to_bits(), std::f64::consts::E.to_bits());
}

// FerroTASK #335: `(YYYY-MM-DD)` is a DATE_CONSTANT.
#[test]
fn a_date_literal_is_a_date_constant() {
    let (_, _, right) = binary(condition("$gt0001 > (2013-04-20)"));
    assert!(matches!(right, ExpressionItem::DateConstant(d) if d.value.value == "2013-04-20"));
    assert_eq!(
        refused("$gt0001 > (2013-02-30)"),
        ExpressionErrorKind::InvalidDateTime
    );
}

// FerroTASK #336: max and min take one argument.
#[test]
fn a_second_argument_is_refused() {
    assert_eq!(
        refused("max($gt0026.value,$gt0018.value)"),
        ExpressionErrorKind::TooManyArguments
    );
}
