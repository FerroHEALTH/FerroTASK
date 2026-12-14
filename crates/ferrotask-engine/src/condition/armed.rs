// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The conditions an armed item waits on, evaluated at run time.
//!
//! They are its `START_SPEC.preconditions`, its `EXIT_SPEC.condition` and
//! each `STATE_TRIGGER` among its events, evaluated over the values an
//! execution holds (PROC 2.0.0 draft,
//! "Availability", `EXIT_SPEC`, `STATE_TRIGGER`, and "Engine moves,
//! confirmation and the never-list").
//!
//! Each verdict carries what the confirmation rule reads: its [`Origin`],
//! patient-derived when the condition reads a patient-derived variable, and
//! its basis, the names of those variables, which a `PROPOSAL` records.
//! [`preconditions`] reads the conjunction of `start.preconditions`;
//! [`exit_condition`] fires on `True` alone; [`trigger`] tells whether a
//! state trigger occurs by its `edge`, given what it was when last
//! evaluated.

use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::state_trigger::StateTrigger;
use openehr_proc::draft::proc_2_0::definition::trigger_edge::TriggerEdge;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;

use crate::condition::compile::Condition;
use crate::condition::context::{Origin, PlanContext};
use crate::condition::outcome::{self, OutcomeError};
use crate::group::Classification;

/// What the confirmation rule reads of the conditions a verdict rests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Basis {
    /// Patient-derived when any condition reads a patient-derived variable.
    pub origin: Origin,
    /// The names of the patient-derived variables read, each once, in order.
    pub variables: Vec<String>,
}

impl Basis {
    /// The basis of `condition` over `context`: the patient-derived
    /// variables it reads, and patient-derived when it reads any.
    pub(crate) fn read_by(context: &PlanContext, condition: &Condition) -> Self {
        let variables = context
            .names()
            .filter(|name| {
                context.reads(condition, name) && context.origin_of(name) == Some(Origin::Patient)
            })
            .map(|name| name.as_str().to_owned())
            .collect::<Vec<_>>();
        let origin = if variables.is_empty() {
            condition.origin()
        } else {
            Origin::Patient
        };
        Self { origin, variables }
    }

    /// The workflow basis: no patient-derived variable.
    #[must_use]
    pub fn workflow() -> Self {
        Self {
            origin: Origin::Workflow,
            variables: Vec::new(),
        }
    }

    /// Adds the variables and the origin of `other`.
    pub fn join(&mut self, other: Self) {
        self.origin = self.origin.max(other.origin);
        for variable in other.variables {
            if !self.variables.contains(&variable) {
                self.variables.push(variable);
            }
        }
    }
}

/// The verdict on a task's `start.preconditions` ("Availability").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preconditions {
    /// Every precondition is `True`.
    Hold,
    /// A precondition is `False` or unknown: the task stays `planned`.
    Wait,
    /// No precondition is `False` or unknown and one is absent-driven: the
    /// engine raises a `data_absent` proposal on the task.
    DataAbsent,
}

/// A verdict with the basis it rests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict<T> {
    /// The verdict.
    pub verdict: T,
    /// What it rests on.
    pub basis: Basis,
}

/// Evaluates `start.preconditions` over the context of `plan` with
/// `values`; `None` when the start has none.
///
/// Only `True` satisfies a precondition. A list of them is a conjunction:
/// one `False` or unknown keeps the task waiting, and the task's data is
/// missing (`data_absent`) only when every member that is not `True` is
/// absent-driven.
///
/// # Errors
///
/// Returns the [`OutcomeError`] of a member that cannot be evaluated.
pub fn preconditions(
    plan: &WorkPlan,
    start: &StartSpec,
    values: &[&ContextValue],
) -> Result<Option<Verdict<Preconditions>>, OutcomeError> {
    let Some(members) = start.preconditions.as_ref().filter(|list| !list.is_empty()) else {
        return Ok(None);
    };
    let mut basis = Basis::workflow();
    let mut waits = false;
    let mut absent = false;
    for member in members {
        let (classification, read) = classified(plan, member, values)?;
        basis.join(read);
        match classification {
            Classification::True => {}
            Classification::False | Classification::Unknown => waits = true,
            Classification::AbsentDriven => absent = true,
        }
    }
    // NOTE: PROC 2.0.0 draft, "Availability": false and unknown keep the task planned, and an
    // absent-driven precondition raises a data_absent proposal.
    let verdict = if waits {
        Preconditions::Wait
    } else if absent {
        Preconditions::DataAbsent
    } else {
        Preconditions::Hold
    };
    Ok(Some(Verdict { verdict, basis }))
}

/// Evaluates `exit.condition` over the context of `plan` with `values`:
/// `true` when it is `True`, which alone triggers the exit; `None` when the
/// exit has no condition.
///
/// # Errors
///
/// Returns the [`OutcomeError`] of a condition that cannot be evaluated.
pub fn exit_condition(
    plan: &WorkPlan,
    exit: &ExitSpec,
    values: &[&ContextValue],
) -> Result<Option<Verdict<bool>>, OutcomeError> {
    let Some(condition) = exit.condition.as_deref() else {
        return Ok(None);
    };
    let (classification, basis) = classified(plan, condition, values)?;
    // NOTE: PROC 2.0.0 draft, EXIT_SPEC: False, absent and unknown do not trigger the exit.
    Ok(Some(Verdict {
        verdict: classification == Classification::True,
        basis,
    }))
}

/// When a state trigger is evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evaluation {
    /// When the item that holds it is armed.
    Arming,
    /// After arming, with whether the condition was `True` when last
    /// evaluated.
    Since {
        /// Whether it was `True`.
        was_true: bool,
    },
}

/// Whether a state trigger occurs, and whether its condition is `True`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Triggered {
    /// The trigger occurs now.
    pub occurs: bool,
    /// The condition is `True`, which the next evaluation reads.
    pub is_true: bool,
}

/// A state trigger whose `edge` is outside the `TRIGGER_EDGE` set.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TriggerError {
    /// The edge is outside its set.
    #[error("{0:?} is not a TRIGGER_EDGE")]
    NotAnEdge(String),
    /// The condition cannot be evaluated.
    #[error(transparent)]
    Outcome(#[from] OutcomeError),
}

/// Evaluates the state trigger `trigger` over the context of `plan` with
/// `values`, at `when`.
///
/// `becomes_true` occurs on a change from not `True` to `True` after
/// arming; `is_true` occurs also when the condition is `True` at arming.
///
/// # Errors
///
/// Returns [`TriggerError::NotAnEdge`] for an edge outside its set and the
/// [`OutcomeError`] of a condition that cannot be evaluated.
pub fn trigger(
    plan: &WorkPlan,
    trigger: &StateTrigger,
    values: &[&ContextValue],
    when: Evaluation,
) -> Result<Verdict<Triggered>, TriggerError> {
    let (classification, basis) = classified(plan, &trigger.condition, values)?;
    let is_true = classification == Classification::True;
    // NOTE: PROC 2.0.0 draft, STATE_TRIGGER: False, absent and unknown never make it occur.
    let edge = trigger.edge.as_ref().unwrap_or(&TriggerEdge::BecomesTrue);
    let occurs = match (edge, when) {
        (TriggerEdge::Other(edge), _) => return Err(TriggerError::NotAnEdge(edge.clone())),
        (TriggerEdge::BecomesTrue, Evaluation::Arming) => false,
        (TriggerEdge::IsTrue, Evaluation::Arming) => is_true,
        (_, Evaluation::Since { was_true }) => is_true && !was_true,
    };
    Ok(Verdict {
        verdict: Triggered { occurs, is_true },
        basis,
    })
}

/// Whether `expression` reads `variable`, itself or through a context
/// expression.
///
/// # Errors
///
/// Returns the [`OutcomeError`] of an expression that does not compile.
pub fn reads(
    plan: &WorkPlan,
    expression: &ContextExpression,
    variable: &str,
) -> Result<bool, OutcomeError> {
    let (context, condition) = outcome::compile(plan, expression)?;
    Ok(context
        .names()
        .any(|name| name.as_str() == variable && context.reads(&condition, name)))
}

/// `expression` evaluated and classified, with its basis.
fn classified(
    plan: &WorkPlan,
    expression: &ContextExpression,
    values: &[&ContextValue],
) -> Result<(Classification, Basis), OutcomeError> {
    let (context, condition) = outcome::compile(plan, expression)?;
    let (bound, states) = outcome::bind(&context, values)?;
    let holds = condition.holds(&bound).map_err(OutcomeError::Evaluation)?;
    let classification = outcome::classification(holds, &condition, &context, &states);
    Ok((classification, Basis::read_by(&context, &condition)))
}

/// The origin of what can start an item, read from `start` unevaluated.
///
/// It is patient-derived when one of its `preconditions` or a
/// `STATE_TRIGGER` among its `events` reads a patient-derived variable, and
/// when one does not compile, a library expression included, since what it
/// reads cannot be told (`docs/architecture.md` section 10.1, the trigger
/// of an action). An item with no `start` starts on workflow facts alone.
#[must_use]
pub fn start_origin(plan: &WorkPlan, start: Option<&StartSpec>) -> Origin {
    use openehr_proc::draft::proc_2_0::definition::plan_event::PlanEvent;
    let Some(start) = start else {
        return Origin::Workflow;
    };
    let triggers = start
        .events
        .iter()
        .flatten()
        .filter_map(|event| match event {
            PlanEvent::StateTrigger(trigger) => Some(&trigger.condition),
            _ => None,
        });
    start
        .preconditions
        .iter()
        .flatten()
        .chain(triggers)
        .map(|expression| {
            outcome::compile(plan, expression)
                .map_or(Origin::Patient, |(_, condition)| condition.origin())
        })
        .max()
        .unwrap_or(Origin::Workflow)
}
