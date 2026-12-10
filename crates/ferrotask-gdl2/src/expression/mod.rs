// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The GDL2 expression grammar.
//!
//! No grammar for GDL2 expressions is published (GDL2 §6.1 as patched by
//! FerroTASK #107), so this grammar is FerroTASK's own, written from the GDL2
//! text: the operators of `OPERATOR_KIND` (§5.3.2.5), the functions of
//! `FUNCTION_KIND` (§5.3.2.7) and the constant classes of §5.3.2, as
//! patched. No specification governs it: FerroTASK's own design
//! (`docs/architecture.md` section 5.2).
//!
//! ```text
//! condition   = expression ;
//! predicate   = expression ;                 (* a path operand allowed *)
//! assignment  = variable "=" expression ;
//! action      = assignment | use_template ;
//! use_template = "use_template" "(" "$" gt_code
//!                [ "(" assignment { ";" assignment } ")" ] ")" ;
//! expression  = or ;
//! or          = and { "||" and } ;
//! and         = comparison { "&&" comparison } ;
//! comparison  = sum [ ( "==" | "!=" | "<" | ">" | "<=" | ">="
//!                     | "is_a" | "!is_a" ) sum ] ;
//! sum         = product { ( "+" | "-" ) product } ;
//! product     = power { ( "*" | "/" ) power } ;
//! power       = prefix [ "^" power ] ;
//! prefix      = "!" prefix | "∀" "(" expression ")" | primary ;
//! primary     = "(" expression ")" | "fired" "(" "$" gt_code [ label ] ")"
//!             | function "(" expression { "," expression } ")"
//!             | variable | path | constant ;
//! variable    = "$" ( gt_code | "currentDateTime" ) [ label ] [ "." attribute ] ;
//! label       = "|" { any character but "|" } "|" ;
//! path        = "/" segment { "/" segment } ;
//! segment     = name [ "[" { any character but "]" } "]" ] ;
//! constant    = real | integer | quantity | ordinal | coded_text
//!             | code_phrase | string | date_time | "true" | "false" | "null" ;
//! real        = number "." digits [ ( "E" | "e" ) [ "+" | "-" ] digits ]
//!             | "(-" number "." digits [ exponent ] ")" ;
//! integer     = digits | "(-" digits ")" ;
//! quantity    = ( real | integer ) "," units ;
//! ordinal     = digits "|" code_phrase label ;
//! coded_text  = code_phrase label ;
//! code_phrase = terminology "::" code ;
//! string      = "'" { any character but "'" } "'" ;
//! date_time   = "(" iso8601_date_time ")" ;
//! ```
//!
//! White space separates tokens and is otherwise ignored. A comparison does
//! not chain, `^` groups to the right and every other binary operator to the
//! left. `null` is an operand of `==` and `!=` only (FerroTASK #321), and an
//! archetype path is an operand only in a data binding's predicates
//! (FerroTASK #45).

pub mod error;
mod parse;
pub mod print;
mod scan;

use openehr_cds::v2_0::expression::assertion::Assertion;
use openehr_cds::v2_0::expression::assignment::Assignment;
use openehr_cds::v2_0::expression::statement::Statement;

use crate::expression::error::ExpressionError;

/// Where in a guideline an expression sits, which decides what it may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place<'a> {
    /// A pre-condition, a rule's `when` or an expression inside a statement.
    Condition,
    /// A data binding's predicate, which may take an archetype path of the
    /// binding named by its gt-code.
    Predicate { binding: &'a str },
}

/// Reads a pre-condition or a `when` assertion.
///
/// # Errors
///
/// Returns an [`ExpressionError`] locating the first point the grammar
/// refuses.
pub fn parse_condition(text: &str) -> Result<Assertion, ExpressionError> {
    parse::Parser::new(text, Place::Condition).assertion()
}

/// Reads a predicate of the data binding whose gt-code is `binding`.
///
/// # Errors
///
/// Returns an [`ExpressionError`] locating the first point the grammar
/// refuses.
pub fn parse_predicate(text: &str, binding: &str) -> Result<Assertion, ExpressionError> {
    parse::Parser::new(text, Place::Predicate { binding }).assertion()
}

/// Reads a `default_actions` assignment.
///
/// # Errors
///
/// Returns an [`ExpressionError`] locating the first point the grammar
/// refuses.
pub fn parse_assignment(text: &str) -> Result<Assignment, ExpressionError> {
    parse::Parser::new(text, Place::Condition).assignment_only()
}

/// Reads a rule's `then` statement: an assignment or a `use_template`.
///
/// # Errors
///
/// Returns an [`ExpressionError`] locating the first point the grammar
/// refuses.
pub fn parse_action(text: &str) -> Result<Statement, ExpressionError> {
    parse::Parser::new(text, Place::Condition).statement()
}
