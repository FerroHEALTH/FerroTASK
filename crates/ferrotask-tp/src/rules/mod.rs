// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definition rules of the PROC 2.0.0 draft (Conformance, "Definition
//! rules (D, L)"), D1 to D6, over a definition read onto the generated
//! model, and D6.
//!
//! [`moves`] gives, from the same walk, each engine move with whether a
//! person confirms it.
//!
//! [`check`] walks a `WORK_PLAN` or `TASK_DEFINITION` once and returns every
//! refusal, each naming its rule and the JSON pointer of the member at
//! fault: D1 every invariant of the definition package and every
//! enumeration value outside its set; D2 the `DEFINITION_ID` grammar; D3
//! complete references, none with a version modifier from a `published`
//! definition; D4 every inline expression through the [`ExpressionCheck`]
//! port; D5 every dependency and module resolved through the
//! [`DefinitionSource`] and [`ModuleSource`] ports; D6 every decision call
//! and library expression against the signature of the module it names.
//! [`template`] is D7, the conformance of a
//! definition to the template it names, which the library runs beside
//! [`check`] through the [`TemplateCheck`](crate::source::TemplateCheck)
//! port.

pub mod authentication;
mod expressions;
mod items;
mod tasks;
pub mod template;
mod timing;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

use ferrotask_operator_api::artefact::{Move, MoveKind};
use ferrotask_operator_api::lifecycle::LifecycleState;
use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::refresh_policy::RefreshPolicy;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

use crate::id::{self, DefinitionIdParts};
use crate::priority::Priority;
use crate::refusal::{Fault, Refusal};
use crate::signature::SignatureCheck;
use crate::source::{DefinitionSource, ExpressionCheck, ModuleSource};
use ferrotask_operator_api::definition_class::DefinitionClass;

/// What the check reaches beyond the definition.
#[derive(Clone, Copy)]
pub struct Ports<'a> {
    /// The loaded definitions.
    pub definitions: &'a dyn DefinitionSource,
    /// The loaded decision modules.
    pub modules: &'a dyn ModuleSource,
    /// The EL expression check.
    pub expressions: &'a dyn ExpressionCheck,
    /// The keys a published definition's signature verifies under.
    pub signatures: &'a dyn SignatureCheck,
}

impl std::fmt::Debug for Ports<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ports")
    }
}

/// Returns every refusal of `definition` under the definition rules, in
/// document order; empty when it satisfies them all.
#[must_use]
pub fn check(definition: &ProcDefinition, ports: Ports<'_>) -> Vec<Refusal> {
    walked(definition, ports).refusals
}

/// Returns each engine move of `definition` in document order, with whether
/// a person confirms it, as the walk of [`check`] derives it.
#[must_use]
pub fn moves(definition: &ProcDefinition, ports: Ports<'_>) -> Vec<Move> {
    walked(definition, ports).moves
}

/// The checker after one walk of `definition`.
fn walked<'a>(definition: &ProcDefinition, ports: Ports<'a>) -> Checker<'a> {
    let mut checker = Checker::new(ports);
    let description = match definition {
        ProcDefinition::WorkPlan(plan) => {
            checker.work_plan(plan);
            plan.description.as_deref()
        }
        ProcDefinition::TaskDefinition(task) => {
            checker.task_definition(task);
            task.description.as_deref()
        }
    };
    checker.authentication(
        definition,
        description.and_then(|description| LifecycleState::named(&description.lifecycle_state)),
    );
    checker
}

/// A context variable as the rules read it.
#[derive(Debug, Clone)]
struct Variable {
    ty: String,
    patient_derived: bool,
    writable: bool,
    local: bool,
    external_not_on_change: Option<usize>,
}

pub(super) struct Checker<'a> {
    ports: Ports<'a>,
    refusals: Vec<Refusal>,
    path: Vec<String>,
    own_id: String,
    published: bool,
    variables: BTreeMap<String, Variable>,
    bound: Vec<(String, String)>,
    group_subject: bool,
    focused: usize,
    trigger_reads: BTreeSet<String>,
    plan_ids: BTreeSet<String>,
    item_plan: BTreeMap<String, String>,
    derived: BTreeSet<String>,
    confirmation: Option<ConfirmationPolicy>,
    // The move a state trigger causes: the one of the spec that holds it, and
    // a repeat's `until`, the one place a trigger sits outside them all.
    trigger: MoveKind,
    // The codes of the `openehr` terminology the expression being checked may
    // write in the openEHR form: the task priority codes inside a `priority`.
    openehr_codes: &'static [&'static str],
    moves: Vec<Move>,
}

macro_rules! closed {
    ($checker:expr, $segment:expr, $enumeration:literal, $value:expr, $ty:ident) => {
        $crate::rules::closed!($checker, $segment, $enumeration, opt Some(&$value), $ty)
    };
    ($checker:expr, $segment:expr, $enumeration:literal, opt $value:expr, $ty:ident) => {
        if let Some($ty::Other(value)) = $value {
            $checker.refuse_at(
                $segment,
                $crate::refusal::Fault::Enumeration {
                    enumeration: $enumeration,
                    value: value.clone(),
                },
            );
        }
    };
}
pub(super) use closed;

impl<'a> Checker<'a> {
    fn new(ports: Ports<'a>) -> Self {
        Self {
            ports,
            refusals: Vec::new(),
            path: Vec::new(),
            own_id: String::new(),
            published: false,
            variables: BTreeMap::new(),
            bound: Vec::new(),
            group_subject: false,
            focused: 0,
            trigger_reads: BTreeSet::new(),
            plan_ids: BTreeSet::new(),
            item_plan: BTreeMap::new(),
            derived: BTreeSet::new(),
            confirmation: None,
            trigger: MoveKind::Repeat,
            openehr_codes: &[],
            moves: Vec::new(),
        }
    }

    /// Whether `reads` names a patient-derived variable of the context.
    pub(super) fn reads_patient(&self, reads: &BTreeSet<String>) -> bool {
        reads.iter().any(|name| {
            !self.bound.iter().any(|(bound, _)| bound == name)
                && self.variables.get(name).is_some_and(|v| v.patient_derived)
        })
    }

    /// Records the move of `kind` here, under `policy`, whose trigger `reads`
    /// the variables given, and refuses its `confirmation` under D10 when it
    /// is `none` on a move that reads patient data.
    pub(super) fn confirmed(
        &mut self,
        kind: MoveKind,
        policy: Option<&ConfirmationPolicy>,
        reads: &BTreeSet<String>,
    ) {
        let person_confirms = self.reads_patient(reads);
        if policy == Some(&ConfirmationPolicy::None) && person_confirms {
            self.refuse_at("confirmation", Fault::UnconfirmedPatientMove);
        }
        self.moves.push(Move {
            path: self.pointer(),
            kind,
            confirmation: policy.map(|policy| policy.as_str().to_owned()),
            person_confirms,
            authorisation_lifts: false,
        });
    }

    /// Checks a task's `priority` as a `Terminology_code` (D4) and records its
    /// move from the variables its inline expression reads.
    pub(super) fn priority(&mut self, priority: &ContextExpression) {
        self.at("priority", |checker| {
            // NOTE: PROC 2.0.0 draft, TASK.priority and "The expression profile": a `Terminology_code`, `[openehr::<code>]` for a `task priority` code.
            let held = std::mem::replace(&mut checker.openehr_codes, &Priority::CODES);
            checker.context_expression(priority, Some("Terminology_code"));
            checker.openehr_codes = held;
            checker.priority_move(priority);
        });
    }

    /// Checks the priority a task takes from the task definition it refines
    /// against the plan's context (D4), refused at the task, and records
    /// its move there.
    pub(super) fn inherited_priority(&mut self, priority: &ContextExpression) {
        if let Some(text) = priority.expression.as_deref() {
            // NOTE: PROC 2.0.0 draft, "Task priority" and rule D4: the engine evaluates an inherited priority over the plan's context, so it is checked there.
            let held = std::mem::replace(&mut self.openehr_codes, &Priority::CODES);
            if let Err(error) = self.inline(text, "Terminology_code") {
                self.refuse(Fault::Expression(error));
            }
            self.openehr_codes = held;
        }
        self.priority_move(priority);
    }

    /// Records, at the current element, the move of the priority `priority`
    /// gives from the variables its inline expression reads: a task's own,
    /// or at the task, the one it takes from the task definition it refines.
    pub(super) fn priority_move(&mut self, priority: &ContextExpression) {
        // NOTE: no specification governs this: our own design; the engine evaluates only an inline priority, so a library one holds no move.
        let Some(source) = priority.expression.as_deref() else {
            return;
        };
        let reads = self.ports.expressions.reads(source);
        // NOTE: PROC 2.0.0 draft, "Task priority": a priority from patient data takes effect without a person only under an authorisation of the implementation.
        let person_confirms = self.reads_patient(&reads);
        self.moves.push(Move {
            path: self.pointer(),
            kind: MoveKind::Priority,
            confirmation: None,
            person_confirms,
            authorisation_lifts: person_confirms,
        });
    }

    /// Runs `f` with `kind` as the move a state trigger causes and `policy`
    /// as the confirmation a state trigger without its own takes.
    pub(super) fn confirming<R>(
        &mut self,
        kind: MoveKind,
        policy: Option<&ConfirmationPolicy>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let held = std::mem::replace(&mut self.confirmation, policy.cloned());
        let trigger = std::mem::replace(&mut self.trigger, kind);
        let result = f(self);
        self.confirmation = held;
        self.trigger = trigger;
        result
    }

    /// Runs `f` with `segment` appended to the path.
    pub(super) fn at<R>(&mut self, segment: impl Display, f: impl FnOnce(&mut Self) -> R) -> R {
        self.path.push(segment.to_string());
        let result = f(self);
        self.path.pop();
        result
    }

    pub(super) fn pointer(&self) -> String {
        let mut pointer = String::new();
        for segment in &self.path {
            pointer.push('/');
            pointer.push_str(&segment.replace('~', "~0").replace('/', "~1"));
        }
        pointer
    }

    pub(super) fn refuse(&mut self, fault: Fault) {
        let path = self.pointer();
        self.refusals.push(Refusal { path, fault });
    }

    pub(super) fn refuse_at(&mut self, segment: impl Display, fault: Fault) {
        self.at(segment, |checker| checker.refuse(fault));
    }

    /// Refuses `fault` at the member `path` below the current one.
    pub(super) fn refuse_under(&mut self, path: &[String], fault: Fault) {
        let depth = self.path.len();
        self.path.extend(path.iter().cloned());
        self.refuse(fault);
        self.path.truncate(depth);
    }

    pub(super) fn invariant(&mut self, class: &'static str, invariant: &'static str) {
        self.refuse(Fault::Invariant { class, invariant });
    }

    pub(super) fn invariant_at(
        &mut self,
        segment: impl Display,
        class: &'static str,
        invariant: &'static str,
    ) {
        self.refuse_at(segment, Fault::Invariant { class, invariant });
    }

    /// The common part of both roots: identifier, lifecycle, context.
    fn root(
        &mut self,
        class: DefinitionClass,
        definition_id: &str,
        lifecycle_state: Option<&str>,
        context: Option<&Vec<ContextVariable>>,
    ) {
        definition_id.clone_into(&mut self.own_id);
        let parts = self.at("definition_id", |checker| {
            checker.at("value", |checker| match id::definition_id(definition_id) {
                Ok(parts) => {
                    if parts.class != class {
                        checker.refuse(Fault::IdentifierClass {
                            expected: class,
                            found: parts.class,
                        });
                    }
                    Some(parts)
                }
                Err(error) => {
                    checker.refuse(Fault::Identifier(error));
                    None
                }
            })
        });
        if let Some(state) = lifecycle_state {
            self.lifecycle(state, parts.as_ref());
        }
        if let Some(context) = context {
            self.at("context", |checker| checker.context(context));
        }
    }

    fn lifecycle(&mut self, state: &str, parts: Option<&DefinitionIdParts>) {
        let modifier = parts.and_then(|parts| parts.version.modifier.as_deref());
        // NOTE: PROC 2.0.0 draft, PROC_DEFINITION.Inv_identifier_matches_state,
        // over the lifecycle states of BASE Artefact Identification.
        let Some(named) = LifecycleState::named(state) else {
            let value = state.to_owned();
            self.at("description", |checker| {
                checker.refuse_at(
                    "lifecycle_state",
                    Fault::Enumeration {
                        enumeration: "lifecycle state",
                        value,
                    },
                );
            });
            return;
        };
        let matches = match named {
            LifecycleState::Published | LifecycleState::Deprecated => modifier.is_none(),
            LifecycleState::ReleaseCandidate => modifier.is_some_and(|m| m.starts_with("rc")),
            LifecycleState::Development => {
                modifier.is_some_and(|m| m.starts_with("alpha") || m.starts_with("beta"))
            }
            LifecycleState::Rejected => true,
        };
        self.published = named == LifecycleState::Published;
        if parts.is_some() && !matches {
            self.invariant_at(
                "definition_id",
                "PROC_DEFINITION",
                "Inv_identifier_matches_state",
            );
        }
    }

    fn context(&mut self, context: &[ContextVariable]) {
        for (index, variable) in context.iter().enumerate() {
            let (name, ty, writable) = match variable {
                ContextVariable::ParameterVariable(v) => (&v.name, &v.r#type, false),
                ContextVariable::LocalVariable(v) => (&v.name, &v.r#type, true),
                ContextVariable::ExternalVariable(v) => (&v.name, &v.r#type, true),
            };
            let patient_derived = self.derived.contains(name) || crate::derived::declared(variable);
            let external_not_on_change = match variable {
                ContextVariable::ExternalVariable(v)
                    if v.refresh != Some(RefreshPolicy::OnChange) =>
                {
                    Some(index)
                }
                _ => None,
            };
            if self.variables.contains_key(name) {
                self.invariant_at(index, "PROC_DEFINITION", "Inv_variable_names_unique");
                continue;
            }
            self.variables.insert(
                name.clone(),
                Variable {
                    ty: ty.clone(),
                    patient_derived,
                    writable,
                    local: matches!(variable, ContextVariable::LocalVariable(_)),
                    external_not_on_change,
                },
            );
        }
        for (index, variable) in context.iter().enumerate() {
            self.at(index, |checker| checker.variable(variable));
        }
    }

    /// `EXTERNAL_VARIABLE.Inv_trigger_needs_requirements`, once every state
    /// trigger has been read.
    fn trigger_requirements(&mut self) {
        let offending: BTreeSet<usize> = self
            .trigger_reads
            .iter()
            .filter_map(|name| self.variables.get(name)?.external_not_on_change)
            .collect();
        for index in offending {
            self.at("context", |checker| {
                checker.invariant_at(index, "EXTERNAL_VARIABLE", "Inv_trigger_needs_requirements");
            });
        }
    }

    fn work_plan(&mut self, plan: &WorkPlan) {
        let expressions = self.ports.expressions;
        self.derived = crate::derived::patient_derived(plan, &|text| expressions.reads(text));
        self.group_subject = matches!(
            plan.subject_kind,
            Some(openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind::Group)
        );
        self.root(
            DefinitionClass::WorkPlan,
            &plan.definition_id.value,
            plan.description
                .as_deref()
                .map(|d| d.lifecycle_state.as_str()),
            plan.context.as_ref(),
        );
        self.plan_structure(plan);
        if let Some(origin) = &plan.timeline_origin {
            self.at("timeline_origin", |checker| {
                checker.context_expression(origin, Some("Iso8601_date_time"));
            });
        }
        self.at("plans", |checker| {
            for (index, task_plan) in plan.plans.iter().enumerate() {
                checker.at(index, |checker| checker.task_plan(task_plan));
            }
        });
        self.trigger_requirements();
    }

    fn task_definition(&mut self, task: &TaskDefinition) {
        self.root(
            DefinitionClass::TaskDefinition,
            &task.definition_id.value,
            task.description
                .as_deref()
                .map(|d| d.lifecycle_state.as_str()),
            task.context.as_ref(),
        );
        self.task_definition_body(task);
        self.trigger_requirements();
    }

    /// The scope an expression is checked in: the context variables and
    /// the names the place binds, innermost last.
    pub(super) fn scope(&self) -> crate::source::ExpressionScope {
        let mut variables: BTreeMap<&str, &str> = self
            .variables
            .iter()
            .map(|(name, variable)| (name.as_str(), variable.ty.as_str()))
            .collect();
        for (name, ty) in &self.bound {
            variables.insert(name, ty);
        }
        crate::source::ExpressionScope {
            variables: variables
                .into_iter()
                .map(|(name, ty)| (name.to_owned(), ty.to_owned()))
                .collect(),
        }
    }
}
