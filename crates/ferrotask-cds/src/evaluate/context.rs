// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The functions of `DECISION_CONTEXT` (CDS 3.0.0 draft master04, "The
//! decision context"), each over the states of its arguments.

use std::cmp::Ordering;

use openehr_lang::v1_1::el::ast::{Expr, ExprKind};
use openehr_lang::v1_1::el::value::{ElIntervalValue, ElValue};

use crate::evaluate::compare::{self, dv_quantity};
use crate::evaluate::expr::{Fault, Locals, Logic, Reasons, Run, state_of};
use crate::evaluate::number::{self, Number, Rounding};
use crate::evaluate::terminology::{Code, Function, Question, code, value_set};
use crate::evaluate::time::{self, Point, Truth, Unit};
use crate::evaluate::value::{self, State};

/// Calls the function `name` of `DECISION_CONTEXT` with `args`.
pub(crate) fn call(
    run: &Run<'_>,
    name: &str,
    args: Vec<State>,
    exprs: &[Expr],
    why: &mut Reasons,
) -> Result<State, Fault> {
    match name {
        "is_present" | "is_absent" | "is_known" => Ok(presence(name, args.first())),
        "count" => Ok(count(args.first())),
        "in_value_set" | "subsumes" | "subsumed_by" | "equivalent" => {
            terminology(run, name, &args, exprs, why)
        }
        _ => {
            let mut values = Vec::with_capacity(args.len());
            for arg in args {
                match arg {
                    State::Present(value) => values.push(value),
                    // NOTE: CDS master04 rule 2: a function gives unknown when any operand
                    // is absent or unknown.
                    State::Absent | State::Unknown => return Ok(State::Unknown),
                }
            }
            present(run, name, &values)
        }
    }
}

/// The presence functions (master04 rule 4).
fn presence(name: &str, arg: Option<&State>) -> State {
    let present = match arg {
        Some(State::Present(_)) => Some(true),
        Some(State::Absent) => Some(false),
        Some(State::Unknown) | None => None,
    };
    match name {
        "is_present" => state_of(present),
        "is_absent" => state_of(present.map(|p| !p)),
        _ => State::boolean(!matches!(arg, Some(State::Unknown))),
    }
}

/// `count`: the number of items whatever their state (master04 rule 8).
fn count(arg: Option<&State>) -> State {
    match arg {
        Some(State::Present(
            ElValue::List(items) | ElValue::Set(items) | ElValue::Array(items),
        )) => i32::try_from(items.len())
            .map_or(State::Unknown, |n| State::Present(ElValue::Integer(n))),
        // NOTE: CDS master04 rule 9: `count` is one of the constructs that gives a present
        // value from an absent one; an absent list holds no item.
        Some(State::Absent) => State::Present(ElValue::Integer(0)),
        _ => State::Unknown,
    }
}

/// `null_flavour(x)` (master04 rule 10): the `ELEMENT.null_flavour` of an
/// absent element of a row, else absent.
pub(crate) fn null_flavour(
    run: &Run<'_>,
    args: &[Expr],
    locals: &Locals,
    why: &mut Reasons,
) -> Result<State, Fault> {
    let Some(arg) = args.first() else {
        return Err(Fault::engine("null_flavour takes one argument"));
    };
    if let ExprKind::Feature {
        scoper: Some(scoper),
        name,
        args: None,
    } = &arg.kind
        && let State::Present(ElValue::Object(object)) = run.eval(scoper, locals, why)?
        && let Some(row) = object.downcast::<value::Record>()
    {
        return Ok(State::or_absent(row.null_flavour(name)));
    }
    let _state: State = run.eval(arg, locals, why)?;
    Ok(State::Absent)
}

/// The argument at `i`.
fn argument<'v>(name: &str, args: &'v [ElValue], i: usize) -> Result<&'v ElValue, Fault> {
    args.get(i)
        .ok_or_else(|| Fault::engine(format!("`{name}` misses an argument")))
}

/// A function over present arguments.
fn present(run: &Run<'_>, name: &str, args: &[ElValue]) -> Result<State, Fault> {
    if let Some(state) = temporal(run, name, args)? {
        return Ok(state);
    }
    numeric(run, name, args)
}

/// A temporal function of master05, `None` for another name.
fn temporal(run: &Run<'_>, name: &str, args: &[ElValue]) -> Result<Option<State>, Fault> {
    let clock = run.clock();
    let arg = |i: usize| argument(name, args, i);
    let point = |i: usize| -> Result<(Point, time::Kind), Fault> {
        Point::of(arg(i)?).ok_or_else(|| Fault::engine(format!("`{name}` takes a temporal value")))
    };
    let int = |n: Option<i64>, run: &Run<'_>| match n.and_then(|n| i32::try_from(n).ok()) {
        Some(n) => State::Present(ElValue::Integer(n)),
        None => {
            if n.is_some() {
                run.undefined(name)
            } else {
                State::Unknown
            }
        }
    };
    Ok(Some(match name {
        "now" => State::Present(ElValue::DateTime(time::written(time::now(clock)))),
        "today" => State::Present(ElValue::Date(time::written(time::today(clock)))),
        "time_zone" => State::Present(ElValue::String(
            clock.zone().iana_name().unwrap_or_default().to_owned(),
        )),
        "plus" | "minus" => {
            let (t, kind) = point(0)?;
            let d =
                time::duration(arg(1)?).ok_or_else(|| Fault::engine("plus takes a duration"))?;
            let d = if name == "minus" { d.negated() } else { d };
            State::or_unknown(time::plus(t, &d, clock).map(|moved| time::value(moved, kind)))
        }
        "years_between" | "months_between" | "weeks_between" | "days_between" => {
            let unit = match name {
                "years_between" => Unit::Years,
                "months_between" => Unit::Months,
                "weeks_between" => Unit::Weeks,
                _ => Unit::Days,
            };
            int(time::between(unit, point(0)?.0, point(1)?.0, clock), run)
        }
        "age_in_years" | "age_in_months" | "age_in_days" => {
            let unit = match name {
                "age_in_years" => Unit::Years,
                "age_in_months" => Unit::Months,
                _ => Unit::Days,
            };
            let birth = time::birth_date(point(0)?.0);
            int(time::between(unit, birth, time::today(clock), clock), run)
        }
        "hours_between" | "minutes_between" | "seconds_between" => {
            let unit = match name {
                "hours_between" => 3600,
                "minutes_between" => 60,
                _ => 1,
            };
            State::or_unknown(
                time::elapsed(point(0)?.0, point(1)?.0, clock)
                    .and_then(|d| d.as_secs().checked_div(unit))
                    .map(ElValue::Integer64),
            )
        }
        "elapsed" => State::or_unknown(
            time::elapsed(point(0)?.0, point(1)?.0, clock)
                .map(|d| ElValue::Duration(time::elapsed_text(d))),
        ),
        "date_of" => State::or_unknown(
            time::date_of(point(0)?.0, clock).map(|day| ElValue::Date(time::written(day))),
        ),
        "within" | "before_within" | "after_within" => {
            let (a, b) = (arg(0)?, arg(1)?);
            let d = time::duration(arg(2)?)
                .ok_or_else(|| Fault::engine("a window takes a duration"))?;
            state_of(within(run, name, a, b, &d)?)
        }
        "before" | "after" | "meets" | "met_by" | "overlaps" | "overlapped_by" | "starts"
        | "started_by" | "during" | "contains" | "finishes" | "finished_by" | "same_as" => {
            state_of(allen(run, name, arg(0)?, arg(1)?))
        }
        _ => return Ok(None),
    }))
}

/// A numeric, aggregate or quantity function of master04.
fn numeric(run: &Run<'_>, name: &str, args: &[ElValue]) -> Result<State, Fault> {
    let arg = |i: usize| argument(name, args, i);
    Ok(match name {
        "sum" | "min" | "max" | "mean" => aggregate(run, name, arg(0)?),
        "round" | "floor" | "ceiling" | "truncate" => {
            let x = Number::of(arg(0)?).ok_or_else(|| Fault::engine("rounding takes a number"))?;
            let places = Number::of(arg(1)?).and_then(|n| match n {
                Number::Integer(n) => u32::try_from(n).ok(),
                Number::Integer64(n) => u32::try_from(n).ok(),
                Number::Real(_) => None,
            });
            let rounding = match name {
                "round" => Rounding::HalfAwayFromZero,
                "floor" => Rounding::Floor,
                "ceiling" => Rounding::Ceiling,
                _ => Rounding::Truncate,
            };
            match places.and_then(|p| number::round_with(x.real(), p, rounding)) {
                Some(x) => State::Present(ElValue::Double(x)),
                None => run.undefined(name),
            }
        }
        "abs" | "exp" | "ln" | "log10" | "sqrt" | "sin" | "cos" | "power" => {
            let x = Number::of(arg(0)?)
                .ok_or_else(|| Fault::engine("a real function takes a number"))?
                .real();
            let result = match name {
                "abs" => x.abs(),
                "exp" => libm::exp(x),
                "ln" if x > 0.0 => libm::log(x),
                "log10" if x > 0.0 => libm::log10(x),
                "sqrt" if x >= 0.0 => libm::sqrt(x),
                "sin" => libm::sin(x),
                "cos" => libm::cos(x),
                "power" => {
                    let y = Number::of(arg(1)?)
                        .ok_or_else(|| Fault::engine("power takes a number"))?
                        .real();
                    libm::pow(x, y)
                }
                _ => f64::NAN,
            };
            match number::finite(result) {
                Ok(n) => State::Present(n.value()),
                Err(number::Undefined) => run.undefined(name),
            }
        }
        "convert" | "magnitude_in" => {
            let unit = match arg(1)? {
                ElValue::String(unit) => unit.clone(),
                _ => return Err(Fault::engine("a conversion takes a unit")),
            };
            let quantity = dv_quantity(arg(0)?)
                .ok_or_else(|| Fault::engine("a conversion takes a quantity"))?;
            let Some(magnitude) = ferrotask_engine::quantity::convert(&quantity, &unit) else {
                run.shared.inform("unit_not_convertible", name, None);
                return Ok(State::Unknown);
            };
            if name == "magnitude_in" {
                return Ok(State::Present(ElValue::Double(magnitude)));
            }
            let mut json = value::rm_json(arg(0)?)
                .cloned()
                .ok_or_else(|| Fault::engine("a quantity"))?;
            if let Some(units) = json.get_mut("units") {
                *units = unit.into();
            }
            let base = value::rm_object(&json).ok_or_else(|| Fault::engine("a quantity"))?;
            State::or_unknown(compare::with_magnitude(&base, magnitude).ok())
        }
        _ => {
            return Err(Fault::engine(format!(
                "`{name}` is no function of DECISION_CONTEXT"
            )));
        }
    })
}

/// `within`, `before_within` and `after_within` (master05, "Intervals and
/// relations", Offsets).
fn within(
    run: &Run<'_>,
    name: &str,
    a: &ElValue,
    b: &ElValue,
    d: &ferrotask_engine::temporal::Duration,
) -> Result<Truth, Fault> {
    let clock = run.clock();
    let (Some((pa, _)), Some((pb, _))) = (Point::of(a), Point::of(b)) else {
        return Err(Fault::engine("a window relation takes two temporal values"));
    };
    let low = time::plus(pb, &d.negated(), clock);
    let high = time::plus(pb, d, clock);
    let relate =
        |f: &str, x: Option<Point>, y: Option<Point>| -> Truth { time::relate(f, x?, y?, clock) };
    Ok(match name {
        "within" => Logic::And.apply(
            relate("less_than_or_equal", low, Some(pa)),
            relate("less_than_or_equal", Some(pa), high),
        ),
        "before_within" => Logic::And.apply(
            relate("less_than_or_equal", low, Some(pa)),
            relate("less_than", Some(pa), Some(pb)),
        ),
        _ => Logic::And.apply(
            relate("less_than", Some(pb), Some(pa)),
            relate("less_than_or_equal", Some(pa), high),
        ),
    })
}

/// A closed interval for a relation: its bounds, `None` for unbounded.
struct Closed {
    lower: Option<ElValue>,
    upper: Option<ElValue>,
    point: bool,
}

/// Puts a point or an interval in closed form (master05, "Intervals and
/// relations", Normal form); `None` when an excluded bound of a continuous
/// type cannot be closed, which gives unknown.
fn closed(value: &ElValue) -> Option<Closed> {
    let ElValue::Interval(ElIntervalValue { lower, upper }) = value else {
        return Some(Closed {
            lower: Some(value.clone()),
            upper: Some(value.clone()),
            point: true,
        });
    };
    let close = |bound: &Option<(Box<ElValue>, bool)>, step: i64| -> Option<Option<ElValue>> {
        let Some((value, included)) = bound else {
            return Some(None);
        };
        if *included {
            return Some(Some((**value).clone()));
        }
        Some(Some(match &**value {
            ElValue::Integer(n) => ElValue::Integer(n.checked_add(i32::try_from(step).ok()?)?),
            ElValue::Integer64(n) => ElValue::Integer64(n.checked_add(step)?),
            other => {
                let (point, kind) = Point::of(other)?;
                if !time::is_date(point) {
                    return None;
                }
                time::value(time::shift_day(point, step)?, kind)
            }
        }))
    };
    Some(Closed {
        lower: close(lower, 1)?,
        upper: close(upper, -1)?,
        point: false,
    })
}

/// Allen's relations (master05, "Intervals and relations").
fn allen(run: &Run<'_>, name: &str, a: &ElValue, b: &ElValue) -> Truth {
    let (a, b) = (closed(a)?, closed(b)?);
    // NOTE: CDS master05, "Intervals and relations": an unbounded side compares as less
    // than, or greater than, every value.
    let cmp =
        |x: &Option<ElValue>, low_x: bool, y: &Option<ElValue>, low_y: bool| -> Option<Ordering> {
            match (x, y) {
                (Some(x), Some(y)) => crate::evaluate::expr::ordering(run, x, y),
                (None, None) if low_x == low_y => Some(Ordering::Equal),
                (None, _) => Some(if low_x {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }),
                (_, None) => Some(if low_y {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }),
            }
        };
    let succ_lt = |x: &Option<ElValue>, y: &Option<ElValue>| -> Truth {
        let succ = successor(x.as_ref()?);
        match succ {
            Some(s) => Some(cmp(&Some(s), false, y, true)?.is_lt()),
            None => Some(cmp(x, false, y, true)?.is_lt()),
        }
    };
    let (al, au, bl, bu) = (&a.lower, &a.upper, &b.lower, &b.upper);
    let lt = |x: &Option<ElValue>, lx: bool, y: &Option<ElValue>, ly: bool| {
        cmp(x, lx, y, ly).map(Ordering::is_lt)
    };
    let le = |x: &Option<ElValue>, lx: bool, y: &Option<ElValue>, ly: bool| {
        cmp(x, lx, y, ly).map(Ordering::is_le)
    };
    let eq = |x: &Option<ElValue>, lx: bool, y: &Option<ElValue>, ly: bool| {
        cmp(x, lx, y, ly).map(Ordering::is_eq)
    };
    let meets = |au: &Option<ElValue>, bl: &Option<ElValue>| -> Truth {
        match successor(au.as_ref()?) {
            Some(s) => eq(&Some(s), false, bl, true),
            None => eq(au, false, bl, true),
        }
    };
    let and = |x: Truth, y: Truth| Logic::And.apply(x, y);
    match name {
        "before" => succ_lt(au, bl),
        "after" => succ_lt(bu, al),
        "meets" => meets(au, bl),
        "met_by" => meets(bu, al),
        "overlaps" => and(
            and(lt(al, true, bl, true), le(bl, true, au, false)),
            and(lt(au, false, bu, false), meets(au, bl).map(|m| !m)),
        ),
        "overlapped_by" => and(
            and(lt(bl, true, al, true), le(al, true, bu, false)),
            and(lt(bu, false, au, false), meets(bu, al).map(|m| !m)),
        ),
        "starts" => and(eq(al, true, bl, true), lt(au, false, bu, false)),
        "started_by" => and(eq(bl, true, al, true), lt(bu, false, au, false)),
        // NOTE: CDS master05, "Intervals and relations", Points: a point during an interval
        // includes the bounds, as BASE `Interval.has()` reads it.
        "during" if a.point => and(le(bl, true, al, true), le(au, false, bu, false)),
        "during" => and(lt(bl, true, al, true), lt(au, false, bu, false)),
        "contains" if b.point => and(le(al, true, bl, true), le(bu, false, au, false)),
        "contains" => and(lt(al, true, bl, true), lt(bu, false, au, false)),
        "finishes" => and(eq(au, false, bu, false), lt(bl, true, al, true)),
        "finished_by" => and(eq(bu, false, au, false), lt(al, true, bl, true)),
        "same_as" => and(eq(al, true, bl, true), eq(au, false, bu, false)),
        _ => None,
    }
}

/// The next value of a discrete type; `None` for a continuous one.
fn successor(value: &ElValue) -> Option<ElValue> {
    match value {
        ElValue::Integer(n) => Some(ElValue::Integer(n.checked_add(1)?)),
        ElValue::Integer64(n) => Some(ElValue::Integer64(n.checked_add(1)?)),
        other => {
            let (point, kind) = Point::of(other)?;
            time::is_date(point)
                .then(|| time::shift_day(point, 1).map(|next| time::value(next, kind)))
                .flatten()
        }
    }
}

/// `sum`, `min`, `max` and `mean` over a present list (master04 rule 8).
fn aggregate(run: &Run<'_>, name: &str, list: &ElValue) -> State {
    let (ElValue::List(items) | ElValue::Set(items) | ElValue::Array(items)) = list else {
        return State::Unknown;
    };
    let Some(first) = items.first() else {
        return match name {
            // NOTE: CDS master04 rule 8: a sum over no item is 0 of a numeric item type.
            "sum" => State::Present(ElValue::Integer(0)),
            _ => State::Absent,
        };
    };
    match name {
        "sum" | "mean" => {
            let mut total = first.clone();
            for item in items.iter().skip(1) {
                let next = if value::rm_class(&total) == Some("DV_QUANTITY") {
                    compare::quantity_arithmetic("add", &total, item).ok()
                } else {
                    Number::of(&total)
                        .zip(Number::of(item))
                        .and_then(|(a, b)| number::arithmetic("add", a, b).ok())
                        .map(Number::value)
                };
                let Some(next) = next else {
                    return run.undefined(name);
                };
                total = next;
            }
            if name == "sum" {
                return State::Present(total);
            }
            let magnitude = if value::rm_class(&total) == Some("DV_QUANTITY") {
                dv_quantity(&total).map(|q| Number::Real(q.magnitude))
            } else {
                Number::of(&total)
            };
            let count = i32::try_from(items.len()).ok().map(Number::Integer);
            match magnitude.zip(count) {
                Some((total, count)) => number::arithmetic("divide", total, count)
                    .map_or_else(|_| run.undefined(name), |mean| State::Present(mean.value())),
                None => run.undefined(name),
            }
        }
        _ => {
            let mut best = first.clone();
            for item in items.iter().skip(1) {
                let Some(order) = crate::evaluate::expr::ordering(run, item, &best) else {
                    return State::Unknown;
                };
                if (name == "min" && order.is_lt()) || (name == "max" && order.is_gt()) {
                    best = item.clone();
                }
            }
            State::Present(best)
        }
    }
}

/// A terminology function (master07, "The terminology functions").
fn terminology(
    run: &Run<'_>,
    name: &str,
    args: &[State],
    exprs: &[Expr],
    why: &mut Reasons,
) -> Result<State, Fault> {
    let module = run.module.module();
    let function = match name {
        "in_value_set" => Function::InValueSet,
        "subsumes" => Function::Subsumes,
        "subsumed_by" => Function::SubsumedBy,
        _ => Function::Equivalent,
    };
    let mut codes = Vec::new();
    let coded_args = if function == Function::InValueSet {
        1
    } else {
        2
    };
    for arg in args.iter().take(coded_args) {
        let value = match arg {
            // NOTE: CDS master07, "Uncoded or absent values": an absent argument gives absent.
            State::Absent => return Ok(State::Absent),
            State::Unknown => return Ok(State::Unknown),
            State::Present(value) => value,
        };
        match code(module, value) {
            Some(Code::Coded(coding)) => codes.push(coding),
            Some(Code::Uncoded) => return Ok(State::Absent),
            Some(Code::Unmatched(id)) => {
                run.shared.inform("terminology_unmatched", name, Some(id));
                why.insert(format!("{name}()"));
                return Ok(State::Unknown);
            }
            None => return Err(Fault::engine(format!("`{name}` takes a code"))),
        }
    }
    let mut codes = codes.into_iter();
    let code_a = codes
        .next()
        .ok_or_else(|| Fault::engine("a terminology function takes a code"))?;
    let code_b = codes.next();
    let set = if function == Function::InValueSet {
        let set_name = match args.get(1) {
            Some(State::Present(ElValue::String(set))) => set.clone(),
            _ => match exprs.get(1).map(|e| &e.kind) {
                Some(ExprKind::Literal(openehr_lang::v1_1::el::ElLiteral::String(set))) => {
                    set.clone()
                }
                _ => return Err(Fault::engine("in_value_set takes a value set name")),
            },
        };
        Some(
            value_set(module, &set_name)
                .ok_or_else(|| Fault::engine("an unreferenced value set"))?,
        )
    } else {
        None
    };
    if let Some(b) = &code_b
        && b.system != code_a.system
    {
        // NOTE: CDS master07, "Different systems": two codes in different systems give
        // unknown, for `equivalent` as for the subsumption functions.
        why.insert(format!("{name}()"));
        return Ok(State::Unknown);
    }
    let question = Question {
        function,
        code_a,
        code_b,
        value_set: set,
    };
    let answer = run.shared.answers.get(&question).map(|answer| answer.holds);
    if let Some(holds) = answer {
        run.shared.used.borrow_mut().insert(question);
        Ok(State::boolean(holds))
    } else {
        run.shared.pending.borrow_mut().insert(question);
        Ok(State::Unknown)
    }
}
