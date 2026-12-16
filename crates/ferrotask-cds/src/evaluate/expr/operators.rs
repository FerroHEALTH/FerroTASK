// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operators an expression applies: binary and unary operators,
//! arithmetic, quantifiers, case tables and matches, equality and interval
//! membership (CDS 3.0.0 draft master04, "The EL profile").

use super::{
    Adapter, Fault, Locals, Logic, Reasons, Run, any, interval_value, literal_value, or, state_of,
    truth,
};
use crate::evaluate::compare::{self, Compared};
use crate::evaluate::number::{self, Number};
use crate::evaluate::time::Truth;
use crate::evaluate::value::{self, State};
use openehr_lang::v1_1::el::ast::Expr;
use openehr_lang::v1_1::el::value::{ElIntervalValue, ElValue};
use openehr_lang::v1_1::el::{ElMatcher, ElPrimitive};

impl Run<'_> {
    /// A binary operator.
    pub(super) fn binary(
        &self,
        function: &str,
        symbol: &str,
        left: &Expr,
        right: &Expr,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        if let Some(logic) = Logic::of(function) {
            let a = truth(&self.eval(left, locals, why)?);
            // NOTE: CDS master04 rule 3: `False and x` is `False` and `True or x` is `True`,
            // so the right operand is not read when the left decides.
            match (logic, a) {
                (Logic::And, Some(false)) => return Ok(State::boolean(false)),
                (Logic::Or, Some(true)) | (Logic::Implies, Some(false)) => {
                    return Ok(State::boolean(true));
                }
                _ => {}
            }
            let b = truth(&self.eval(right, locals, why)?);
            return Ok(state_of(logic.apply(a, b)));
        }
        let a = self.eval(left, locals, why)?;
        let b = self.eval(right, locals, why)?;
        let (State::Present(a), State::Present(b)) = (a, b) else {
            return Ok(State::Unknown);
        };
        match function {
            "equal"
            | "not_equal"
            | "less_than"
            | "less_than_or_equal"
            | "greater_than"
            | "greater_than_or_equal" => {
                let held = compare::relation(self, function, &a, &b);
                Ok(state_of(self.held(held, symbol)))
            }
            _ => Ok(self.arithmetic(function, symbol, &a, &b)),
        }
    }

    /// Records the message a comparison that gave unknown carries.
    pub(crate) fn held(&self, held: Compared, subject: &str) -> Truth {
        match held {
            Compared::Truth(truth) => truth,
            Compared::NotConvertible => {
                self.shared.inform("unit_not_convertible", subject, None);
                None
            }
            Compared::Unmatched(id) => {
                self.shared
                    .inform("terminology_unmatched", subject, Some(id));
                None
            }
        }
    }

    /// An arithmetic operator over two present values.
    fn arithmetic(&self, function: &str, symbol: &str, a: &ElValue, b: &ElValue) -> State {
        if let (ElValue::String(a), ElValue::String(b), "add") = (a, b, function) {
            return State::Present(ElValue::String(format!("{a}{b}")));
        }
        if value::rm_class(a) == Some("DV_QUANTITY") || value::rm_class(b) == Some("DV_QUANTITY") {
            return match compare::quantity_arithmetic(function, a, b) {
                Ok(value) => State::Present(value),
                Err(compare::QuantityFault::NotConvertible) => {
                    self.shared.inform("unit_not_convertible", symbol, None);
                    State::Unknown
                }
                Err(compare::QuantityFault::Undefined) => self.undefined(symbol),
            };
        }
        match (Number::of(a), Number::of(b)) {
            (Some(a), Some(b)) => match number::arithmetic(function, a, b) {
                Ok(result) => State::Present(result.value()),
                Err(number::Undefined) => self.undefined(symbol),
            },
            _ => self.undefined(symbol),
        }
    }

    /// An operation with no value: unknown, with `arithmetic_undefined`
    /// (master04, "Numbers").
    pub(crate) fn undefined(&self, subject: &str) -> State {
        self.shared.inform("arithmetic_undefined", subject, None);
        State::Unknown
    }

    /// A unary operator.
    pub(super) fn unary(
        &self,
        function: &str,
        symbol: &str,
        state: &State,
    ) -> Result<State, Fault> {
        if function == "negation" {
            return Ok(state_of(truth(state).map(|held| !held)));
        }
        let State::Present(value) = state else {
            return Ok(State::Unknown);
        };
        if value::rm_class(value) == Some("DV_QUANTITY") {
            return Ok(
                compare::quantity_arithmetic("multiply", value, &ElValue::Integer(-1))
                    .map_or_else(|_| self.undefined(symbol), State::Present),
            );
        }
        match Number::of(value) {
            Some(n) if function == "subtract" || symbol == "-" => Ok(number::negate(n)
                .map_or_else(|_| self.undefined(symbol), |n| State::Present(n.value()))),
            Some(n) => Ok(State::Present(n.value())),
            None => Err(Fault::engine(format!(
                "`{symbol}` on a value that is no number"
            ))),
        }
    }

    /// `for_all` and `there_exists` (master04 rule 7).
    pub(super) fn quantified(
        &self,
        universal: bool,
        variable: &str,
        collection: &Expr,
        condition: &Expr,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        let items = match self.eval(collection, locals, why)? {
            State::Present(
                ElValue::List(items)
                | ElValue::Set(items)
                | ElValue::Array(items)
                | ElValue::Tuple(items),
            ) => items,
            State::Present(_) => {
                return Err(Fault::engine("a quantifier over a value that is no list"));
            }
            State::Absent | State::Unknown => return Ok(State::Unknown),
        };
        let mut unknown = false;
        for item in items {
            let mut inner = locals.clone();
            inner.push((variable.to_owned(), State::Present(item)));
            match truth(&self.eval(condition, &inner, why)?) {
                Some(held) if held != universal => return Ok(State::boolean(held)),
                Some(_) => {}
                None => unknown = true,
            }
        }
        Ok(if unknown {
            State::Unknown
        } else {
            State::boolean(universal)
        })
    }

    /// A case table: the first range the subject lies in gives the result.
    pub(super) fn case_table(
        &self,
        subject: &Expr,
        branches: &[(ElPrimitive, Expr)],
        otherwise: Option<&Expr>,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        let State::Present(value) = self.eval(subject, locals, why)? else {
            return Ok(State::Unknown);
        };
        for (range, result) in branches {
            let held = match range {
                ElPrimitive::Interval(interval) => {
                    self.in_interval(&value, &interval_value(interval)?)
                }
                ElPrimitive::Value(literal) => self.equal(&value, &literal_value(literal)),
                ElPrimitive::List(values)
                | ElPrimitive::Array(values)
                | ElPrimitive::Set(values) => any(values
                    .iter()
                    .map(|literal| self.equal(&value, &literal_value(literal)))),
                ElPrimitive::Map(_) => return Err(Fault::engine("a map as a case table range")),
            };
            match held {
                Some(true) => return self.eval(result, locals, why),
                Some(false) => {}
                None => return Ok(State::Unknown),
            }
        }
        otherwise.map_or(Ok(State::Absent), |result| self.eval(result, locals, why))
    }

    /// `subject matches { … }`.
    pub(super) fn matches(
        &self,
        expr: &Expr,
        subject: &Expr,
        matcher: &ElMatcher,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        let State::Present(value) = self.eval(subject, locals, why)? else {
            return Ok(State::Unknown);
        };
        let held = match matcher {
            ElMatcher::Values(values) => any(values
                .iter()
                .map(|literal| self.equal(&value, &literal_value(literal)))),
            ElMatcher::Intervals(intervals) => {
                let mut found = Some(false);
                for interval in intervals {
                    found = or(found, self.in_interval(&value, &interval_value(interval)?));
                }
                found
            }
            ElMatcher::Regex(_) | ElMatcher::Pattern { .. } => {
                // NOTE: CDS master04, "The EL profile": a regular expression or a pattern
                // matches as EL defines it, through `openehr-lang`'s evaluator, over the
                // subject already known to be present.
                let adapter = Adapter { run: self, locals };
                return match openehr_lang::v1_1::el::eval::evaluate(expr, &adapter) {
                    Ok(found) => Ok(State::or_unknown(found)),
                    Err(error) => Err(Fault::engine(error.to_string())),
                };
            }
        };
        Ok(state_of(held))
    }

    /// `a = b` with master04's equality, its message recorded.
    pub(crate) fn equal(&self, a: &ElValue, b: &ElValue) -> Truth {
        let held = compare::relation(self, "equal", a, b);
        self.held(held, "=")
    }

    /// Whether `value` lies in `interval`, by the ordering of master04 and
    /// master05.
    pub(crate) fn in_interval(&self, value: &ElValue, interval: &ElIntervalValue) -> Truth {
        let lower = interval
            .lower
            .as_ref()
            .map_or(Some(true), |(bound, included)| {
                let function = if *included {
                    "greater_than_or_equal"
                } else {
                    "greater_than"
                };
                let held = compare::relation(self, function, value, bound);
                self.held(held, "matches")
            });
        let upper = interval
            .upper
            .as_ref()
            .map_or(Some(true), |(bound, included)| {
                let function = if *included {
                    "less_than_or_equal"
                } else {
                    "less_than"
                };
                let held = compare::relation(self, function, value, bound);
                self.held(held, "matches")
            });
        Logic::And.apply(lower, upper)
    }
}
