// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Writes the `openehr-cds` expression classes back as GDL2 expression text.
//!
//! A constant is written as its `name`, the literal as read, and the printer
//! adds a parenthesis only where the grammar's precedence needs one, so
//! reading what it writes gives the same tree.

use openehr_cds::v2_0::expression::assignment::Assignment;
use openehr_cds::v2_0::expression::expression_item::ExpressionItem;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_cds::v2_0::expression::statement::Statement;
use openehr_cds::v2_0::expression::use_template::UseTemplate;
use openehr_cds::v2_0::expression::variable::Variable;

use crate::expression::parse::{COMPARISON, EXPONENT, PREFIX};

/// The symbol and binding power of a binary operator, or `None` for an
/// operator the grammar writes in prefix form or not at all.
fn binary(operator: &OperatorKind) -> Option<(&'static str, u8)> {
    Some(match operator {
        OperatorKind::Or => ("||", 1),
        OperatorKind::And => ("&&", 2),
        OperatorKind::Equality => ("==", COMPARISON),
        OperatorKind::Inequality => ("!=", COMPARISON),
        OperatorKind::LessThan => ("<", COMPARISON),
        OperatorKind::GreaterThan => (">", COMPARISON),
        OperatorKind::LessThanOrEqual => ("<=", COMPARISON),
        OperatorKind::GreaterThanOrEqual => (">=", COMPARISON),
        OperatorKind::IsA => ("is_a", COMPARISON),
        OperatorKind::IsNotA => ("!is_a", COMPARISON),
        OperatorKind::Addition => ("+", 4),
        OperatorKind::Subtraction => ("-", 4),
        OperatorKind::Multiplication => ("*", 5),
        OperatorKind::Division => ("/", 5),
        OperatorKind::Exponent => ("^", EXPONENT),
        _ => return None,
    })
}

fn power(item: &ExpressionItem) -> u8 {
    match item {
        ExpressionItem::BinaryOperator(b) => binary(&b.operator).map_or(0, |(_, p)| p),
        ExpressionItem::UnaryOperator(_) => PREFIX,
        _ => u8::MAX,
    }
}

/// Writes an expression.
#[must_use]
pub fn print_expression(item: &ExpressionItem) -> String {
    let mut out = String::new();
    write_item(&mut out, item);
    out
}

/// Writes an assignment, `$gtNNNN = expression`.
#[must_use]
pub fn print_assignment(assignment: &Assignment) -> String {
    let mut out = String::new();
    write_assignment(&mut out, assignment);
    out
}

/// Writes a `then` statement: an assignment or a `use_template`.
#[must_use]
pub fn print_statement(statement: &Statement) -> String {
    let mut out = String::new();
    match statement {
        Statement::Assignment(a) => write_assignment(&mut out, a),
        Statement::UseTemplate(u) => write_use_template(&mut out, u),
        Statement::Assertion(a) => write_item(&mut out, &a.expression),
    }
    out
}

fn write_assignment(out: &mut String, assignment: &Assignment) {
    write_variable(out, &assignment.variable);
    out.push_str(" = ");
    write_item(out, &assignment.expression);
}

fn write_use_template(out: &mut String, use_template: &UseTemplate) {
    out.push_str("use_template($");
    out.push_str(&use_template.template_id);
    if let Some(assignments) = &use_template.assignments {
        out.push('(');
        for (i, a) in assignments.iter().enumerate() {
            if i > 0 {
                out.push(';');
            }
            write_assignment(out, a);
        }
        out.push(')');
    }
    out.push(')');
}

fn write_variable(out: &mut String, variable: &Variable) {
    if let Some(path) = &variable.path {
        out.push_str(path);
        return;
    }
    out.push('$');
    out.push_str(&variable.code);
    if !variable.name.is_empty() {
        out.push('|');
        out.push_str(&variable.name);
        out.push('|');
    }
    if let Some(attribute) = &variable.attribute {
        out.push('.');
        out.push_str(attribute);
    }
}

fn write_child(out: &mut String, item: &ExpressionItem, parens: bool) {
    if parens {
        out.push('(');
        write_item(out, item);
        out.push(')');
    } else {
        write_item(out, item);
    }
}

fn write_item(out: &mut String, item: &ExpressionItem) {
    match item {
        ExpressionItem::BinaryOperator(b) => {
            let (symbol, p) = binary(&b.operator).unwrap_or(("?", 0));
            let (left, right) = (power(&b.left), power(&b.right));
            let left_parens = left < p || (left == p && (p == EXPONENT || p == COMPARISON));
            let right_parens = right < p || (right == p && p != EXPONENT);
            write_child(out, &b.left, left_parens);
            out.push(' ');
            out.push_str(symbol);
            out.push(' ');
            write_child(out, &b.right, right_parens);
        }
        ExpressionItem::UnaryOperator(u) => match u.operator {
            OperatorKind::ForAll => {
                out.push_str("∀(");
                write_item(out, &u.operand);
                out.push(')');
            }
            OperatorKind::Fired => {
                out.push_str("fired(");
                write_item(out, &u.operand);
                out.push(')');
            }
            OperatorKind::UnaryMinus => {
                out.push('-');
                write_child(
                    out,
                    &u.operand,
                    power(&u.operand) < PREFIX
                        || matches!(*u.operand, ExpressionItem::OrdinalConstant(_)),
                );
            }
            _ => {
                out.push('!');
                write_child(out, &u.operand, power(&u.operand) < PREFIX);
            }
        },
        ExpressionItem::FunctionCall(f) => {
            out.push_str(f.function.as_str());
            out.push('(');
            for (i, a) in f.items.iter().flatten().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_item(out, a);
            }
            out.push(')');
        }
        ExpressionItem::Variable(v) => write_variable(out, v),
        ExpressionItem::NullConstant(_) => out.push_str("null"),
        ExpressionItem::BooleanConstant(c) => out.push_str(&c.name),
        ExpressionItem::CodedTextConstant(c) => out.push_str(&c.name),
        ExpressionItem::CodePhraseConstant(c) => out.push_str(&c.name),
        ExpressionItem::DateConstant(c) => out.push_str(&c.name),
        ExpressionItem::DateTimeConstant(c) => out.push_str(&c.name),
        ExpressionItem::IntegerConstant(c) => out.push_str(&c.name),
        ExpressionItem::OrdinalConstant(c) => out.push_str(&c.name),
        ExpressionItem::QuantityConstant(c) => out.push_str(&c.name),
        ExpressionItem::RealConstant(c) => out.push_str(&c.name),
        ExpressionItem::StringConstant(c) => out.push_str(&c.name),
    }
}
