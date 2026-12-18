// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The EL operator precedence TP conditions read with: the grammar's levels
//! as `openehr-lang` implements them (`ElParser.g4` at openEHR-antlr4
//! `767ce213`), which the patched EL §5.2.2 states (FerroTASK #114).

use ferrotask_engine::condition::compile::Condition;
use ferrotask_engine::condition::context::{Origin, PlanContext};
use openehr_lang::v1_1::el::ast::{Expr, ExprKind};
use openehr_lang::v1_1::el::types::ElType;

/// A context of three Boolean workflow variables `a`, `b` and `c`.
fn context() -> PlanContext {
    let mut builder = PlanContext::builder();
    for name in ["a", "b", "c"] {
        builder
            .variable(name, ElType::Boolean, Origin::Workflow)
            .expect("the test variable should declare");
    }
    builder.build().expect("the test context should build")
}

/// Renders a tree of variables, `not` and binary operators with every
/// operation parenthesised.
fn grouped(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Feature {
            scoper: None,
            name,
            args: None,
        } => name.clone(),
        ExprKind::Unary { operator, operand } => {
            format!("({} {})", operator.symbol, grouped(operand))
        }
        ExprKind::Binary {
            operator,
            left,
            right,
        } => format!("({} {} {})", grouped(left), operator.symbol, grouped(right)),
        other => panic!("the precedence tests use no {other:?}"),
    }
}

fn read(source: &str) -> String {
    let condition = Condition::compile_boolean(source, &context())
        .expect("the precedence test condition should compile");
    grouped(condition.tree())
}

#[test]
fn or_and_xor_share_one_left_associative_level() {
    // NOTE: FerroTASK #114: `elExprOr` takes `or` and `xor` on one level.
    assert_eq!("((a or b) xor c)", read("a or b xor c"));
    assert_eq!("((a xor b) or c)", read("a xor b or c"));
}

#[test]
fn not_binds_one_terminal_above_every_binary_operator() {
    // NOTE: FerroTASK #114: `elExprNot : SYM_NOT? elExprPostfixUnary`.
    assert_eq!("((not a) = b)", read("not a = b"));
}

#[test]
fn and_binds_tighter_than_or() {
    assert_eq!("(a or (b and c))", read("a or b and c"));
}
