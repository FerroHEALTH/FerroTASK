// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Decision table input entries.
//!
//! The `cell` grammar (CDS 3.0.0 draft, masterA, Decision table cells;
//! master08, Input entries) reads into tests, and the set of values a cell
//! matches decides overlap and completeness (master08, Load-time checks).

use std::cmp::Ordering;

use openehr_lang::v1_1::el::ast::{ExprKind, parse_expression};
use openehr_lang::v1_1::el::{ElBound, ElInterval, ElLiteral, ElPrimitive};

use ferrotask_tp::id::is_name;

/// A read input entry.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    /// `-`: any value, present, absent or unknown.
    Any,
    /// Tests of which the cell matches when any one does.
    Tests(Vec<Test>),
}

/// One test of a cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Test {
    /// Equality with a literal.
    Equal(Literal),
    /// A comparison with a literal.
    Compare(Comparison, Literal),
    /// Membership in an EL interval literal.
    Interval(ElInterval),
    /// `not(` tests `)`.
    Not(Vec<Test>),
}

/// The comparison of a `comparison` test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// `<`.
    Less,
    /// `<=`.
    LessOrEqual,
    /// `>`.
    Greater,
    /// `>=`.
    GreaterOrEqual,
}

/// A literal of a cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    /// An EL primitive literal.
    El(ElLiteral),
    /// `#name`, a code reference of the module.
    Code(String),
    /// The name of a parameter of the module.
    Parameter(String),
}

/// A cell that does not match the `cell` rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the input entry does not match the cell rule: {reason}")]
pub struct CellError {
    /// What did not match.
    pub reason: String,
}

fn refused(reason: impl Into<String>) -> CellError {
    CellError {
        reason: reason.into(),
    }
}

impl Cell {
    /// Reads `text` by the `cell` rule.
    ///
    /// # Errors
    ///
    /// Returns [`CellError`] when `text` does not match the rule.
    pub fn parse(text: &str) -> Result<Self, CellError> {
        if text == "-" {
            return Ok(Self::Any);
        }
        parse_list(text).map(Self::Tests)
    }

    /// Returns every test of the cell, those inside `not(…)` included.
    #[must_use]
    pub fn tests(&self) -> Vec<&Test> {
        fn walk<'a>(tests: &'a [Test], out: &mut Vec<&'a Test>) {
            for test in tests {
                out.push(test);
                if let Test::Not(inner) = test {
                    walk(inner, out);
                }
            }
        }
        let mut out = Vec::new();
        if let Self::Tests(tests) = self {
            walk(tests, &mut out);
        }
        out
    }
}

/// `test-list = test *( "," *SP test )`, splitting only at top-level commas.
fn parse_list(text: &str) -> Result<Vec<Test>, CellError> {
    let mut tests = Vec::new();
    let mut depth = 0usize;
    let mut in_interval = false;
    let mut in_string = false;
    let mut start = 0;
    for (index, c) in text.char_indices() {
        match c {
            '"' => in_string = !in_string,
            '|' if !in_string => in_interval = !in_interval,
            '(' if !in_string => depth += 1,
            ')' if !in_string => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| refused("an unopened `)`"))?;
            }
            ',' if !in_string && !in_interval && depth == 0 => {
                let part = text
                    .get(start..index)
                    .ok_or_else(|| refused("a split inside a character"))?;
                tests.push(parse_test(part)?);
                start = index + 1;
            }
            _ => {}
        }
    }
    let rest = text
        .get(start..)
        .ok_or_else(|| refused("a split inside a character"))?;
    tests.push(parse_test(rest)?);
    Ok(tests)
}

/// `test = comparison / interval / negation / literal`.
fn parse_test(text: &str) -> Result<Test, CellError> {
    let leading = text.trim_start_matches(' ');
    if leading.len() != text.len() && !text.is_empty() && !text.starts_with(' ') {
        return Err(refused("a space before a test"));
    }
    let text = leading;
    if text.is_empty() || text.ends_with(' ') && !text.starts_with("not(") {
        return Err(refused("an empty test or a trailing space"));
    }
    if let Some(inner) = text
        .strip_prefix("not(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return parse_list(inner.trim_matches(' ')).map(Test::Not);
    }
    for (symbol, comparison) in [
        ("<=", Comparison::LessOrEqual),
        (">=", Comparison::GreaterOrEqual),
        ("<", Comparison::Less),
        (">", Comparison::Greater),
    ] {
        if let Some(rest) = text.strip_prefix(symbol) {
            return parse_literal(rest.trim_start_matches(' '))
                .map(|literal| Test::Compare(comparison, literal));
        }
    }
    if text.starts_with('|') {
        return match parse_expression(text).map(|expr| expr.kind) {
            Ok(ExprKind::Structure(ElPrimitive::Interval(interval))) => {
                Ok(Test::Interval(interval))
            }
            _ => Err(refused(format!("`{text}` is no EL interval literal"))),
        };
    }
    parse_literal(text).map(Test::Equal)
}

/// `literal = el-literal / code-ref / name`.
fn parse_literal(text: &str) -> Result<Literal, CellError> {
    if let Some(name) = text.strip_prefix('#') {
        return if is_name(name) {
            Ok(Literal::Code(name.to_owned()))
        } else {
            Err(refused(format!("`{text}` is no code reference")))
        };
    }
    if is_name(text) {
        return Ok(Literal::Parameter(text.to_owned()));
    }
    match parse_expression(text).map(|expr| expr.kind) {
        Ok(ExprKind::Literal(literal)) if !matches!(literal, ElLiteral::TermCode(_)) => {
            Ok(Literal::El(literal))
        }
        _ => Err(refused(format!("`{text}` is no EL literal"))),
    }
}

/// A value on one ordered axis: numbers compare numerically, and a temporal
/// or text literal by its characters, which orders ISO 8601 extended forms
/// of one precision as their instants.
#[derive(Debug, Clone, PartialEq)]
pub enum Point {
    /// An `Integer` or `Real`.
    Number(f64),
    /// A string, date, time or date-time, by its text.
    Text(String),
}

impl Point {
    fn compare(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.partial_cmp(b),
            (Self::Text(a), Self::Text(b)) => Some(a.cmp(b)),
            _ => None,
        }
    }

    /// Reads an EL literal as a point, or `None` for a literal of no ordered
    /// type this analysis compares.
    #[must_use]
    pub fn of(literal: &ElLiteral) -> Option<Self> {
        match literal {
            ElLiteral::Integer(n) => i32::try_from(*n).ok().map(|n| Self::Number(f64::from(n))),
            ElLiteral::Real(r) => Some(Self::Number(*r)),
            ElLiteral::String(s)
            | ElLiteral::Date(s)
            | ElLiteral::Time(s)
            | ElLiteral::DateTime(s) => Some(Self::Text(s.clone())),
            _ => None,
        }
    }
}

/// The text a discrete value is compared by: `True` and `False` for a
/// Boolean, as EL writes them, and the literal text of any other value.
#[must_use]
pub fn discrete(literal: &ElLiteral) -> String {
    match literal {
        ElLiteral::Boolean(true) => "True".to_owned(),
        ElLiteral::Boolean(false) => "False".to_owned(),
        other => other.value_literal(),
    }
}

/// One end of a [`Span`].
#[derive(Debug, Clone, PartialEq)]
pub struct End {
    /// The value, or `None` for an unbounded side.
    pub point: Option<Point>,
    /// Whether the value itself is inside.
    pub included: bool,
}

/// A contiguous set of points, possibly unbounded on either side.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    /// The lower end.
    pub lower: End,
    /// The upper end.
    pub upper: End,
}

impl Span {
    fn everything() -> Self {
        Self {
            lower: End {
                point: None,
                included: false,
            },
            upper: End {
                point: None,
                included: false,
            },
        }
    }

    fn point(point: Point) -> Self {
        Self {
            lower: End {
                point: Some(point.clone()),
                included: true,
            },
            upper: End {
                point: Some(point),
                included: true,
            },
        }
    }

    /// Returns whether the span holds no point.
    fn is_empty(&self) -> bool {
        match (&self.lower.point, &self.upper.point) {
            (Some(low), Some(high)) => match low.compare(high) {
                Some(Ordering::Greater) | None => true,
                Some(Ordering::Equal) => !(self.lower.included && self.upper.included),
                Some(Ordering::Less) => false,
            },
            _ => false,
        }
    }

    fn intersect(&self, other: &Self) -> Self {
        Self {
            lower: tighter(&self.lower, &other.lower, Ordering::Greater),
            upper: tighter(&self.upper, &other.upper, Ordering::Less),
        }
    }
}

/// The end of the two that keeps less: the greater lower end or the lesser
/// upper end, `want` naming which.
fn tighter(a: &End, b: &End, want: Ordering) -> End {
    match (&a.point, &b.point) {
        (None, _) => b.clone(),
        (_, None) => a.clone(),
        (Some(x), Some(y)) => match x.compare(y) {
            Some(Ordering::Equal) => End {
                point: Some(x.clone()),
                included: a.included && b.included,
            },
            Some(order) if order == want => a.clone(),
            _ => b.clone(),
        },
    }
}

/// The values a cell matches on its input: a union of spans on an ordered
/// axis, or a set of discrete values (booleans, codes, durations) with a
/// flag for its complement.
#[derive(Debug, Clone, PartialEq)]
pub enum Matched {
    /// Every value.
    All,
    /// A union of spans.
    Spans(Vec<Span>),
    /// Discrete values, or every value but them when `negated`.
    Values {
        /// The values, by their literal text.
        values: Vec<String>,
        /// Whether the set is the complement of `values`.
        negated: bool,
    },
}

impl Matched {
    /// Returns whether the two sets share a value.
    #[must_use]
    pub fn intersects(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Spans(a), Self::Spans(b)) => a
                .iter()
                .any(|x| b.iter().any(|y| !x.intersect(y).is_empty())),
            (
                Self::Values {
                    values: a,
                    negated: na,
                },
                Self::Values {
                    values: b,
                    negated: nb,
                },
            ) => match (na, nb) {
                (false, false) => a.iter().any(|v| b.contains(v)),
                (false, true) => a.iter().any(|v| !b.contains(v)),
                (true, false) => b.iter().any(|v| !a.contains(v)),
                (true, true) => true,
            },
            _ => true,
        }
    }

    /// Returns whether the set holds the discrete `value`.
    #[must_use]
    pub fn holds_value(&self, value: &str) -> bool {
        match self {
            Self::All => true,
            Self::Values { values, negated } => values.iter().any(|v| v == value) != *negated,
            Self::Spans(_) => false,
        }
    }

    /// Returns whether the set holds every point of `span`.
    #[must_use]
    pub fn covers(&self, span: &Span) -> bool {
        match self {
            Self::All => true,
            Self::Spans(spans) => spans
                .iter()
                .any(|candidate| candidate.intersect(span) == *span),
            Self::Values { .. } => false,
        }
    }
}

/// Builds the set a list of resolved tests matches, any test sufficing.
///
/// `resolve` gives the EL literal a code or parameter literal stands for.
#[must_use]
pub fn matched(tests: &[Test], resolve: &dyn Fn(&Literal) -> Option<ElLiteral>) -> Matched {
    let mut spans = Vec::new();
    let mut values = Vec::new();
    for test in tests {
        match test {
            Test::Equal(literal) => match resolve(literal) {
                Some(literal) => match Point::of(&literal) {
                    Some(point) => spans.push(Span::point(point)),
                    None => values.push(discrete(&literal)),
                },
                None => return Matched::All,
            },
            Test::Compare(comparison, literal) => {
                let Some(point) = resolve(literal).as_ref().and_then(Point::of) else {
                    return Matched::All;
                };
                let mut span = Span::everything();
                match comparison {
                    Comparison::Less | Comparison::LessOrEqual => {
                        span.upper = End {
                            point: Some(point),
                            included: *comparison == Comparison::LessOrEqual,
                        };
                    }
                    Comparison::Greater | Comparison::GreaterOrEqual => {
                        span.lower = End {
                            point: Some(point),
                            included: *comparison == Comparison::GreaterOrEqual,
                        };
                    }
                }
                spans.push(span);
            }
            Test::Interval(interval) => match interval_span(interval) {
                Some(span) => spans.push(span),
                None => return Matched::All,
            },
            Test::Not(inner) => return complement(&matched(inner, resolve), spans, &values),
        }
    }
    if values.is_empty() {
        Matched::Spans(spans)
    } else {
        Matched::Values {
            values,
            negated: false,
        }
    }
}

/// The set of `inner`'s complement, joined with what the earlier tests matched.
fn complement(inner: &Matched, spans: Vec<Span>, values: &[String]) -> Matched {
    match inner {
        Matched::Values {
            values: inner,
            negated: false,
        } if spans.is_empty() => {
            let kept: Vec<String> = inner
                .iter()
                .filter(|v| !values.contains(v))
                .cloned()
                .collect();
            Matched::Values {
                values: kept,
                negated: true,
            }
        }
        Matched::Spans(inner) if values.is_empty() => {
            let mut out = spans;
            out.extend(span_complement(inner));
            Matched::Spans(out)
        }
        _ => Matched::All,
    }
}

/// The complement of a union of spans, as spans.
fn span_complement(spans: &[Span]) -> Vec<Span> {
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| match (&a.lower.point, &b.lower.point) {
        (None, None) => Ordering::Equal,
        (None, _) => Ordering::Less,
        (_, None) => Ordering::Greater,
        (Some(x), Some(y)) => x.compare(y).unwrap_or(Ordering::Equal),
    });
    let mut out = Vec::new();
    let mut cursor = End {
        point: None,
        included: false,
    };
    let mut open_from_start = true;
    for span in sorted {
        let gap = Span {
            lower: if open_from_start {
                End {
                    point: None,
                    included: false,
                }
            } else {
                cursor.clone()
            },
            upper: End {
                point: span.lower.point.clone(),
                included: !span.lower.included,
            },
        };
        if span.lower.point.is_some() && !gap.is_empty() {
            out.push(gap);
        }
        let Some(upper) = span.upper.point.clone() else {
            return out;
        };
        let next = End {
            point: Some(upper),
            included: !span.upper.included,
        };
        cursor = if open_from_start {
            next
        } else {
            tighter(&cursor, &next, Ordering::Greater)
        };
        open_from_start = false;
    }
    out.push(Span {
        lower: if open_from_start {
            End {
                point: None,
                included: false,
            }
        } else {
            cursor
        },
        upper: End {
            point: None,
            included: false,
        },
    });
    out
}

/// The span of an EL interval literal, or `None` for a tolerance interval or
/// a bound of no ordered type.
fn interval_span(interval: &ElInterval) -> Option<Span> {
    let ElInterval::Bounded { lower, upper } = interval else {
        return None;
    };
    let end = |bound: &Option<ElBound>| -> Option<End> {
        match bound {
            None => Some(End {
                point: None,
                included: false,
            }),
            Some(bound) => Some(End {
                point: Some(Point::of(&bound.value)?),
                included: bound.included,
            }),
        }
    };
    Some(Span {
        lower: end(lower)?,
        upper: end(upper)?,
    })
}

/// Cuts an axis into the elementary spans between every bound of `spans`,
/// so that each elementary span lies wholly inside or outside each of them.
#[must_use]
pub fn elementary(spans: &[&Span]) -> Vec<Span> {
    let mut points: Vec<Point> = spans
        .iter()
        .flat_map(|span| [span.lower.point.clone(), span.upper.point.clone()])
        .flatten()
        .collect();
    points.sort_by(|a, b| a.compare(b).unwrap_or(Ordering::Equal));
    points.dedup();
    let mut out = Vec::new();
    let mut previous: Option<Point> = None;
    for point in points {
        out.push(Span {
            lower: End {
                point: previous.clone(),
                included: false,
            },
            upper: End {
                point: Some(point.clone()),
                included: false,
            },
        });
        out.push(Span::point(point.clone()));
        previous = Some(point);
    }
    out.push(Span {
        lower: End {
            point: previous,
            included: false,
        },
        upper: End {
            point: None,
            included: false,
        },
    });
    out.retain(|span| !span.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use openehr_lang::v1_1::el::ElLiteral;

    use super::{Cell, Comparison, Literal, Matched, Test, elementary, matched};

    fn resolve(literal: &Literal) -> ElLiteral {
        match literal {
            Literal::El(literal) => literal.clone(),
            Literal::Code(name) => ElLiteral::String(format!("#{name}")),
            Literal::Parameter(_) => ElLiteral::Integer(65),
        }
    }

    fn set(text: &str) -> Matched {
        match Cell::parse(text).expect("a cell") {
            Cell::Any => Matched::All,
            Cell::Tests(tests) => matched(&tests, &|literal| Some(resolve(literal))),
        }
    }

    #[test]
    fn cells_read_by_the_grammar() {
        assert_eq!(Cell::parse("-"), Ok(Cell::Any));
        assert_eq!(
            Cell::parse(">= 75"),
            Ok(Cell::Tests(vec![Test::Compare(
                Comparison::GreaterOrEqual,
                Literal::El(ElLiteral::Integer(75))
            )]))
        );
        assert!(Cell::parse("|65..<75|, >= 80").is_ok());
        assert!(Cell::parse("not(#female, #male)").is_ok());
        assert!(Cell::parse("threshold").is_ok());
        for bad in ["", "=> 3", "#Female", "1,", "|1..2", "Age"] {
            assert!(Cell::parse(bad).is_err(), "{bad} should not read");
        }
    }

    #[test]
    fn overlap_is_decided_on_the_matched_sets() {
        assert!(!set("|65..<75|").intersects(&set(">= 75")));
        assert!(set("|65..75|").intersects(&set(">= 75")));
        assert!(!set("True").intersects(&set("False")));
        assert!(set("not(True)").intersects(&set("False")));
        assert!(!set("< threshold").intersects(&set(">= 65")));
    }

    #[test]
    fn elementary_spans_cover_an_axis_without_gaps() {
        let Matched::Spans(low) = set("< 65") else {
            panic!("spans")
        };
        let Matched::Spans(high) = set(">= 65") else {
            panic!("spans")
        };
        let all: Vec<_> = low.iter().chain(&high).collect();
        let cells = elementary(&all);
        assert!(
            cells
                .iter()
                .all(|cell| set("< 65").covers(cell) || set(">= 65").covers(cell))
        );
        assert!(
            !cells
                .iter()
                .all(|cell| set("< 65").covers(cell) || set("> 65").covers(cell))
        );
    }
}
