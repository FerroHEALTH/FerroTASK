// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The walks over an expression tree before it is typed: the EL profile and
//! the names (CDS master04, "The EL profile", "The type environment"), and
//! the temporal, quantity and interval forms refused at load (master04,
//! "Quantities"; master05; master13 `L-EXPR-TEMPORAL`, `L-EXPR-QUANTITY`,
//! `L-EXPR-INTERVAL`).

use std::collections::BTreeSet;

use openehr_lang::v1_1::el;
use openehr_lang::v1_1::el::ast::{Expr, ExprKind};
use openehr_lang::v1_1::el::types::{ElType, Operands, TypeEnv};
use openehr_lang::v1_1::el::{ElInterval, ElLiteral, ElOperator, ElPrimitive};

use crate::expression::scope::{Env, Scope, is_alias_type, is_context_feature};
use crate::expression::{ExpressionError, ExpressionErrorKind};

/// What an expression reads from the caller's scope.
#[derive(Debug, Default)]
pub(super) struct Reads {
    pub(super) features: BTreeSet<String>,
    pub(super) qualified: BTreeSet<(String, String)>,
}

/// The relations of `DECISION_CONTEXT` that take intervals (CDS master05,
/// "Intervals" and "Timing relations").
const RELATIONS: &[&str] = &[
    "before",
    "after",
    "meets",
    "met_by",
    "overlaps",
    "overlapped_by",
    "starts",
    "started_by",
    "during",
    "contains",
    "finishes",
    "finished_by",
    "same_as",
];

fn refuse(at: usize, kind: ExpressionErrorKind) -> ExpressionError {
    ExpressionError { at, kind }
}

fn profile(at: usize, construct: &'static str) -> ExpressionError {
    refuse(at, ExpressionErrorKind::Profile { construct })
}

/// Refuses the constructs the profile refuses, the names that resolve to
/// nothing and the bound variables that shadow a name, and collects the
/// names the expression reads.
pub(super) fn screen(
    tree: &Expr,
    scope: &Scope,
    openehr_codes: &[&str],
) -> Result<Reads, ExpressionError> {
    let mut screen = Screen {
        scope,
        openehr_codes,
        locals: Vec::new(),
        reads: Reads::default(),
    };
    screen.walk(tree)?;
    Ok(screen.reads)
}

struct Screen<'a> {
    scope: &'a Scope,
    openehr_codes: &'a [&'a str],
    locals: Vec<String>,
    reads: Reads,
}

impl Screen<'_> {
    fn is_local(&self, name: &str) -> bool {
        self.locals.iter().any(|local| local == name)
    }

    /// The alias an unscoped, argument-free name denotes, if it is one.
    fn alias_of<'e>(&self, expr: &'e Expr) -> Option<&'e str> {
        match &expr.kind {
            ExprKind::Feature {
                scoper: None,
                name,
                args: None,
            } if !self.is_local(name)
                && !self.scope.has_feature(name)
                && self.scope.alias(name).is_some() =>
            {
                Some(name)
            }
            _ => None,
        }
    }

    fn walk(&mut self, expr: &Expr) -> Result<(), ExpressionError> {
        let at = expr.at;
        match &expr.kind {
            ExprKind::Literal(literal) => literal_profile(literal, self.openehr_codes, at),
            ExprKind::Structure(structure) => primitive_profile(structure, self.openehr_codes, at),
            ExprKind::ResultRef => Err(profile(at, "`Result`")),
            ExprKind::Attached(_) => Err(profile(at, "the `attached()` predicate")),
            ExprKind::SelfRef | ExprKind::BoundVariable(_) | ExprKind::TypeRef(_) => Ok(()),
            ExprKind::Feature { scoper, name, args } => {
                self.feature(scoper.as_deref(), name, args.as_deref(), at)
            }
            ExprKind::Binary { left, right, .. } => {
                self.walk(left)?;
                self.walk(right)
            }
            ExprKind::Unary { operand, .. } => self.walk(operand),
            ExprKind::Quantified {
                variable,
                collection,
                condition,
                ..
            } => {
                self.walk(collection)?;
                if self.is_local(variable)
                    || self.scope.declares(variable)
                    || is_context_feature(variable)
                {
                    return Err(refuse(
                        at,
                        ExpressionErrorKind::Shadow {
                            name: variable.clone(),
                        },
                    ));
                }
                self.locals.push(variable.clone());
                let walked = self.walk(condition);
                self.locals.pop();
                walked
            }
            ExprKind::Tuple(items) => items.iter().try_for_each(|item| self.walk(item)),
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => {
                self.walk(condition)?;
                self.walk(then)?;
                self.walk(otherwise)
            }
            ExprKind::Matches { subject, .. } => self.walk(subject),
            ExprKind::ConditionTable {
                branches,
                otherwise,
            } => {
                for (condition, value) in branches {
                    self.walk(condition)?;
                    self.walk(value)?;
                }
                otherwise
                    .as_deref()
                    .map_or(Ok(()), |value| self.walk(value))
            }
            ExprKind::CaseTable {
                subject,
                branches,
                otherwise,
            } => {
                self.walk(subject)?;
                for (range, value) in branches {
                    primitive_profile(range, self.openehr_codes, value.at)?;
                    self.walk(value)?;
                }
                otherwise
                    .as_deref()
                    .map_or(Ok(()), |value| self.walk(value))
            }
        }
    }

    fn feature(
        &mut self,
        scoper: Option<&Expr>,
        name: &str,
        args: Option<&[Expr]>,
        at: usize,
    ) -> Result<(), ExpressionError> {
        for arg in args.unwrap_or_default() {
            self.walk(arg)?;
        }
        if let Some(scoper) = scoper {
            if let Some(alias) = self.alias_of(scoper) {
                if self.scope.alias(alias).is_some_and(|s| s.has_feature(name)) {
                    self.reads
                        .qualified
                        .insert((alias.to_owned(), name.to_owned()));
                    return Ok(());
                }
                return Err(refuse(
                    at,
                    ExpressionErrorKind::Name {
                        qualifier: Some(alias.to_owned()),
                        name: name.to_owned(),
                    },
                ));
            }
            if matches!(scoper.kind, ExprKind::TypeRef(_)) && args.is_some() {
                return Err(profile(at, "a static function call on a type reference"));
            }
            return self.walk(scoper);
        }
        if args.is_none() && self.is_local(name) {
            return Ok(());
        }
        if self.scope.has_feature(name) {
            self.reads.features.insert(name.to_owned());
            return Ok(());
        }
        if self.scope.alias(name).is_some() {
            return Err(profile(at, "an import alias outside a qualifier"));
        }
        if is_context_feature(name) {
            return Ok(());
        }
        Err(refuse(
            at,
            ExpressionErrorKind::Name {
                qualifier: None,
                name: name.to_owned(),
            },
        ))
    }
}

/// Refuses a terminology code in the openEHR form, except `[openehr::<code>]`
/// for a code of `openehr_codes`, the group the place expects.
fn literal_profile(
    literal: &ElLiteral,
    openehr_codes: &[&str],
    at: usize,
) -> Result<(), ExpressionError> {
    let ElLiteral::TermCode(code) = literal else {
        return Ok(());
    };
    if !code.contains("::") {
        return Ok(());
    }
    // NOTE: PROC 2.0.0 draft, "The expression profile": `[openehr::<code>]` stands only for a code of the group the place expects.
    let admitted = code
        .strip_prefix("[openehr::")
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|code_string| openehr_codes.contains(&code_string));
    if admitted {
        return Ok(());
    }
    // NOTE: CDS master04, "The EL profile": every other code in the openEHR form `#terminology::code` is refused.
    Err(profile(at, "a terminology code in the openEHR form"))
}

fn primitive_profile(
    primitive: &ElPrimitive,
    openehr_codes: &[&str],
    at: usize,
) -> Result<(), ExpressionError> {
    match primitive {
        ElPrimitive::Value(literal) => literal_profile(literal, openehr_codes, at),
        ElPrimitive::List(items) | ElPrimitive::Array(items) | ElPrimitive::Set(items) => items
            .iter()
            .try_for_each(|literal| literal_profile(literal, openehr_codes, at)),
        ElPrimitive::Interval(_) => Ok(()),
        ElPrimitive::Map(entries) => entries.iter().try_for_each(|(key, value)| {
            literal_profile(key, openehr_codes, at)?;
            primitive_profile(value, openehr_codes, at)
        }),
    }
}

/// The environment with the quantifier variables in scope, innermost last.
struct Locals<'a> {
    env: &'a Env<'a>,
    locals: Vec<(String, ElType)>,
}

impl TypeEnv for Locals<'_> {
    fn feature(
        &self,
        scope: el::types::Scope<'_>,
        name: &str,
        args: Option<&[ElType]>,
    ) -> Option<ElType> {
        if matches!(scope, el::types::Scope::Context)
            && args.is_none()
            && let Some((_, ty)) = self.locals.iter().rev().find(|(local, _)| local == name)
        {
            return Some(ty.clone());
        }
        self.env.feature(scope, name, args)
    }

    fn is_type(&self, name: &str) -> bool {
        self.env.is_type(name)
    }

    fn model_conforms(&self, sub: &str, sup: &str) -> bool {
        self.env.model_conforms(sub, sup)
    }

    fn operator(&self, operator: ElOperator, operands: Operands<'_>) -> Option<ElType> {
        self.env.operator(operator, operands)
    }

    fn conversion(&self, from: &ElType) -> Option<ElType> {
        self.env.conversion(from)
    }
}

/// Refuses the temporal, quantity and interval forms the drafts refuse at
/// load, typing each operand it needs; an operand that does not type is
/// left to the full check, which refuses it.
pub(super) fn forms(tree: &Expr, env: &Env<'_>) -> Result<(), ExpressionError> {
    let mut locals = Locals {
        env,
        locals: Vec::new(),
    };
    walk_forms(tree, &mut locals)
}

fn type_of(expr: &Expr, env: &Locals<'_>) -> Option<ElType> {
    // NOTE: no specification governs this: our own design; an operand that
    // does not type here is refused by the full check that follows.
    el::check::check(expr, env)
        .ok()
        .filter(|ty| !is_alias_type(ty))
}

fn is_point(ty: &ElType) -> bool {
    matches!(ty, ElType::Date | ElType::DateTime | ElType::Time)
        || matches!(ty, ElType::Model(m) if m == "DV_DATE" || m == "DV_DATE_TIME" || m == "DV_TIME")
}

fn is_duration(ty: &ElType) -> bool {
    matches!(ty, ElType::Duration) || matches!(ty, ElType::Model(m) if m == "DV_DURATION")
}

fn is_date(ty: &ElType) -> bool {
    matches!(ty, ElType::Date) || matches!(ty, ElType::Model(m) if m == "DV_DATE")
}

fn is_date_time(ty: &ElType) -> bool {
    matches!(ty, ElType::DateTime) || matches!(ty, ElType::Model(m) if m == "DV_DATE_TIME")
}

fn is_quantity(ty: &ElType) -> bool {
    matches!(ty, ElType::Model(m) if m == "DV_QUANTITY")
}

fn walk_forms(expr: &Expr, env: &mut Locals<'_>) -> Result<(), ExpressionError> {
    let at = expr.at;
    match &expr.kind {
        ExprKind::Binary {
            operator,
            left,
            right,
        } => {
            walk_forms(left, env)?;
            walk_forms(right, env)?;
            let (Some(l), Some(r)) = (type_of(left, env), type_of(right, env)) else {
                return Ok(());
            };
            binary_form(operator.function, &l, &r, at)
        }
        ExprKind::Unary { operand, .. } | ExprKind::Attached(operand) => walk_forms(operand, env),
        ExprKind::Feature { scoper, name, args } => {
            if let Some(scoper) = scoper {
                walk_forms(scoper, env)?;
            }
            for arg in args.as_deref().unwrap_or_default() {
                walk_forms(arg, env)?;
            }
            match (scoper, args) {
                (None, Some(args)) => call_form(name, args, env, at),
                _ => Ok(()),
            }
        }
        ExprKind::Quantified {
            variable,
            collection,
            condition,
            ..
        } => {
            walk_forms(collection, env)?;
            let item = type_of(collection, env)
                .and_then(|ty| ty.item_type().cloned())
                .unwrap_or(ElType::Any);
            env.locals.push((variable.clone(), item));
            let walked = walk_forms(condition, env);
            env.locals.pop();
            walked
        }
        ExprKind::Tuple(items) => items.iter().try_for_each(|item| walk_forms(item, env)),
        ExprKind::Conditional {
            condition,
            then,
            otherwise,
        } => {
            walk_forms(condition, env)?;
            walk_forms(then, env)?;
            walk_forms(otherwise, env)
        }
        ExprKind::Matches { subject, .. } => walk_forms(subject, env),
        ExprKind::ConditionTable {
            branches,
            otherwise,
        } => {
            for (condition, value) in branches {
                walk_forms(condition, env)?;
                walk_forms(value, env)?;
            }
            otherwise
                .as_deref()
                .map_or(Ok(()), |value| walk_forms(value, env))
        }
        ExprKind::CaseTable {
            subject,
            branches,
            otherwise,
        } => {
            walk_forms(subject, env)?;
            for (_, value) in branches {
                walk_forms(value, env)?;
            }
            otherwise
                .as_deref()
                .map_or(Ok(()), |value| walk_forms(value, env))
        }
        ExprKind::Literal(_)
        | ExprKind::Structure(_)
        | ExprKind::SelfRef
        | ExprKind::ResultRef
        | ExprKind::BoundVariable(_)
        | ExprKind::TypeRef(_) => Ok(()),
    }
}

fn binary_form(function: &str, l: &ElType, r: &ElType, at: usize) -> Result<(), ExpressionError> {
    let temporal = |form| Err(refuse(at, ExpressionErrorKind::Temporal { form }));
    match function {
        // NOTE: CDS master05, "Arithmetic on time": `+` and `-` between a
        // point and a duration, or two points, are refused; `plus`,
        // `minus` and the `*_between` functions say what they mean.
        "add" | "subtract"
            if (is_point(l) && is_duration(r)) || (is_duration(l) && is_point(r)) =>
        {
            temporal("`+` or `-` between a temporal point and a duration")
        }
        "add" | "subtract" if is_point(l) && is_point(r) => {
            temporal("`+` or `-` between two temporal points")
        }
        "equal"
        | "not_equal"
        | "less_than"
        | "less_than_or_equal"
        | "greater_than"
        | "greater_than_or_equal"
            if (is_date(l) && is_date_time(r)) || (is_date_time(l) && is_date(r)) =>
        {
            temporal("a date compared with a date-time")
        }
        // NOTE: CDS master04, "Quantities": multiplication and division of
        // two quantities are refused at load.
        "multiply" | "divide" if is_quantity(l) && is_quantity(r) => {
            Err(refuse(at, ExpressionErrorKind::Quantity))
        }
        _ => Ok(()),
    }
}

fn call_form(
    name: &str,
    args: &[Expr],
    env: &Locals<'_>,
    at: usize,
) -> Result<(), ExpressionError> {
    if env.env.declares_feature(name) {
        return Ok(());
    }
    if name == "plus" || name == "minus" {
        if let [
            point,
            Expr {
                kind: ExprKind::Literal(ElLiteral::Duration(text)),
                ..
            },
        ] = args
        {
            // NOTE: CDS master05, "Durations": a date moves by calendar
            // components only; the grammar admits a fraction only in seconds.
            if text.contains('T') && type_of(point, env).is_some_and(|ty| is_date(&ty)) {
                return Err(refuse(
                    at,
                    ExpressionErrorKind::Temporal {
                        form: "a date moved by an elapsed component",
                    },
                ));
            }
        }
        return Ok(());
    }
    if RELATIONS.contains(&name) && args.iter().any(excluded_continuous_bound) {
        return Err(refuse(
            at,
            ExpressionErrorKind::Interval {
                relation: name.to_owned(),
            },
        ));
    }
    Ok(())
}

/// Whether `arg` is an interval literal with an excluded bound of a
/// continuous type: a real, a date-time, a time or a duration.
fn excluded_continuous_bound(arg: &Expr) -> bool {
    let ExprKind::Structure(ElPrimitive::Interval(ElInterval::Bounded { lower, upper })) =
        &arg.kind
    else {
        return false;
    };
    [lower, upper].into_iter().flatten().any(|bound| {
        !bound.included
            && matches!(
                bound.value,
                ElLiteral::Real(_)
                    | ElLiteral::DateTime(_)
                    | ElLiteral::Time(_)
                    | ElLiteral::Duration(_)
            )
    })
}
