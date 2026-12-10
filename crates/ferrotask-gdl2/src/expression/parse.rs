// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The syntactic half of the GDL2 expression grammar: a precedence-climbing
//! parser over [`Scanner`] that builds the `openehr-cds` expression classes.

use openehr_base::v1_2::base_types::identification::terminology_id::TerminologyId;
use openehr_base::v1_2::foundation_types::time::iso8601_date::Iso8601Date;
use openehr_base::v1_2::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_base::validate::Validate;
use openehr_cds::v2_0::expression::assertion::Assertion;
use openehr_cds::v2_0::expression::assignment::Assignment;
use openehr_cds::v2_0::expression::binary_operator::BinaryOperator;
use openehr_cds::v2_0::expression::boolean_constant::BooleanConstant;
use openehr_cds::v2_0::expression::code_phrase_constant::CodePhraseConstant;
use openehr_cds::v2_0::expression::coded_text_constant::CodedTextConstant;
use openehr_cds::v2_0::expression::date_constant::DateConstant;
use openehr_cds::v2_0::expression::date_time_constant::DateTimeConstant;
use openehr_cds::v2_0::expression::expression_item::ExpressionItem;
use openehr_cds::v2_0::expression::function_call::FunctionCall;
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::integer_constant::IntegerConstant;
use openehr_cds::v2_0::expression::null_constant::NullConstant;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_cds::v2_0::expression::ordinal_constant::OrdinalConstant;
use openehr_cds::v2_0::expression::quantity_constant::QuantityConstant;
use openehr_cds::v2_0::expression::real_constant::RealConstant;
use openehr_cds::v2_0::expression::statement::Statement;
use openehr_cds::v2_0::expression::string_constant::StringConstant;
use openehr_cds::v2_0::expression::unary_operator::UnaryOperator;
use openehr_cds::v2_0::expression::use_template::UseTemplate;
use openehr_cds::v2_0::expression::variable::Variable;
use openehr_rm::v1_1::data_types::quantity::dv_ordinal::DvOrdinal;
use openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity;
use openehr_rm::v1_1::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_1::data_types::text::dv_coded_text::DvCodedText;

use crate::expression::Place;
use crate::expression::error::{ExpressionError, ExpressionErrorKind};
use crate::expression::scan::{Scanner, Spanned, Symbol, Token};

/// The binding power of a binary operator: higher binds tighter.
// NOTE: no specification governs precedence (GDL2 §6.1 as patched by #107);
// FerroTASK's own design, the conventional order the corpus is written in.
pub(crate) fn binary(symbol: Symbol) -> Option<(OperatorKind, u8)> {
    Some(match symbol {
        Symbol::Or => (OperatorKind::Or, 1),
        Symbol::And => (OperatorKind::And, 2),
        Symbol::Equal => (OperatorKind::Equality, 3),
        Symbol::NotEqual => (OperatorKind::Inequality, 3),
        Symbol::Less => (OperatorKind::LessThan, 3),
        Symbol::Greater => (OperatorKind::GreaterThan, 3),
        Symbol::LessEqual => (OperatorKind::LessThanOrEqual, 3),
        Symbol::GreaterEqual => (OperatorKind::GreaterThanOrEqual, 3),
        Symbol::IsNotA => (OperatorKind::IsNotA, 3),
        Symbol::Plus => (OperatorKind::Addition, 4),
        Symbol::Minus => (OperatorKind::Subtraction, 4),
        Symbol::Star => (OperatorKind::Multiplication, 5),
        Symbol::Slash => (OperatorKind::Division, 5),
        Symbol::Caret => (OperatorKind::Exponent, 6),
        _ => return None,
    })
}

/// The binding power of the comparison operators, which do not chain.
pub(crate) const COMPARISON: u8 = 3;
/// The binding power of `^`, the one right-associative operator.
pub(crate) const EXPONENT: u8 = 6;
/// The binding power of the prefix operators `!` and `∀`.
pub(crate) const PREFIX: u8 = 7;

pub(crate) struct Parser<'a> {
    scanner: Scanner<'a>,
    place: Place<'a>,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(text: &'a str, place: Place<'a>) -> Self {
        Self {
            scanner: Scanner::new(text),
            place,
        }
    }

    fn fail<T>(at: usize, kind: ExpressionErrorKind) -> Result<T, ExpressionError> {
        Err(ExpressionError::new(at, kind))
    }

    fn expect_end(&mut self) -> Result<(), ExpressionError> {
        let next = self.scanner.operator()?;
        if next.token == Token::End {
            Ok(())
        } else {
            Self::fail(next.at, ExpressionErrorKind::TrailingText)
        }
    }

    fn expect(&mut self, symbol: Symbol) -> Result<(), ExpressionError> {
        let next = self.scanner.operator()?;
        if next.token == Token::Symbol(symbol) {
            Ok(())
        } else if next.token == Token::End {
            Self::fail(next.at, ExpressionErrorKind::UnexpectedEnd)
        } else {
            Self::fail(next.at, ExpressionErrorKind::UnexpectedToken)
        }
    }

    /// Reads a whole assertion.
    pub(crate) fn assertion(mut self) -> Result<Assertion, ExpressionError> {
        let expression = self.expression(0)?;
        refuse_null(&expression, 0)?;
        self.expect_end()?;
        Ok(Assertion { expression })
    }

    /// Reads a whole assignment.
    pub(crate) fn assignment_only(mut self) -> Result<Assignment, ExpressionError> {
        let start = self.scanner.offset();
        let first = self.scanner.operand()?;
        let assignment = self.assignment_from(first, start)?;
        self.expect_end()?;
        Ok(assignment)
    }

    /// Reads a whole `then` statement: an assignment or a `use_template`.
    pub(crate) fn statement(mut self) -> Result<Statement, ExpressionError> {
        let start = self.scanner.offset();
        let first = self.scanner.operand()?;
        let statement = if first.token == Token::Name("use_template") {
            Statement::UseTemplate(self.use_template()?)
        } else {
            Statement::Assignment(self.assignment_from(first, start)?)
        };
        self.expect_end()?;
        Ok(statement)
    }

    fn assignment_from(
        &mut self,
        first: Spanned<'a>,
        start: usize,
    ) -> Result<Assignment, ExpressionError> {
        let Token::Variable {
            code,
            label,
            attribute,
        } = first.token
        else {
            return Self::fail(start, ExpressionErrorKind::InvalidAssignmentTarget);
        };
        let variable = variable(code, label, attribute, None);
        self.expect(Symbol::Assign)?;
        let at = self.scanner.offset();
        let expression = self.expression(0)?;
        refuse_null(&expression, at)?;
        Ok(Assignment {
            variable,
            expression,
        })
    }

    // NOTE: FerroTASK #231, GDL2 §5.3.2.22 USE_TEMPLATE: use_template($gtNNNN)
    // or use_template($gtNNNN($gtA=expr;$gtB=expr)).
    fn use_template(&mut self) -> Result<UseTemplate, ExpressionError> {
        self.expect(Symbol::Open)?;
        let target = self.scanner.operand()?;
        let Token::Variable {
            code,
            label: None,
            attribute: None,
        } = target.token
        else {
            return Self::fail(target.at, ExpressionErrorKind::InvalidUseTemplate);
        };
        if code == "currentDateTime" {
            return Self::fail(target.at, ExpressionErrorKind::InvalidUseTemplate);
        }
        let mut assignments = None;
        let next = self.scanner.operator()?;
        match next.token {
            Token::Symbol(Symbol::Close) => {}
            Token::Symbol(Symbol::Open) => {
                let mut list = Vec::new();
                loop {
                    let start = self.scanner.offset();
                    let first = self.scanner.operand()?;
                    list.push(self.assignment_from(first, start)?);
                    let sep = self.scanner.operator()?;
                    match sep.token {
                        Token::Symbol(Symbol::Semicolon) => {}
                        Token::Symbol(Symbol::Close) => break,
                        _ => return Self::fail(sep.at, ExpressionErrorKind::UnexpectedToken),
                    }
                }
                assignments = Some(list);
                self.expect(Symbol::Close)?;
            }
            _ => return Self::fail(next.at, ExpressionErrorKind::UnexpectedToken),
        }
        Ok(UseTemplate {
            template_id: code.to_owned(),
            assignments,
        })
    }

    /// Reads an expression whose operators bind tighter than `floor`.
    pub(crate) fn expression(&mut self, floor: u8) -> Result<ExpressionItem, ExpressionError> {
        let mut left = self.prefix()?;
        loop {
            let save = self.scanner.offset();
            let next = self.scanner.operator()?;
            let found = match next.token {
                Token::Symbol(symbol) => binary(symbol),
                Token::Name("is_a") => Some((OperatorKind::IsA, COMPARISON)),
                _ => None,
            };
            let Some((operator, power)) = found else {
                self.scanner.rewind(save);
                return Ok(left);
            };
            if power <= floor {
                self.scanner.rewind(save);
                return Ok(left);
            }
            let next_floor = if power == EXPONENT { power - 1 } else { power };
            let right = self.expression(next_floor)?;
            if power == COMPARISON
                && let Some(at) = self.comparison_follows()?
            {
                return Self::fail(at, ExpressionErrorKind::UnexpectedToken);
            }
            check_null(&operator, &left, &right, next.at)?;
            left = ExpressionItem::BinaryOperator(Box::new(BinaryOperator {
                operator,
                left: Box::new(left),
                right: Box::new(right),
            }));
        }
    }

    fn comparison_follows(&mut self) -> Result<Option<usize>, ExpressionError> {
        let save = self.scanner.offset();
        let next = self.scanner.operator()?;
        self.scanner.rewind(save);
        let chained = match next.token {
            Token::Symbol(symbol) => binary(symbol).is_some_and(|(_, power)| power == COMPARISON),
            Token::Name("is_a") => true,
            _ => false,
        };
        Ok(chained.then_some(next.at))
    }

    fn prefix(&mut self) -> Result<ExpressionItem, ExpressionError> {
        let next = self.scanner.operand()?;
        match next.token {
            Token::Symbol(Symbol::Not) => {
                let operand = self.expression(PREFIX)?;
                refuse_null(&operand, next.at)?;
                Ok(unary(OperatorKind::Not, operand))
            }
            // NOTE: FerroTASK #335, GDL2 §5.3.2.5 UNARY_MINUS: a prefix '-' that binds
            // as '!' does.
            Token::Symbol(Symbol::Minus) => {
                let operand = self.expression(PREFIX)?;
                refuse_null(&operand, next.at)?;
                Ok(unary(OperatorKind::UnaryMinus, operand))
            }
            // NOTE: FerroTASK #311, GDL2 §5.3.2.5 FOR_ALL: written '∀' only.
            Token::Symbol(Symbol::ForAll) => {
                self.expect(Symbol::Open)?;
                let operand = self.expression(0)?;
                refuse_null(&operand, next.at)?;
                self.expect(Symbol::Close)?;
                Ok(unary(OperatorKind::ForAll, operand))
            }
            Token::Symbol(Symbol::Open) => {
                let inner = self.expression(0)?;
                self.expect(Symbol::Close)?;
                self.negated_quantity(inner)
            }
            Token::Name(name) => self.named(name, next.at),
            token => self.leaf(token, next.at),
        }
    }

    // NOTE: FerroTASK #335, GDL2 §5.3.2.5 UNARY_MINUS: the corpus form `(-1),units`
    // is the negation of the quantity `1,units`.
    fn negated_quantity(
        &mut self,
        inner: ExpressionItem,
    ) -> Result<ExpressionItem, ExpressionError> {
        let ExpressionItem::UnaryOperator(u) = &inner else {
            return Ok(inner);
        };
        let number = match &*u.operand {
            ExpressionItem::IntegerConstant(c) => c.name.clone(),
            ExpressionItem::RealConstant(c) if c.name != "e" => c.name.clone(),
            _ => return Ok(inner),
        };
        if u.operator != OperatorKind::UnaryMinus {
            return Ok(inner);
        }
        let at = self.scanner.offset();
        let Some(units) = self.scanner.units() else {
            return Ok(inner);
        };
        Ok(unary(
            OperatorKind::UnaryMinus,
            quantity(&number, units, at)?,
        ))
    }

    fn named(&mut self, name: &'a str, at: usize) -> Result<ExpressionItem, ExpressionError> {
        match name {
            "true" | "false" => Ok(ExpressionItem::BooleanConstant(BooleanConstant {
                name: name.to_owned(),
                value: name == "true",
            })),
            "null" => Ok(ExpressionItem::NullConstant(NullConstant {})),
            // NOTE: FerroTASK #335, GDL2 §5.3.2 REAL_CONSTANT: the reserved word e is
            // Euler's number.
            "e" => Ok(ExpressionItem::RealConstant(RealConstant {
                name: "e".to_owned(),
                value: std::f64::consts::E,
            })),
            // NOTE: FerroTASK #134, GDL2 §5.3.2.5 FIRED: its operand is a VARIABLE
            // holding the gt-code of a rule.
            "fired" => {
                self.expect(Symbol::Open)?;
                let operand = self.scanner.operand()?;
                let Token::Variable {
                    code,
                    label,
                    attribute: None,
                } = operand.token
                else {
                    return Self::fail(operand.at, ExpressionErrorKind::InvalidFired);
                };
                if code == "currentDateTime" {
                    return Self::fail(operand.at, ExpressionErrorKind::InvalidFired);
                }
                self.expect(Symbol::Close)?;
                Ok(unary(
                    OperatorKind::Fired,
                    ExpressionItem::Variable(variable(code, label, None, None)),
                ))
            }
            _ => {
                let Ok(function) = FunctionKind::try_from(name) else {
                    return Self::fail(at, ExpressionErrorKind::UnknownName(name.to_owned()));
                };
                // NOTE: FerroTASK #336, GDL2 §5.3.2.7 FUNCTION_KIND: every function takes
                // one argument, max and min being aggregates over one element.
                self.expect(Symbol::Open)?;
                let item = self.expression(0)?;
                refuse_null(&item, at)?;
                let close = self.scanner.operator()?;
                match close.token {
                    Token::Symbol(Symbol::Close) => {}
                    Token::Symbol(Symbol::Comma) => {
                        return Self::fail(close.at, ExpressionErrorKind::TooManyArguments);
                    }
                    Token::End => return Self::fail(close.at, ExpressionErrorKind::UnexpectedEnd),
                    _ => return Self::fail(close.at, ExpressionErrorKind::UnexpectedToken),
                }
                Ok(ExpressionItem::FunctionCall(FunctionCall {
                    items: Some(vec![item]),
                    function,
                }))
            }
        }
    }

    fn leaf(&mut self, token: Token<'a>, at: usize) -> Result<ExpressionItem, ExpressionError> {
        Ok(match token {
            Token::Variable {
                code,
                label,
                attribute,
            } => ExpressionItem::Variable(variable(code, label, attribute, None)),
            Token::Path { path, attribute } => {
                let Place::Predicate { binding } = self.place else {
                    return Self::fail(at, ExpressionErrorKind::PathOutsidePredicate);
                };
                if attribute.is_some() {
                    return Self::fail(at, ExpressionErrorKind::InvalidAttribute);
                }
                ExpressionItem::Variable(variable(binding, None, None, Some(path)))
            }
            Token::Number(text) => number(text, at)?,
            Token::Quantity { magnitude, units } => quantity(magnitude, units, at)?,
            Token::Ordinal {
                value,
                terminology,
                code,
                text,
            } => {
                let Ok(value) = value.parse::<i32>() else {
                    return Self::fail(at, ExpressionErrorKind::IntegerOutOfRange);
                };
                ExpressionItem::OrdinalConstant(OrdinalConstant {
                    name: format!("{value}|{terminology}::{code}|{text}|"),
                    value: DvOrdinal {
                        normal_status: None,
                        normal_range: None,
                        other_reference_ranges: None,
                        symbol: coded_text(terminology, code, text),
                        value,
                    },
                })
            }
            Token::Code {
                terminology,
                code,
                text: Some(text),
            } => ExpressionItem::CodedTextConstant(CodedTextConstant {
                name: format!("{terminology}::{code}|{text}|"),
                value: coded_text(terminology, code, text),
            }),
            Token::Code {
                terminology,
                code,
                text: None,
            } => ExpressionItem::CodePhraseConstant(CodePhraseConstant {
                name: format!("{terminology}::{code}"),
                value: code_phrase(terminology, code),
            }),
            Token::Text(text) => ExpressionItem::StringConstant(StringConstant {
                name: format!("'{text}'"),
                value: text.to_owned(),
            }),
            // NOTE: FerroTASK #335, GDL2 §5.3.2 DATE_CONSTANT: an ISO 8601 date in
            // parentheses.
            Token::Date(text) => {
                let value = Iso8601Date {
                    value: text.to_owned(),
                };
                if !value.invariants().is_empty() {
                    return Self::fail(at, ExpressionErrorKind::InvalidDateTime);
                }
                ExpressionItem::DateConstant(DateConstant {
                    name: format!("({text})"),
                    value,
                })
            }
            Token::DateTime(text) => {
                let value = Iso8601DateTime {
                    value: text.to_owned(),
                };
                if !value.invariants().is_empty() {
                    return Self::fail(at, ExpressionErrorKind::InvalidDateTime);
                }
                ExpressionItem::DateTimeConstant(DateTimeConstant {
                    name: format!("({text})"),
                    value,
                })
            }
            Token::End => return Self::fail(at, ExpressionErrorKind::UnexpectedEnd),
            Token::Name(_) | Token::Symbol(_) => {
                return Self::fail(at, ExpressionErrorKind::UnexpectedToken);
            }
        })
    }
}

fn unary(operator: OperatorKind, operand: ExpressionItem) -> ExpressionItem {
    ExpressionItem::UnaryOperator(Box::new(UnaryOperator {
        operator,
        operand: Box::new(operand),
    }))
}

// NOTE: FerroTASK #321, GDL2 §5.3.2.17 VARIABLE: name is the label only,
// attribute the name after the dot and path a predicate's archetype path.
fn variable(
    code: &str,
    label: Option<&str>,
    attribute: Option<&str>,
    path: Option<&str>,
) -> Variable {
    Variable {
        name: label.unwrap_or_default().to_owned(),
        code: code.to_owned(),
        attribute: attribute.map(str::to_owned),
        path: path.map(str::to_owned),
    }
}

// NOTE: FerroTASK #321, GDL2 §5.3.2.23 NULL_CONSTANT: an operand of == and !=
// only.
fn check_null(
    operator: &OperatorKind,
    left: &ExpressionItem,
    right: &ExpressionItem,
    at: usize,
) -> Result<(), ExpressionError> {
    let is_null = |item: &ExpressionItem| matches!(item, ExpressionItem::NullConstant(_));
    let equality = matches!(operator, OperatorKind::Equality | OperatorKind::Inequality);
    if (is_null(left) || is_null(right)) && !equality {
        return Err(ExpressionError::new(
            at,
            ExpressionErrorKind::NullOutsideEquality,
        ));
    }
    Ok(())
}

fn refuse_null(item: &ExpressionItem, at: usize) -> Result<(), ExpressionError> {
    if matches!(item, ExpressionItem::NullConstant(_)) {
        return Err(ExpressionError::new(
            at,
            ExpressionErrorKind::NullOutsideEquality,
        ));
    }
    Ok(())
}

fn code_phrase(terminology: &str, code: &str) -> CodePhrase {
    CodePhrase {
        terminology_id: TerminologyId {
            value: terminology.to_owned(),
        },
        code_string: code.to_owned(),
        preferred_term: None,
    }
}

fn coded_text(terminology: &str, code: &str, text: &str) -> DvCodedText {
    DvCodedText {
        value: text.to_owned(),
        hyperlink: None,
        formatting: None,
        mappings: None,
        language: None,
        encoding: None,
        defining_code: code_phrase(terminology, code),
    }
}

// NOTE: FerroTASK #123, GDL2 §5.3.2 REAL_CONSTANT: the decimal the literal
// writes, rounded once to the nearest Real, ties to even.
fn number(text: &str, at: usize) -> Result<ExpressionItem, ExpressionError> {
    let digits = text;
    if digits.contains('.') {
        let Ok(value) = digits.parse::<f64>() else {
            return Err(ExpressionError::new(at, ExpressionErrorKind::InvalidNumber));
        };
        return Ok(ExpressionItem::RealConstant(RealConstant {
            name: text.to_owned(),
            value,
        }));
    }
    let Ok(value) = digits.parse::<i32>() else {
        return Err(ExpressionError::new(
            at,
            ExpressionErrorKind::IntegerOutOfRange,
        ));
    };
    Ok(ExpressionItem::IntegerConstant(IntegerConstant {
        name: text.to_owned(),
        value,
    }))
}

fn quantity(magnitude: &str, units: &str, at: usize) -> Result<ExpressionItem, ExpressionError> {
    let digits = magnitude;
    let Ok(value) = digits.parse::<f64>() else {
        return Err(ExpressionError::new(at, ExpressionErrorKind::InvalidNumber));
    };
    let precision = digits
        .split_once('.')
        .map_or(Ok(0), |(_, fraction)| i32::try_from(fraction.len()))
        .map_err(|_overflow| ExpressionError::new(at, ExpressionErrorKind::InvalidNumber))?;
    Ok(ExpressionItem::QuantityConstant(QuantityConstant {
        name: format!("{magnitude},{units}"),
        value: DvQuantity {
            normal_status: None,
            normal_range: None,
            other_reference_ranges: None,
            magnitude_status: None,
            accuracy: None,
            accuracy_is_percent: None,
            magnitude: value,
            precision: Some(precision),
            units: units.to_owned(),
            units_system: None,
            units_display_name: None,
        },
    }))
}
