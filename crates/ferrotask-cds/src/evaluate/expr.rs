// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation of a module's checked expressions over the three states
//! of CDS 3.0.0 draft master04, "Absent and unknown values".
//!
//! The tree is `openehr-lang`'s, typed at load. The evaluator walks it with
//! the states the draft defines, which `openehr-lang`'s own evaluator, with
//! one `None` for both, does not separate: feature access keeps absent and
//! unknown apart, the logical operators follow Kleene's logic with absent
//! read as unknown, every other operator gives unknown for an operand that
//! is not present, and the presence functions read the state itself.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use openehr_cds::draft::cds_3_0::result::evaluation_message::EvaluationMessage;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
use openehr_lang::v1_1::el::ast::{Expr, ExprKind};
use openehr_lang::v1_1::el::value::{
    ElEvalError, ElEvalErrorKind, ElIntervalValue, ElValue, ValueEnv, ValueScope,
};
use openehr_lang::v1_1::el::{ElInterval, ElLiteral, ElMatcher, ElPrimitive};

use crate::check::items;
use crate::evaluate::compare::{self, Compared};
use crate::evaluate::number::{self, Number};
use crate::evaluate::terminology::{Answers, Question};
use crate::evaluate::time::{Clock, Truth};
use crate::evaluate::value::{self, State};
use crate::set::LoadedModule;

/// The names whose absent or unknown values an expression read (master10,
/// `reasons`).
pub(crate) type Reasons = BTreeSet<String>;

/// The variables a quantifier or a function call binds, innermost last.
pub(crate) type Locals = Vec<(String, State)>;

/// Why an evaluation could not finish (master10, status `failed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fault {
    /// The code of master10's message table.
    pub(crate) code: &'static str,
    /// What failed, with no clinical value.
    pub(crate) detail: String,
}

impl Fault {
    /// An engine fault.
    pub(crate) fn engine(detail: impl Into<String>) -> Self {
        Self {
            code: "engine_fault",
            detail: detail.into(),
        }
    }
}

/// What every run of one evaluation shares: the clock, the answers, and
/// what the run records.
pub(crate) struct Shared<'a> {
    pub(crate) clock: Clock,
    pub(crate) answers: &'a Answers,
    pub(crate) pending: RefCell<BTreeSet<Question>>,
    pub(crate) used: RefCell<BTreeSet<Question>>,
    pub(crate) messages: RefCell<Vec<EvaluationMessage>>,
    pub(crate) collected: RefCell<crate::evaluate::Collected>,
}

impl Shared<'_> {
    /// Records an information message once per code and subject.
    pub(crate) fn inform(&self, code: &str, subject: &str, detail: Option<String>) {
        let mut messages = self.messages.borrow_mut();
        if messages
            .iter()
            .any(|m| m.code == code && m.subject.as_deref() == Some(subject))
        {
            return;
        }
        messages.push(EvaluationMessage {
            severity: MessageSeverity::Information,
            code: code.to_owned(),
            subject: Some(subject.to_owned()),
            detail,
        });
    }
}

/// A value computed once per evaluation, with the reasons it read.
#[derive(Clone)]
pub(crate) struct Kept {
    pub(crate) state: State,
    pub(crate) reasons: Reasons,
}

/// The evaluation of one module: its inputs, parameters and requirement
/// values, and the definitions, tables, outputs and imports it has read.
pub(crate) struct Run<'a> {
    pub(crate) module: &'a LoadedModule,
    pub(crate) shared: &'a Shared<'a>,
    pub(crate) inputs: BTreeMap<String, State>,
    pub(crate) parameters: BTreeMap<String, ElValue>,
    pub(crate) requirements: BTreeMap<String, State>,
    pub(crate) definitions: RefCell<BTreeMap<String, Kept>>,
    pub(crate) tables: RefCell<BTreeMap<String, Rc<crate::evaluate::logic::TableResult>>>,
    pub(crate) outputs: RefCell<BTreeMap<String, Kept>>,
    pub(crate) imports: RefCell<BTreeMap<String, Rc<Run<'a>>>>,
    pub(crate) ehr: &'a crate::evaluate::retrieve::Ehr,
}

/// The function names of `DECISION_CONTEXT` read without arguments.
const NULLARY: [&str; 3] = ["now", "today", "time_zone"];

impl<'a> Run<'a> {
    /// Evaluates the checked expression at `pointer`.
    pub(crate) fn at(
        &self,
        pointer: &str,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        let checked = self
            .module
            .expressions()
            .get(pointer)
            .ok_or_else(|| Fault::engine(format!("no expression checked at {pointer}")))?;
        self.eval(checked.tree(), locals, why)
    }

    /// Evaluates a condition: its state and the truth it gives.
    pub(crate) fn eval(
        &self,
        expr: &Expr,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        match &expr.kind {
            ExprKind::Literal(literal) => Ok(State::Present(literal_value(literal))),
            ExprKind::Structure(structure) => structure_value(structure).map(State::Present),
            ExprKind::Feature { scoper, name, args } => {
                self.feature(scoper.as_deref(), name, args.as_deref(), locals, why)
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => self.binary(operator.function, operator.symbol, left, right, locals, why),
            ExprKind::Unary { operator, operand } => {
                let state = self.eval(operand, locals, why)?;
                self.unary(operator.function, operator.symbol, &state)
            }
            ExprKind::Quantified {
                universal,
                variable,
                collection,
                condition,
            } => self.quantified(*universal, variable, collection, condition, locals, why),
            ExprKind::Tuple(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    match self.eval(item, locals, why)? {
                        State::Present(value) => values.push(value),
                        State::Absent | State::Unknown => return Ok(State::Unknown),
                    }
                }
                Ok(State::Present(ElValue::Tuple(values)))
            }
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => match truth(&self.eval(condition, locals, why)?) {
                Some(true) => self.eval(then, locals, why),
                Some(false) => self.eval(otherwise, locals, why),
                None => Ok(State::Unknown),
            },
            ExprKind::ConditionTable {
                branches,
                otherwise,
            } => {
                for (condition, result) in branches {
                    match truth(&self.eval(condition, locals, why)?) {
                        Some(true) => return self.eval(result, locals, why),
                        Some(false) => {}
                        None => return Ok(State::Unknown),
                    }
                }
                otherwise
                    .as_deref()
                    .map_or(Ok(State::Absent), |result| self.eval(result, locals, why))
            }
            ExprKind::CaseTable {
                subject,
                branches,
                otherwise,
            } => self.case_table(subject, branches, otherwise.as_deref(), locals, why),
            ExprKind::Matches { subject, matcher } => {
                self.matches(expr, subject, matcher, locals, why)
            }
            ExprKind::Attached(_)
            | ExprKind::SelfRef
            | ExprKind::ResultRef
            | ExprKind::BoundVariable(_)
            | ExprKind::TypeRef(_) => Err(Fault::engine(format!(
                "a construct the EL profile refuses at byte {}",
                expr.at
            ))),
        }
    }

    /// A feature reference or call.
    fn feature(
        &self,
        scoper: Option<&Expr>,
        name: &str,
        args: Option<&[Expr]>,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        if let Some(scoper) = scoper {
            return self.scoped(scoper, name, args, locals, why);
        }
        if let Some(args) = args {
            return self.call(name, args, locals, why);
        }
        if let Some((_, state)) = locals.iter().rev().find(|(local, _)| local == name) {
            return Ok(state.clone());
        }
        self.name(name, why)
    }

    /// A name of the module class, then of `DECISION_CONTEXT` (master04,
    /// "The type environment").
    pub(crate) fn name(&self, name: &str, why: &mut Reasons) -> Result<State, Fault> {
        let module = self.module.module();
        let read = |state: State, why: &mut Reasons| {
            if !matches!(state, State::Present(_)) {
                why.insert(name.to_owned());
            }
            state
        };
        if let Some(state) = self.inputs.get(name) {
            return Ok(read(state.clone(), why));
        }
        if let Some(value) = self.parameters.get(name) {
            return Ok(State::Present(value.clone()));
        }
        if let Some(state) = self.requirements.get(name) {
            return Ok(read(state.clone(), why));
        }
        if let Some(index) = items(&module.definitions)
            .iter()
            .position(|d| d.name == name)
        {
            let kept = self.definition(name, index)?;
            why.extend(kept.reasons);
            return Ok(kept.state);
        }
        if let Some(index) = items(&module.outputs).iter().position(|o| o.name == name) {
            let kept = self.output(index)?;
            why.extend(kept.reasons);
            return Ok(kept.state);
        }
        if NULLARY.contains(&name) {
            return crate::evaluate::context::call(self, name, Vec::new(), &[], why);
        }
        Err(Fault::engine(format!("`{name}` resolves to nothing")))
    }

    /// A definition, evaluated the first time it is read and kept
    /// (master04, "Definitions and functions").
    fn definition(&self, name: &str, index: usize) -> Result<Kept, Fault> {
        if let Some(kept) = self.definitions.borrow().get(name) {
            return Ok(kept.clone());
        }
        let mut reasons = Reasons::new();
        let state = self.at(
            &format!("/definitions/{index}/expression"),
            &Vec::new(),
            &mut reasons,
        )?;
        let kept = Kept { state, reasons };
        self.definitions
            .borrow_mut()
            .insert(name.to_owned(), kept.clone());
        Ok(kept)
    }

    /// An output's value, evaluated once (master09, "Outputs").
    pub(crate) fn output(&self, index: usize) -> Result<Kept, Fault> {
        let name = items(&self.module.module().outputs)
            .get(index)
            .map(|o| o.name.clone())
            .ok_or_else(|| Fault::engine("an output index outside the module"))?;
        if let Some(kept) = self.outputs.borrow().get(&name) {
            return Ok(kept.clone());
        }
        let mut reasons = Reasons::new();
        let state = self.at(
            &format!("/outputs/{index}/expression"),
            &Vec::new(),
            &mut reasons,
        )?;
        let kept = Kept { state, reasons };
        self.outputs.borrow_mut().insert(name, kept.clone());
        Ok(kept)
    }

    /// `scoper.name`: an import's public feature, a table's output, or a
    /// feature of a value.
    fn scoped(
        &self,
        scoper: &Expr,
        name: &str,
        args: Option<&[Expr]>,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        if let ExprKind::Feature {
            scoper: None,
            name: head,
            args: None,
        } = &scoper.kind
            && !locals.iter().any(|(local, _)| local == head)
        {
            if self.module.imports().contains_key(head.as_str()) {
                return self.imported(head, name, args, locals, why);
            }
            if items(&self.module.module().decision_tables)
                .iter()
                .any(|table| &table.name == head)
            {
                let table = self.table(head)?;
                if !matches!(table.state, State::Present(_)) {
                    why.insert(head.clone());
                }
                return Ok(table.output(name));
            }
        }
        let owner = self.eval(scoper, locals, why)?;
        match (owner, args) {
            (State::Present(ElValue::Object(object)), None) => value::feature(&object, name)
                .ok_or_else(|| Fault::engine(format!("no feature `{name}` on the value"))),
            (State::Present(ElValue::Interval(interval)), None) => {
                Ok(interval_feature(&interval, name))
            }
            (State::Present(_), _) => Err(Fault::engine(format!(
                "`{name}` on a value with no such feature"
            ))),
            (State::Absent, _) => Ok(State::Absent),
            (State::Unknown, _) => Ok(State::Unknown),
        }
    }

    /// `alias.name` or `alias.name(args)` of an imported module (master03,
    /// "Imports and visibility").
    fn imported(
        &self,
        alias: &str,
        name: &str,
        args: Option<&[Expr]>,
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        let run = self.import(alias)?;
        let mut inner = Reasons::new();
        let state = match args {
            None => run.name(name, &mut inner)?,
            Some(args) => {
                let values = self.args(args, locals, why)?;
                run.function(name, values, &mut inner)?
            }
        };
        if !matches!(state, State::Present(_)) {
            why.extend(inner.into_iter().map(|reason| format!("{alias}.{reason}")));
        }
        Ok(state)
    }

    /// The run of the module `alias` imports, with its inputs bound by the
    /// import's input bindings.
    fn import(&self, alias: &str) -> Result<Rc<Run<'a>>, Fault> {
        if let Some(run) = self.imports.borrow().get(alias) {
            return Ok(Rc::clone(run));
        }
        let module: &'a LoadedModule = self
            .module
            .imports()
            .get(alias)
            .map(AsRef::as_ref)
            .ok_or_else(|| Fault::engine(format!("no import `{alias}`")))?;
        let (index, import) = items(&self.module.module().imports)
            .iter()
            .enumerate()
            .find(|(_, import)| import.alias == alias)
            .ok_or_else(|| Fault::engine(format!("no import `{alias}`")))?;
        let mut inputs = BTreeMap::new();
        for (j, binding) in items(&import.input_bindings).iter().enumerate() {
            let state = self.at(
                &format!("/imports/{index}/input_bindings/{j}/expression"),
                &Vec::new(),
                &mut Reasons::new(),
            )?;
            inputs.insert(binding.target.clone(), state);
        }
        let run = Rc::new(crate::evaluate::start(
            module,
            self.shared,
            self.ehr,
            &inputs,
            None,
        )?);
        self.imports
            .borrow_mut()
            .insert(alias.to_owned(), Rc::clone(&run));
        Ok(run)
    }

    /// Evaluates call arguments.
    fn args(&self, args: &[Expr], locals: &Locals, why: &mut Reasons) -> Result<Vec<State>, Fault> {
        args.iter().map(|arg| self.eval(arg, locals, why)).collect()
    }

    /// `name(args)`: a function of the module, then of `DECISION_CONTEXT`.
    fn call(
        &self,
        name: &str,
        args: &[Expr],
        locals: &Locals,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        if name == "null_flavour" {
            return crate::evaluate::context::null_flavour(self, args, locals, why);
        }
        let values = self.args(args, locals, why)?;
        if items(&self.module.module().functions)
            .iter()
            .any(|f| f.name == name)
        {
            return self.function(name, values, why);
        }
        crate::evaluate::context::call(self, name, values, args, why)
    }

    /// A function of the module, evaluated per call with its parameters
    /// bound (master04, "Definitions and functions").
    pub(crate) fn function(
        &self,
        name: &str,
        values: Vec<State>,
        why: &mut Reasons,
    ) -> Result<State, Fault> {
        let (index, function) = items(&self.module.module().functions)
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == name)
            .ok_or_else(|| Fault::engine(format!("no function `{name}`")))?;
        let locals: Locals = items(&function.parameters)
            .iter()
            .map(|p| p.name.clone())
            .zip(values)
            .collect();
        self.at(&format!("/functions/{index}/body"), &locals, why)
    }

    /// A binary operator.
    fn binary(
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
    fn unary(&self, function: &str, symbol: &str, state: &State) -> Result<State, Fault> {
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
    fn quantified(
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
    fn case_table(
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
    fn matches(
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

    /// The clock of the evaluation.
    pub(crate) fn clock(&self) -> &Clock {
        &self.shared.clock
    }
}

/// A feature of an interval value: `lower` and `upper`.
fn interval_feature(interval: &ElIntervalValue, name: &str) -> State {
    let bound = match name {
        "lower" => &interval.lower,
        "upper" => &interval.upper,
        _ => return State::Unknown,
    };
    bound.as_ref().map_or(State::Absent, |(value, _)| {
        State::Present((**value).clone())
    })
}

/// The truth of a condition state: `None` for absent, unknown or a value
/// that is no `Boolean`.
pub(crate) fn truth(state: &State) -> Truth {
    match state {
        State::Present(ElValue::Boolean(held)) => Some(*held),
        _ => None,
    }
}

/// The state of a truth.
pub(crate) fn state_of(truth: Truth) -> State {
    truth.map_or(State::Unknown, State::boolean)
}

/// Kleene `or` of two truths.
fn or(a: Truth, b: Truth) -> Truth {
    Logic::Or.apply(a, b)
}

/// Kleene `or` over many truths.
fn any(truths: impl Iterator<Item = Truth>) -> Truth {
    truths.fold(Some(false), or)
}

/// The logical operators (master04 rule 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Logic {
    And,
    Or,
    Xor,
    Implies,
}

impl Logic {
    fn of(function: &str) -> Option<Self> {
        Some(match function {
            "conjunction" => Self::And,
            "disjunction" => Self::Or,
            "exclusive_disjunction" => Self::Xor,
            "implication" => Self::Implies,
            _ => return None,
        })
    }

    /// Kleene's strong three-valued logic.
    pub(crate) fn apply(self, a: Truth, b: Truth) -> Truth {
        match self {
            Self::And => match (a, b) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            },
            Self::Or => match (a, b) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            },
            Self::Xor => Some(a? != b?),
            Self::Implies => Self::Or.apply(a.map(|a| !a), b),
        }
    }
}

/// The value of a literal: a real as binary64 (master04, "Numbers": a
/// decimal literal converts once to the nearest binary64 value).
pub(crate) fn literal_value(literal: &ElLiteral) -> ElValue {
    match literal {
        ElLiteral::Boolean(held) => ElValue::Boolean(*held),
        ElLiteral::Integer(n) => i32::try_from(*n).map_or(ElValue::Integer64(*n), ElValue::Integer),
        ElLiteral::Real(x) => ElValue::Double(*x),
        ElLiteral::String(text) => ElValue::String(text.clone()),
        ElLiteral::Character(c) => ElValue::Character(*c),
        ElLiteral::Date(text) => ElValue::Date(text.clone()),
        ElLiteral::Time(text) => ElValue::Time(text.clone()),
        ElLiteral::DateTime(text) => ElValue::DateTime(text.clone()),
        ElLiteral::Duration(text) => ElValue::Duration(text.clone()),
        ElLiteral::TermCode(text) => ElValue::TerminologyCode(text.clone()),
    }
}

/// The value of a structured literal.
fn structure_value(structure: &ElPrimitive) -> Result<ElValue, Fault> {
    let values = |items: &[ElLiteral]| items.iter().map(literal_value).collect::<Vec<_>>();
    Ok(match structure {
        ElPrimitive::Value(literal) => literal_value(literal),
        ElPrimitive::List(items) => ElValue::List(values(items)),
        ElPrimitive::Array(items) => ElValue::Array(values(items)),
        ElPrimitive::Set(items) => {
            let mut unique: Vec<ElValue> = Vec::new();
            for value in values(items) {
                if !unique.contains(&value) {
                    unique.push(value);
                }
            }
            ElValue::Set(unique)
        }
        ElPrimitive::Interval(interval) => ElValue::Interval(interval_value(interval)?),
        ElPrimitive::Map(entries) => ElValue::Map(
            entries
                .iter()
                .map(|(key, value)| Ok((literal_value(key), structure_value(value)?)))
                .collect::<Result<_, Fault>>()?,
        ),
    })
}

/// The value of an interval literal; `|c +/- m|` is `|c - m .. c + m|`.
pub(crate) fn interval_value(interval: &ElInterval) -> Result<ElIntervalValue, Fault> {
    Ok(match interval {
        ElInterval::Bounded { lower, upper } => ElIntervalValue {
            lower: lower
                .as_ref()
                .map(|b| (Box::new(literal_value(&b.value)), b.included)),
            upper: upper
                .as_ref()
                .map(|b| (Box::new(literal_value(&b.value)), b.included)),
        },
        ElInterval::Tolerance { centre, margin } => {
            let (Some(c), Some(m)) = (
                Number::of(&literal_value(centre)),
                Number::of(&literal_value(margin)),
            ) else {
                return Err(Fault::engine("a tolerance interval that is not numeric"));
            };
            let side = |function: &str| {
                number::arithmetic(function, c, m)
                    .map(|n| (Box::new(n.value()), true))
                    .map_err(|_unread| Fault::engine("a tolerance interval out of range"))
            };
            ElIntervalValue {
                lower: Some(side("subtract")?),
                upper: Some(side("add")?),
            }
        }
    })
}

/// `openehr-lang`'s value environment over a run, for the matchers it
/// evaluates.
struct Adapter<'r, 'a> {
    run: &'r Run<'a>,
    locals: &'r Locals,
}

impl ValueEnv for Adapter<'_, '_> {
    fn feature(
        &self,
        scope: ValueScope<'_>,
        name: &str,
        args: Option<&[Option<ElValue>]>,
        at: usize,
    ) -> Result<Option<ElValue>, ElEvalError> {
        let failed = |fault: Fault| ElEvalError {
            at,
            kind: ElEvalErrorKind::Environment {
                message: fault.detail,
            },
        };
        let mut why = Reasons::new();
        let state = match (scope, args) {
            (ValueScope::Context, None) => {
                match self.locals.iter().rev().find(|(local, _)| local == name) {
                    Some((_, state)) => state.clone(),
                    None => self.run.name(name, &mut why).map_err(failed)?,
                }
            }
            (ValueScope::Context, Some(args)) => {
                let values = args.iter().cloned().map(State::or_unknown).collect();
                crate::evaluate::context::call(self.run, name, values, &[], &mut why)
                    .map_err(failed)?
            }
            (ValueScope::Value(ElValue::Object(object)), None) => {
                value::feature(object, name).unwrap_or(State::Unknown)
            }
            _ => State::Unknown,
        };
        Ok(state.present().cloned())
    }
}

/// Orders two values by master04 and master05, for sorting; `None` when
/// they are not ordered against each other.
pub(crate) fn ordering(run: &Run<'_>, a: &ElValue, b: &ElValue) -> Option<Ordering> {
    match compare::relation(run, "less_than", a, b) {
        Compared::Truth(Some(true)) => Some(Ordering::Less),
        Compared::Truth(Some(false)) => match compare::relation(run, "equal", a, b) {
            Compared::Truth(Some(true)) => Some(Ordering::Equal),
            Compared::Truth(Some(false)) => Some(Ordering::Greater),
            _ => None,
        },
        _ => None,
    }
}
