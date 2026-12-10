// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The rule pass: expressions evaluated over the inputs step 1 read and the
//! values assignments set, with no I/O (`docs/architecture.md` sections 6.2
//! to 6.6).

use std::collections::{BTreeMap, BTreeSet};

use jiff::ZonedDateTime;
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::data_types::text::dv_text::DvText;

use crate::decision::Cause;
use crate::gdl2::evaluate::Failure;
use crate::gdl2::evaluate::bind::{Bound, Inputs};
use crate::gdl2::evaluate::value::{self, Value};
use crate::gdl2::program::{Aggregate, Assign, Expr, Origin, Program, Relation, Segment};
use crate::gdl2::types::{Attribute, RmType, Ty};
use crate::terminology::evaluate::{Missing, Note, Truth};

/// Why an expression stopped short of a value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Stop {
    /// A multi-valued element was read outside an aggregate (section 6.4).
    Ambiguous {
        /// The binding.
        binding: String,
        /// How many entries it holds.
        entries: usize,
    },
    /// A typed failure of the evaluation.
    Fail(Failure),
}

/// The values one variable holds: whole, and per attribute.
#[derive(Debug, Clone, Default)]
pub(crate) struct Slot {
    pub whole: Option<Value>,
    pub attributes: BTreeMap<Attribute, Value>,
}

/// One `is_a` a condition read as unknown, for the record and the metrics.
#[derive(Debug, Clone)]
pub(crate) struct ConditionNote {
    pub binding: String,
    pub note: Note,
}

/// The state of one evaluation's rule pass.
pub(crate) struct Env<'a> {
    pub program: &'a Program,
    pub inputs: &'a Inputs,
    pub instant: &'a ZonedDateTime,
    pub slots: BTreeMap<String, Slot>,
    pub fired: BTreeSet<String>,
    /// The entry `∀` evaluates its assertion against, by binding.
    focus: Option<(String, usize)>,
    /// The template-local variables of the rendering in progress.
    locals: Option<BTreeMap<String, Slot>>,
    /// The variables a condition read absent or unknown.
    pub reads: BTreeSet<String>,
    /// The `is_a` notes a condition met.
    pub notes: Vec<ConditionNote>,
    /// The repeated bindings an assignment read outside an aggregate, with
    /// their entry counts (section 6.4).
    pub ambiguous: Vec<(String, usize)>,
    /// The entries an aggregate skipped for an absent element: the binding,
    /// the composition version uid and the path (section 6.4).
    pub skipped: BTreeSet<(String, String, String)>,
}

impl<'a> Env<'a> {
    /// Starts the rule pass over `inputs`.
    pub(crate) fn new(
        program: &'a Program,
        inputs: &'a Inputs,
        instant: &'a ZonedDateTime,
    ) -> Self {
        Self {
            program,
            inputs,
            instant,
            slots: BTreeMap::new(),
            fired: BTreeSet::new(),
            focus: None,
            locals: None,
            reads: BTreeSet::new(),
            notes: Vec::new(),
            ambiguous: Vec::new(),
            skipped: BTreeSet::new(),
        }
    }

    /// Returns the entries of an input variable's binding the reads use.
    fn entry_value(&mut self, code: &str, attribute: Option<Attribute>) -> Result<Value, Stop> {
        let Some(info) = self.program.variables.get(code) else {
            return Ok(Value::Unknown(Cause::Binding {
                binding: code.to_owned(),
            }));
        };
        let (Origin::Input { binding }, Some(path)) = (&info.origin, info.path.as_deref()) else {
            return Ok(Value::Unknown(Cause::Binding {
                binding: code.to_owned(),
            }));
        };
        let entries = match self.inputs.bindings.get(binding) {
            Some(Bound::Entries(entries)) => entries,
            Some(Bound::Unknown) | None => {
                return Ok(Value::Unknown(Cause::Binding {
                    binding: binding.clone(),
                }));
            }
        };
        let entry = match (&self.focus, entries.as_slice()) {
            (Some((focus, index)), _) if focus == binding => entries.get(*index),
            (_, []) => None,
            (_, [one]) => Some(one),
            (_, many) => {
                return Err(Stop::Ambiguous {
                    binding: binding.clone(),
                    entries: many.len(),
                });
            }
        };
        let element = entry.and_then(|e| e.elements.get(path));
        let absent = || Value::Absent(binding.clone());
        Ok(match (element, attribute) {
            (Some(e), Some(Attribute::NullFlavor)) => {
                e.null_flavor.clone().map_or_else(absent, |n| {
                    Value::Data(Box::new(DataValue::DvText(DvText::DvCodedText(n))))
                })
            }
            (Some(e), Some(attribute)) => e
                .value
                .as_ref()
                .map_or_else(absent, |v| value::attribute(v, attribute, binding)),
            (Some(e), None) => e
                .value
                .clone()
                .map_or_else(absent, |v| Value::Data(Box::new(v))),
            (None, _) => absent(),
        })
    }

    /// Reads a variable, whole or one attribute.
    fn read(&mut self, code: &str, attribute: Option<Attribute>) -> Result<Value, Stop> {
        let local = self.locals.as_ref().and_then(|l| l.get(code)).cloned();
        let origin = self.program.variables.get(code).map(|i| i.origin.clone());
        let value = match (local, origin) {
            (Some(slot), _) => slot_value(&slot, attribute, code, None),
            (None, Some(Origin::Input { .. })) => self.entry_value(code, attribute)?,
            (None, _) => {
                let types = self.program.variables.get(code).map(|i| i.types.as_slice());
                self.slots.get(code).map_or_else(
                    || Value::Absent(code.to_owned()),
                    |slot| slot_value(slot, attribute, code, types),
                )
            }
        };
        if value.is_missing() {
            self.reads.insert(code.to_owned());
        }
        Ok(value)
    }

    /// Evaluates a Boolean expression to a truth and, when unknown, its cause.
    pub(crate) fn truth(&mut self, expr: &Expr) -> Result<(Truth, Option<Cause>), Stop> {
        Ok(match self.eval(expr)? {
            Value::Boolean(true) => (Truth::True, None),
            Value::Boolean(false) => (Truth::False, None),
            other => (Truth::Unknown, other.cause()),
        })
    }

    /// Evaluates an expression.
    pub(crate) fn eval(&mut self, expr: &Expr) -> Result<Value, Stop> {
        Ok(match expr {
            Expr::Constant { value } => Value::of(value),
            Expr::Null => Value::Absent(String::new()),
            Expr::Variable { code, attribute } => self.read(code, *attribute)?,
            Expr::CurrentDateTime { attribute } => self.now(*attribute),
            Expr::Arithmetic {
                operator,
                left,
                right,
            } => {
                let (l, r) = (self.eval(left)?, self.eval(right)?);
                value::arithmetic(*operator, &l, &r).map_err(Stop::Fail)?
            }
            Expr::Relation {
                operator,
                left,
                right,
            } => self.relation(*operator, left, right)?,
            Expr::And { left, right } => self.junction(left, right, Truth::False)?,
            Expr::Or { left, right } => self.junction(left, right, Truth::True)?,
            Expr::Not { operand } => match self.eval(operand)? {
                Value::Boolean(b) => Value::Boolean(!b),
                other => other,
            },
            Expr::Negate { operand } => {
                let operand = self.eval(operand)?;
                value::negate(&operand).map_err(Stop::Fail)?
            }
            Expr::IsA {
                variable,
                bound,
                negated,
            } => self.is_a(variable, bound, *negated)?,
            // NOTE: FerroTASK #134, patched GDL2 §5.3.2.5: fired() is true only for a
            // rule that fired earlier in this execution, never itself or a later one.
            Expr::Fired { rule } => Value::Boolean(self.fired.contains(rule)),
            Expr::ForAll { binding, operand } => self.for_all(binding, operand)?,
            Expr::Function { function, argument } => {
                let argument = self.eval(argument)?;
                value::function(*function, &argument).map_err(Stop::Fail)?
            }
            Expr::Aggregate {
                aggregate,
                variable,
                attribute,
            } => self.aggregate(*aggregate, variable, *attribute)?,
        })
    }

    /// Kleene's AND (with `dominant` false) or OR (with `dominant` true),
    /// whose record does not depend on operand order: the dominant value of
    /// either side decides, then the first stop, then the first unknown cause
    /// in source order (section 6.3).
    fn junction(&mut self, left: &Expr, right: &Expr, dominant: Truth) -> Result<Value, Stop> {
        let sides = [self.truth(left), self.truth(right)];
        if sides
            .iter()
            .any(|side| matches!(side, Ok((t, _)) if *t == dominant))
        {
            return Ok(Value::Boolean(dominant == Truth::True));
        }
        let combine = if dominant == Truth::False {
            value::and
        } else {
            value::or
        };
        let mut truth = value::not(dominant);
        let mut cause = None;
        for side in sides {
            let (t, c) = side?;
            truth = combine(truth, t);
            if t == Truth::Unknown {
                cause.get_or_insert(c.unwrap_or(Cause::Incomparable));
            }
        }
        Ok(known(truth, cause))
    }

    fn now(&self, attribute: Option<Attribute>) -> Value {
        match attribute {
            Some(Attribute::Year) => Value::Integer(i64::from(self.instant.year())),
            Some(Attribute::Month) => Value::Integer(i64::from(self.instant.month())),
            Some(Attribute::Day) => Value::Integer(i64::from(self.instant.day())),
            _ => Value::DateTime(
                self.instant
                    .timestamp()
                    .display_with_offset(self.instant.offset())
                    .to_string(),
            ),
        }
    }

    fn relation(&mut self, operator: Relation, left: &Expr, right: &Expr) -> Result<Value, Stop> {
        let null = match (left, right) {
            (Expr::Null, other) | (other, Expr::Null) => Some(other),
            _ => None,
        };
        let (truth, cause) = if let Some(other) = null {
            let operand = self.eval(other)?;
            let truth = value::is_null(&operand);
            let truth = if operator == Relation::NotEqual {
                value::not(truth)
            } else {
                truth
            };
            (truth, operand.cause())
        } else {
            let (l, r) = (self.eval(left)?, self.eval(right)?);
            (
                value::relate(operator, &l, &r),
                l.cause().or_else(|| r.cause()),
            )
        };
        Ok(match truth {
            Truth::True => Value::Boolean(true),
            Truth::False => Value::Boolean(false),
            Truth::Unknown => Value::Unknown(cause.unwrap_or(Cause::Incomparable)),
        })
    }

    fn is_a(&mut self, variable: &str, bound: &str, negated: bool) -> Result<Value, Stop> {
        let binding = self.input_binding(variable);
        let unknown = Value::Unknown(Cause::Binding {
            binding: binding.clone(),
        });
        let entries = match self.inputs.bindings.get(&binding) {
            Some(Bound::Entries(entries)) => entries.len(),
            Some(Bound::Unknown) | None => {
                self.reads.insert(variable.to_owned());
                return Ok(unknown);
            }
        };
        let index = match (&self.focus, entries) {
            (Some((focus, index)), _) if *focus == binding => Some(*index),
            (_, 0) => None,
            (_, 1) => Some(0),
            (_, many) => {
                return Err(Stop::Ambiguous {
                    binding,
                    entries: many,
                });
            }
        };
        // NOTE: docs/architecture.md section 5.4: an absent tested element makes
        // no call and reads unknown in a condition.
        let (truth, note) = match index {
            None => (Truth::Unknown, Some(Note::Missing(Missing::Absent))),
            Some(index) => self.answer(variable, bound, negated, index),
        };
        if let Some(note) = note {
            self.reads.insert(variable.to_owned());
            self.notes.push(ConditionNote { binding, note });
        }
        Ok(match truth {
            Truth::True => Value::Boolean(true),
            Truth::False => Value::Boolean(false),
            Truth::Unknown => unknown,
        })
    }

    /// Returns the binding of an `is_a`'s tested variable.
    #[expect(
        clippy::expect_used,
        reason = "the compiler holds the tested operand of an is_a to an input element"
    )]
    fn input_binding(&self, variable: &str) -> String {
        match self.program.variables.get(variable).map(|i| &i.origin) {
            Some(Origin::Input { binding }) => Some(binding.clone()),
            _ => None,
        }
        .expect("an is_a operand should be an input element")
    }

    /// Returns the answer step 1 gave an `is_a` for one entry.
    #[expect(
        clippy::expect_used,
        reason = "step 1 answers every is_a of the program for every kept entry of its binding"
    )]
    fn answer(
        &self,
        variable: &str,
        bound: &str,
        negated: bool,
        index: usize,
    ) -> (Truth, Option<Note>) {
        self.inputs
            .answers
            .get(&(variable.to_owned(), bound.to_owned(), negated))
            .and_then(|answers| answers.get(index))
            .cloned()
            .expect("step 1 should have answered this is_a for this entry")
    }

    fn for_all(&mut self, binding: &str, operand: &Expr) -> Result<Value, Stop> {
        let unknown = || {
            Value::Unknown(Cause::Binding {
                binding: binding.to_owned(),
            })
        };
        let count = match self.inputs.bindings.get(binding) {
            Some(Bound::Entries(entries)) => entries.len(),
            Some(Bound::Unknown) | None => return Ok(unknown()),
        };
        // NOTE: docs/architecture.md section 6.6: a binding that selected no
        // entry gives unknown, never a vacuous true.
        if count == 0 {
            return Ok(unknown());
        }
        let outer = self.focus.take();
        let mut sides = Vec::with_capacity(count);
        for index in 0..count {
            self.focus = Some((binding.to_owned(), index));
            sides.push(self.truth(operand));
        }
        self.focus = outer;
        if sides
            .iter()
            .any(|side| matches!(side, Ok((Truth::False, _))))
        {
            return Ok(Value::Boolean(false));
        }
        let mut truth = Truth::True;
        let mut cause = None;
        for side in sides {
            let (t, c) = side?;
            truth = value::and(truth, t);
            if t == Truth::Unknown {
                cause.get_or_insert(c.unwrap_or(Cause::Incomparable));
            }
        }
        Ok(known(truth, cause))
    }

    fn aggregate(
        &mut self,
        aggregate: Aggregate,
        code: &str,
        attribute: Option<Attribute>,
    ) -> Result<Value, Stop> {
        let Some(info) = self.program.variables.get(code) else {
            return Ok(Value::Unknown(Cause::Binding {
                binding: code.to_owned(),
            }));
        };
        let (Origin::Input { binding }, Some(path)) = (&info.origin, info.path.clone()) else {
            return Ok(Value::Unknown(Cause::Binding {
                binding: code.to_owned(),
            }));
        };
        let entries = match self.inputs.bindings.get(binding) {
            Some(Bound::Entries(entries)) => entries,
            Some(Bound::Unknown) | None => {
                self.reads.insert(code.to_owned());
                return Ok(Value::Unknown(Cause::Binding {
                    binding: binding.clone(),
                }));
            }
        };
        let mut values = Vec::new();
        for entry in entries {
            let read = entry
                .elements
                .get(&path)
                .and_then(|element| element.value.as_ref())
                .map(|v| match attribute {
                    Some(a) => value::attribute(v, a, binding),
                    None => Value::Data(Box::new(v.clone())),
                });
            match read {
                Some(Value::Absent(_)) | None => {
                    self.skipped.insert((
                        binding.clone(),
                        entry.composition_version_uid.clone(),
                        path.clone(),
                    ));
                }
                Some(value) => values.push(value),
            }
        }
        let ty = match attribute {
            Some(a) => info.types.first().and_then(|t| t.attribute(a)),
            None => Some(Ty::Rm(info.types.clone())),
        };
        Ok(match aggregate {
            Aggregate::Count => Value::Integer(
                i64::try_from(values.len())
                    .map_err(|_out_of_range| Stop::Fail(Failure::Overflow))?,
            ),
            Aggregate::Sum => {
                sum(&values, ty.as_ref(), info.unit.as_deref(), binding).map_err(Stop::Fail)?
            }
            Aggregate::Max | Aggregate::Min => {
                extreme_value(&values, aggregate == Aggregate::Max, binding)
            }
        })
    }

    /// Runs one assignment into the program's variables, or into the
    /// template-local variables of the rendering in progress.
    pub(crate) fn assign(&mut self, assign: &Assign) -> Result<(), Failure> {
        let value = match self.eval(&assign.expression) {
            Ok(value) => value,
            Err(Stop::Ambiguous { binding, entries }) => {
                self.ambiguous.push((binding.clone(), entries));
                Value::Unknown(Cause::Binding { binding })
            }
            Err(Stop::Fail(failure)) => return Err(failure),
        };
        let slots = self.locals.as_mut().unwrap_or(&mut self.slots);
        let slot = slots.entry(assign.variable.clone()).or_default();
        // NOTE: docs/architecture.md section 6.2: the last assignment keeps its value,
        // so a whole value replaces every attribute and an attribute updates the whole.
        let Some(attribute) = assign.attribute else {
            slot.whole = Some(value);
            slot.attributes.clear();
            return Ok(());
        };
        match slot.whole.as_mut() {
            Some(Value::Data(data)) if !value.is_missing() => {
                if !value::set_attribute(data, attribute, &value) {
                    slot.attributes.insert(attribute, value);
                }
            }
            Some(whole @ Value::Data(_)) => *whole = value,
            _ => {
                slot.attributes.insert(attribute, value);
            }
        }
        Ok(())
    }

    /// Renders a template once: its template-local assignments in order,
    /// then every mention substituted with its current value (FerroTASK #231).
    pub(crate) fn render(
        &mut self,
        segments: &[Segment],
        assignments: &[Assign],
    ) -> Result<Result<String, String>, Failure> {
        self.locals = Some(BTreeMap::new());
        for assign in assignments {
            if let Err(failure) = self.assign(assign) {
                self.locals = None;
                return Err(failure);
            }
        }
        let mut text = String::new();
        let mut unknown = None;
        for segment in segments {
            match segment {
                Segment::Text { text: t } => text.push_str(t),
                Segment::Mention { code, attribute } => match self.read(code, *attribute) {
                    Ok(value) => match display(&value) {
                        Some(shown) => text.push_str(&json_escaped(&shown)),
                        None => {
                            unknown.get_or_insert_with(|| cause_name(value.cause(), code));
                        }
                    },
                    Err(Stop::Ambiguous { binding, .. }) => {
                        unknown.get_or_insert(binding);
                    }
                    Err(Stop::Fail(failure)) => {
                        self.locals = None;
                        return Err(failure);
                    }
                },
            }
        }
        self.locals = None;
        Ok(unknown.map_or(Ok(text), Err))
    }
}

/// Reads a slot whole or by attribute; a whole read of a slot set only by
/// attributes assembles the RM value its element type takes.
fn slot_value(
    slot: &Slot,
    attribute: Option<Attribute>,
    code: &str,
    types: Option<&[RmType]>,
) -> Value {
    let absent = || Value::Absent(code.to_owned());
    match attribute {
        Some(a) => slot
            .attributes
            .get(&a)
            .cloned()
            .unwrap_or_else(|| match &slot.whole {
                Some(Value::Data(data)) => value::attribute(data, a, code),
                Some(missing @ (Value::Absent(_) | Value::Unknown(_))) => missing.clone(),
                _ => absent(),
            }),
        None => match (&slot.whole, types) {
            (Some(whole), _) => whole.clone(),
            (None, Some(types)) => assemble(slot, types, code),
            (None, None) => absent(),
        },
    }
}

/// Assembles the whole value of an element set only by attributes: a
/// quantity from its magnitude and unit, a count from its magnitude.
pub(crate) fn assemble(slot: &Slot, types: &[RmType], code: &str) -> Value {
    let get = |a: Attribute| slot.attributes.get(&a);
    for value in slot.attributes.values() {
        if value.is_missing() {
            return value.unknown_or(Cause::Incomparable);
        }
    }
    match types {
        [RmType::DvQuantity] => match (get(Attribute::Magnitude), get(Attribute::Unit)) {
            (Some(magnitude), Some(Value::String(unit))) => {
                let magnitude = match magnitude {
                    Value::Real(r) => *r,
                    Value::Integer(i) => value::real_of(*i),
                    _ => {
                        return Value::Unknown(Cause::Binding {
                            binding: code.to_owned(),
                        });
                    }
                };
                let precision = match get(Attribute::Precision) {
                    Some(Value::Integer(p)) => i32::try_from(*p).ok(),
                    _ => None,
                };
                Value::Data(Box::new(DataValue::DvQuantity(
                    openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity {
                        normal_status: None,
                        normal_range: None,
                        other_reference_ranges: None,
                        magnitude_status: None,
                        accuracy: None,
                        accuracy_is_percent: None,
                        magnitude,
                        precision,
                        units: unit.clone(),
                        units_system: None,
                        units_display_name: None,
                    },
                )))
            }
            _ => Value::Absent(code.to_owned()),
        },
        [RmType::DvCount] => match get(Attribute::Magnitude) {
            Some(Value::Integer(m)) => Value::Data(Box::new(DataValue::DvCount(
                openehr_rm::v1_1::data_types::quantity::dv_count::DvCount {
                    normal_status: None,
                    normal_range: None,
                    other_reference_ranges: None,
                    magnitude_status: None,
                    accuracy: None,
                    accuracy_is_percent: None,
                    magnitude: *m,
                },
            ))),
            _ => Value::Absent(code.to_owned()),
        },
        _ => Value::Absent(code.to_owned()),
    }
}

/// The sum of the present values; 0 over none, of the type the element
/// holds; an empty quantity sum is 0 in the unit its element declares, and
/// unknown when it declares none (section 6.4).
fn sum(
    values: &[Value],
    ty: Option<&Ty>,
    unit: Option<&str>,
    binding: &str,
) -> Result<Value, Failure> {
    let mut total = match ty {
        Some(Ty::Integer) => Value::Integer(0),
        Some(Ty::Rm(types)) if types == &[RmType::DvCount] => Value::Integer(0),
        Some(Ty::Real) => Value::Real(0.0),
        _ => {
            let Some(first) = values.first() else {
                return Ok(unit.map_or_else(
                    || {
                        Value::Unknown(Cause::Binding {
                            binding: binding.to_owned(),
                        })
                    },
                    |unit| Value::Data(Box::new(DataValue::DvQuantity(zero_quantity(unit)))),
                ));
            };
            let mut total = first.clone();
            for value in values.iter().skip(1) {
                total = add_quantity(&total, value, binding);
            }
            return Ok(total);
        }
    };
    for value in values {
        total = value::arithmetic(crate::gdl2::program::Arithmetic::Add, &total, value)?;
    }
    Ok(total)
}

/// Adds two quantities written in the same unit; unknown otherwise.
fn add_quantity(left: &Value, right: &Value, binding: &str) -> Value {
    if let (Value::Data(l), Value::Data(r)) = (left, right)
        && let (DataValue::DvQuantity(a), DataValue::DvQuantity(b)) = (l.as_ref(), r.as_ref())
        && a.units == b.units
        && a.units_system == b.units_system
    {
        let mut total = a.clone();
        total.magnitude += b.magnitude;
        return Value::Data(Box::new(DataValue::DvQuantity(total)));
    }
    Value::Unknown(Cause::Binding {
        binding: binding.to_owned(),
    })
}

/// The greatest or least present value; absent over none, unknown when two
/// do not compare.
fn extreme_value(values: &[Value], greatest: bool, binding: &str) -> Value {
    let mut best: Option<&Value> = None;
    for value in values {
        let Some(current) = best else {
            best = Some(value);
            continue;
        };
        let operator = if greatest {
            Relation::Greater
        } else {
            Relation::Less
        };
        match value::relate(operator, value, current) {
            Truth::True => best = Some(value),
            Truth::False => {}
            Truth::Unknown => {
                return Value::Unknown(Cause::Binding {
                    binding: binding.to_owned(),
                });
            }
        }
    }
    best.cloned()
        .unwrap_or_else(|| Value::Absent(binding.to_owned()))
}

/// Shows a value in a rendering, or `None` for an absent or unknown one.
fn display(value: &Value) -> Option<String> {
    Some(match value {
        Value::Absent(_) | Value::Unknown(_) => return None,
        Value::Boolean(b) => b.to_string(),
        Value::Integer(i) => i.to_string(),
        Value::Real(r) => r.to_string(),
        Value::String(s) | Value::DateTime(s) | Value::Date(s) => s.clone(),
        Value::Code(c) => format!("{}::{}", c.terminology_id.value, c.code_string),
        Value::Data(data) => match data.as_ref() {
            DataValue::DvQuantity(q) => format!("{},{}", q.magnitude, q.units),
            DataValue::DvCount(c) => c.magnitude.to_string(),
            DataValue::DvBoolean(b) => b.value.to_string(),
            DataValue::DvOrdinal(o) => o.symbol.value.clone(),
            DataValue::DvText(DvText::DvCodedText(c)) => c.value.clone(),
            DataValue::DvText(DvText::DvText(t)) => t.value.clone(),
            DataValue::DvDateTime(d) => d.value.clone(),
            DataValue::DvDate(d) => d.value.clone(),
            _ => return None,
        },
    })
}

/// The empty quantity sum, 0 in the binding's declared unit (section 6.4).
fn zero_quantity(unit: &str) -> openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity {
    openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity {
        normal_status: None,
        normal_range: None,
        other_reference_ranges: None,
        magnitude_status: None,
        accuracy: None,
        accuracy_is_percent: None,
        magnitude: 0.0,
        precision: None,
        units: unit.to_owned(),
        units_system: None,
        units_display_name: None,
    }
}

/// Names what left a rendering unknown: the root binding, or the mention.
fn cause_name(cause: Option<Cause>, code: &str) -> String {
    match cause {
        Some(Cause::Binding { binding }) if !binding.is_empty() => binding,
        _ => code.to_owned(),
    }
}

/// The value of a truth, an unknown one carrying `cause`.
fn known(truth: Truth, cause: Option<Cause>) -> Value {
    match truth {
        Truth::True => Value::Boolean(true),
        Truth::False => Value::Boolean(false),
        Truth::Unknown => Value::Unknown(cause.unwrap_or(Cause::Incomparable)),
    }
}

/// Escapes a shown value for the inside of a JSON string, so a value never
/// ends the string or adds a member to the template's object (section 6.2).
#[expect(
    clippy::expect_used,
    reason = "serde_json writes every string as one quoted JSON string"
)]
fn json_escaped(shown: &str) -> String {
    let quoted = serde_json::to_string(shown).expect("a string should serialise to JSON");
    quoted
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .map(str::to_owned)
        .expect("a JSON string should be quoted")
}
