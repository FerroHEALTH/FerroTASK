// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task execution's priority as the plan's own expression (PROC 2.0.0
//! draft, "Task priority", `TASK.priority` and rule E29).
//!
//! [`expression`] names the expression a task takes: its own, else the one
//! of the task definition it refines. [`constant`] is its value when it
//! reads no variable, which a reach writes on the new record. [`evaluate`]
//! gives its value over the plan's context, with the patient-derived
//! variables it read, and [`decide`] says what the engine does with it: a
//! pinned priority stays, a value from workflow facts or under an
//! authorisation applies, and any other value is proposed. [`set`] makes
//! the change with its `RECORD_EVENT`.

use std::collections::BTreeSet;

use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::value::ElValue;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;

use ferrotask_tp::priority::Priority;

use crate::condition::armed::Basis;
use crate::condition::compile::{Condition, EvaluationError};
use crate::condition::context::{Origin, PlanContext};
use crate::condition::outcome::{self, OutcomeError};
use crate::condition::values::ContextValues;
use crate::expression::scope::Scope;
use crate::history::{self, EventRefusal, Header, Pending};
use crate::perform;

/// The expression that gives the priority of a task execution of `item`:
/// the item's own `priority`, else the one of the task definition in
/// `task_definitions` it refines; `None` for a group or a task with none.
#[must_use]
pub fn expression<'a>(
    item: &'a PlanItem,
    task_definitions: &'a [TaskDefinition],
) -> Option<&'a ContextExpression> {
    let own = match item {
        PlanItem::PerformableTask(task) => task.priority.as_ref(),
        PlanItem::SubPlanTask(task) => task.priority.as_ref(),
        PlanItem::DecisionTask(task) => task.priority.as_ref(),
        PlanItem::HandOffTask(task) => task.priority.as_ref(),
        PlanItem::ExternalRequestTask(task) => task.priority.as_ref(),
        PlanItem::SystemRequestTask(task) => task.priority.as_ref(),
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => return None,
    };
    // NOTE: PROC 2.0.0 draft, "Task priority": the value of TASK.priority, or of its task definition's.
    own.map(AsRef::as_ref).or_else(|| {
        perform::refined(item, task_definitions)
            .and_then(|definition| definition.priority.as_deref())
    })
}

/// The value of `expression` when it reads no variable, such as the literal
/// `[openehr::urgent]`.
///
/// `None` when it reads one, names a library expression, gives no code, or
/// is outside the profile the loader holds a priority to.
#[must_use]
pub fn constant(expression: &ContextExpression) -> Option<TerminologyCode> {
    if expression.library_ref.is_some() {
        return None;
    }
    let source = expression.expression.as_deref()?;
    // NOTE: PROC 2.0.0 draft, "The expression profile": a priority outside the profile, such as `[openehr::elective]`, gives no value.
    crate::expression::check(
        source,
        &Scope::default(),
        &ElType::TerminologyCode,
        &Priority::CODES,
    )
    .ok()?;
    // NOTE: an expression with a free variable does not compile in the empty context, so only a constant passes.
    let empty = PlanContext::builder().build().ok()?;
    let condition = Condition::compile(source, &empty).ok()?;
    match condition.evaluate(&ContextValues::new(&empty)) {
        Ok(Some(value)) => code(&value),
        Ok(None) | Err(_) => None,
    }
}

/// A priority expression's value with the patient-derived variables it
/// read.
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluated {
    /// The code it gives; `None` when a value it reads is absent or
    /// unknown, which gives no priority.
    pub code: Option<TerminologyCode>,
    /// What it rests on.
    pub basis: Basis,
}

/// A priority expression that cannot be evaluated.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PriorityError {
    /// The expression does not compile, bind or evaluate.
    #[error(transparent)]
    Outcome(#[from] OutcomeError),
    /// The expression gives a value of another type than `Terminology_code`.
    #[error("a priority expression gives a {found}, not a Terminology_code")]
    NotACode {
        /// The type it checked as.
        found: ElType,
    },
}

/// Evaluates `expression` over the context of `plan` with `values`.
///
/// # Errors
///
/// Returns [`PriorityError::Outcome`] for a library expression, a context
/// or an expression that does not compile, a value that cannot be bound or
/// an evaluation that fails, and [`PriorityError::NotACode`] for an
/// expression of another type.
pub fn evaluate(
    plan: &WorkPlan,
    expression: &ContextExpression,
    values: &[&ContextValue],
) -> Result<Evaluated, PriorityError> {
    let (context, condition) = compiled(plan, expression)?;
    let (bound, _) = outcome::bind(&context, values).map_err(OutcomeError::Bind)?;
    let value = condition
        .evaluate(&bound)
        .map_err(|error| OutcomeError::Evaluation(EvaluationError::Eval(error)))?;
    let code = value.as_ref().and_then(code).map(|mut written| {
        // NOTE: CDS 3.0.0 draft master12, Terminology codes: a code read with a `uri` is written back with it.
        written.uri = bound.uri(&written).map(str::to_owned);
        written
    });
    Ok(Evaluated {
        code,
        basis: Basis::read_by(&context, &condition),
    })
}

/// The origin of `expression`'s values over the context of `plan`:
/// `Patient` when it reads a patient-derived variable, else the origin
/// its compiled condition gives.
///
/// # Errors
///
/// As [`evaluate`], for a library expression or one that does not compile
/// or gives no `Terminology_code`.
pub fn origin(plan: &WorkPlan, expression: &ContextExpression) -> Result<Origin, PriorityError> {
    let (context, condition) = compiled(plan, expression)?;
    Ok(Basis::read_by(&context, &condition).origin)
}

/// The ids of the plan items of `plan` a grant may name.
///
/// They are the items whose priority, their own or their task definition's
/// in `task_definitions`, is a patient-derived expression (the governance
/// profile, "Grants on plans").
#[must_use]
pub fn grantable<'a>(plan: &'a WorkPlan, task_definitions: &[TaskDefinition]) -> BTreeSet<&'a str> {
    let mut grantable = BTreeSet::new();
    ferrotask_tp::derived::each_item(plan, &mut |item| {
        if expression(item, task_definitions)
            .is_some_and(|expression| origin(plan, expression).is_ok_and(|o| o == Origin::Patient))
        {
            grantable.insert(crate::phase::item_id(item));
        }
    });
    grantable
}

/// `expression` compiled over the context of `plan`, refused when it names
/// a library expression or gives another type than `Terminology_code`.
fn compiled(
    plan: &WorkPlan,
    expression: &ContextExpression,
) -> Result<(PlanContext, Condition), PriorityError> {
    if expression.library_ref.is_some() {
        return Err(OutcomeError::Library.into());
    }
    let source = expression
        .expression
        .as_deref()
        .ok_or(OutcomeError::NoExpression)?;
    let context = PlanContext::of(plan).map_err(OutcomeError::Context)?;
    let condition = Condition::compile(source, &context).map_err(OutcomeError::Expression)?;
    if *condition.ty() != ElType::TerminologyCode {
        return Err(PriorityError::NotACode {
            found: condition.ty().clone(),
        });
    }
    Ok((context, condition))
}

/// Whether a value of a priority expression reads `variable`.
///
/// # Errors
///
/// As [`evaluate`], for an expression that does not compile.
pub fn reads(
    plan: &WorkPlan,
    expression: &ContextExpression,
    variable: &str,
) -> Result<bool, PriorityError> {
    let source = expression
        .expression
        .as_deref()
        .ok_or(OutcomeError::NoExpression)?;
    let context = PlanContext::of(plan).map_err(OutcomeError::Context)?;
    let condition = Condition::compile(source, &context).map_err(OutcomeError::Expression)?;
    Ok(context
        .names()
        .any(|name| name.as_str() == variable && context.reads(&condition, name)))
}

/// What the engine does with a priority expression's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// Nothing: the task is pinned, the expression gives no code, or the
    /// task already holds it.
    Keep,
    /// The engine sets the code; `authorisation` names the authorisation
    /// a patient-derived value applies under.
    Apply {
        /// The code.
        code: TerminologyCode,
        /// The authorisation's identifier, for a patient-derived value.
        authorisation: Option<String>,
    },
    /// A person confirms the code as a `PROPOSAL` of kind `priority`.
    Propose(TerminologyCode),
}

/// Decides what `evaluated` does to `task`, given the authorisation of the
/// implementation that covers the task, if any.
#[must_use]
pub fn decide(
    task: &TaskExecution,
    evaluated: &Evaluated,
    authorisation: Option<&str>,
) -> Decision {
    // NOTE: PROC 2.0.0 draft, "Task priority": a pinned priority stays until a person clears the pin.
    if task.priority_pinned == Some(true) {
        return Decision::Keep;
    }
    // NOTE: PROC 2.0.0 draft, "When data is missing": an absent or unknown value gives no priority, so none is set.
    let Some(code) = evaluated.code.clone() else {
        return Decision::Keep;
    };
    if task.priority.as_deref() == Some(&code) {
        return Decision::Keep;
    }
    match (evaluated.basis.origin, authorisation) {
        (Origin::Workflow, _) => Decision::Apply {
            code,
            authorisation: None,
        },
        (Origin::Patient, Some(authorisation)) => Decision::Apply {
            code,
            authorisation: Some(authorisation.to_owned()),
        },
        (Origin::Patient, None) => Decision::Propose(code),
    }
}

/// Returns `task` with `priority` and `pinned`, and the `RECORD_EVENT` that
/// changes it under `header`.
///
/// # Errors
///
/// Returns [`EventRefusal::Unchanged`] when nothing changes.
pub fn set(
    header: Header,
    task: &TaskExecution,
    priority: Option<TerminologyCode>,
    pinned: bool,
) -> Result<(TaskExecution, Pending), EventRefusal> {
    let mut after = task.clone();
    after.priority = priority.map(Box::new);
    after.priority_pinned = pinned.then_some(true);
    let event = history::changed(header, task, &after)?;
    Ok((after, event))
}

/// The `TERMINOLOGY_CODE` an EL value names: a `Terminology_code` written
/// `[terminology::code]`, or `[terminology(version)::code]`. The EL form
/// holds no `uri`, so the code has none.
#[must_use]
pub fn code(value: &ElValue) -> Option<TerminologyCode> {
    let ElValue::TerminologyCode(text) = value else {
        return None;
    };
    let inner = text.strip_prefix('[')?.strip_suffix(']')?;
    let (terminology, code_string) = inner.split_once("::")?;
    let (terminology_id, terminology_version) = match terminology.split_once('(') {
        Some((id, version)) => (id, Some(version.strip_suffix(')')?.to_owned())),
        None => (terminology, None),
    };
    if terminology_id.is_empty() || code_string.is_empty() {
        return None;
    }
    Some(TerminologyCode {
        terminology_id: terminology_id.to_owned(),
        terminology_version,
        code_string: code_string.to_owned(),
        uri: None,
    })
}

#[cfg(test)]
mod tests {
    use openehr_lang::v1_1::el::value::ElValue;

    use super::code;

    #[test]
    fn a_code_reads_its_terminology_and_version() {
        let read = code(&ElValue::TerminologyCode("[openehr(1.0)::stat]".to_owned())).unwrap();
        assert_eq!(read.terminology_id, "openehr");
        assert_eq!(read.terminology_version.as_deref(), Some("1.0"));
        assert_eq!(read.code_string, "stat");
        assert!(code(&ElValue::TerminologyCode("[at0200]".to_owned())).is_none());
        assert!(code(&ElValue::String("[openehr::stat]".to_owned())).is_none());
    }
}
