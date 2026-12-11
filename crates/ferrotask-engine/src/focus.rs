// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The focus of an item execution and its patient's EHR, resolved when the
//! execution is created (PROC 2.0.0 draft, "Group subjects", item "Patient
//! focus", and `ITEM_EXECUTION.focus` and `ehr_id`).
//!
//! [`evaluate`] evaluates a task's `TASK._focus_` over the plan context and
//! the values the execution holds. [`resolve`] asks the CDR for the EHR of
//! a focus that names a person, and [`apply`] writes the [`Resolution`]
//! into the item execution and its `ITEM_EXECUTION_CREATED_EVENT`: the
//! focus, and the patient's `ehr_id` when the focus names one. A focus on a
//! person whose EHR the CDR does not resolve fails the execution: it is
//! created in `planned` and moved to `failed` with the coded reason
//! `focus_unresolved`. [`reached`] does all three for every task execution
//! a reach created.

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::lexical::IdError;
use openehr_base::v1_3::base_types::identification::object_id::ObjectId;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_lang::v1_1::el::value::ElValue;
use openehr_proc::draft::proc_2_0::definition::context_expression::{
    ContextExpression, ContextExpressionData,
};
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::cdr::{CdrPort, Subject};
use crate::condition::compile::{Condition, ConditionError};
use crate::condition::context::{ContextError, Origin, PlanContext};
use crate::condition::values::{ContextValues, ValueError};
use crate::expression::types::{TypeNameError, parse_type};
use crate::history::{self, Attribution, EventRefusal, Header, ItemExecution, Move};
use crate::lifecycle::{Cause, Commits, EngineMove, Item, Task, WorkedBy};
use crate::phase::{Reached, Supplied, plan_item};

/// The RM class a `PARTY_REF` names for a person.
const PERSON: &str = "PERSON";

/// The coded reason of an execution whose patient's EHR is not resolved.
pub const UNRESOLVED: &str = "focus_unresolved";

/// A focus that cannot be evaluated or applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FocusError {
    /// A context variable's type is no BMM type name.
    #[error("context variable {name} has no type the engine reads")]
    Type {
        /// The variable.
        name: String,
        /// The type name's fault.
        #[source]
        source: TypeNameError,
    },
    /// The plan context cannot be built.
    #[error("the plan context cannot be built")]
    Context(#[source] ContextError),
    /// The focus names a library expression, which its module evaluates.
    #[error("the focus is a library expression, which its decision module evaluates")]
    Library,
    /// The focus expression does not compile.
    #[error("the focus expression does not compile")]
    Expression(#[source] ConditionError),
    /// A value of the expression's variables cannot be held.
    #[error("a value the focus reads cannot be held")]
    Value(#[source] ValueError),
    /// The focus expression does not evaluate.
    #[error("the focus expression does not evaluate")]
    Evaluation(#[source] openehr_lang::v1_1::el::value::ElEvalError),
    /// The focus is no model object.
    #[error("the focus is no OBJECT_REF")]
    NotAReference,
    /// The focus does not read as an `OBJECT_REF`.
    #[error("the focus does not read as an OBJECT_REF")]
    Reference(#[source] serde_json::Error),
    /// The CDR names the patient's EHR by an id that is no `HIER_OBJECT_ID`.
    #[error("the CDR's EHR id of the focus is no HIER_OBJECT_ID")]
    EhrId(#[source] IdError),
    /// The failure of an execution whose EHR is unresolved is refused.
    #[error(transparent)]
    Event(#[from] EventRefusal),
    /// No reached execution has the uid.
    #[error("no reached task execution {}", .0.value())]
    NotReached(HierObjectId),
}

/// What an item execution's focus resolved to.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// The item has no focus.
    None,
    /// A focus that names no person: a specimen, a device, any object.
    Object(ObjectRef),
    /// A person's focus, with their EHR.
    Patient {
        /// The focus.
        focus: ObjectRef,
        /// The patient's EHR.
        ehr: HierObjectId,
    },
    /// A person's focus whose EHR the CDR does not resolve.
    Unresolved(ObjectRef),
}

/// Evaluates `focus`, a task's `TASK._focus_`, over the context of `plan`
/// with the parameter values `values`; `None` when the value is absent or
/// unknown.
///
/// # Errors
///
/// Returns a [`FocusError`] for a context the engine cannot build, a
/// library expression, an expression that does not compile or evaluate, a
/// value it cannot hold, and a value that is no `OBJECT_REF`.
pub fn evaluate(
    plan: &WorkPlan,
    focus: &ContextExpression,
    values: &[Supplied],
) -> Result<Option<ObjectRef>, FocusError> {
    value(plan, focus, values)?
        .as_ref()
        .map(reference)
        .transpose()
}

/// Returns the `OBJECT_REF` a model object `value` holds.
///
/// # Errors
///
/// Returns [`FocusError::NotAReference`] for a value that is no model
/// object and [`FocusError::Reference`] for one that is no `OBJECT_REF`.
pub fn reference(value: &ElValue) -> Result<ObjectRef, FocusError> {
    let json = ContextValues::object_json(value).ok_or(FocusError::NotAReference)?;
    serde_json::from_value(json.clone()).map_err(FocusError::Reference)
}

/// Evaluates the inline context expression `expression` over the context
/// of `plan` with the parameter values `values`; `None` when the value is
/// absent or unknown.
///
/// # Errors
///
/// Returns a [`FocusError`] for a context the engine cannot build, a
/// library expression, an expression that does not compile or evaluate,
/// and a value it cannot hold.
pub fn value(
    plan: &WorkPlan,
    expression: &ContextExpression,
    values: &[Supplied],
) -> Result<Option<ElValue>, FocusError> {
    let ContextExpression::ContextExpression(ContextExpressionData {
        expression: Some(source),
        library_ref: None,
        ..
    }) = expression
    else {
        return Err(FocusError::Library);
    };
    let context = context(plan)?;
    let condition = Condition::compile(source, &context).map_err(FocusError::Expression)?;
    let mut bound = ContextValues::new(&context);
    for supplied in values {
        bound
            .set_json(&supplied.name, &supplied.value)
            .map_err(FocusError::Value)?;
    }
    condition.evaluate(&bound).map_err(FocusError::Evaluation)
}

/// The plan context of `plan`'s context variables.
pub(crate) fn context(plan: &WorkPlan) -> Result<PlanContext, FocusError> {
    let mut builder = PlanContext::builder();
    for variable in plan.context.iter().flatten() {
        let (name, ty, patient) = match variable {
            ContextVariable::ConstantVariable(v) => (&v.name, &v.r#type, v.patient_derived),
            ContextVariable::ExternalVariable(v) => (&v.name, &v.r#type, v.patient_derived),
            ContextVariable::LocalVariable(v) => (&v.name, &v.r#type, v.patient_derived),
            ContextVariable::ParameterVariable(v) => (&v.name, &v.r#type, v.patient_derived),
        };
        let ty = parse_type(ty).map_err(|source| FocusError::Type {
            name: name.clone(),
            source,
        })?;
        let origin = if patient {
            Origin::Patient
        } else {
            Origin::Workflow
        };
        builder
            .variable(name, ty, origin)
            .map_err(FocusError::Context)?;
    }
    builder.build().map_err(FocusError::Context)
}

/// Resolves `focus`: a `PARTY_REF` to a person through the CDR's EHR of
/// that subject, any other reference as an object.
///
/// # Errors
///
/// Returns [`ReachedError::Cdr`] for a call that reached no answer and
/// [`FocusError::EhrId`] for an EHR id that is no `HIER_OBJECT_ID`.
pub async fn resolve<C: CdrPort>(
    cdr: &C,
    focus: Option<ObjectRef>,
) -> Result<Resolution, ReachedError<C::Error>> {
    let Some(focus) = focus else {
        return Ok(Resolution::None);
    };
    let ObjectRef::PartyRef(party) = &focus else {
        return Ok(Resolution::Object(focus));
    };
    if party.r#type != PERSON {
        return Ok(Resolution::Object(focus));
    }
    let subject = Subject::new(id_value(&party.id), party.namespace.clone());
    Ok(
        match cdr.ehr_of(&subject).await.map_err(ReachedError::Cdr)? {
            Some(ehr) => Resolution::Patient {
                focus,
                ehr: HierObjectId::new(ehr.as_str())
                    .map_err(|error| ReachedError::Focus(FocusError::EhrId(error)))?,
            },
            None => Resolution::Unresolved(focus),
        },
    )
}

fn id_value(id: &ObjectId) -> String {
    match id {
        ObjectId::ArchetypeId(id) => id.value.clone(),
        ObjectId::GenericId(id) => id.value.clone(),
        ObjectId::HierObjectId(id) => id.value().to_owned(),
        ObjectId::ObjectVersionId(id) => id.value().to_owned(),
        ObjectId::TemplateId(id) => id.value.clone(),
        ObjectId::TerminologyId(id) => id.value.clone(),
    }
}

/// Writes `resolution` into the reached task execution `uid` and its
/// creation event.
///
/// An unresolved patient's EHR moves the task from `planned` to `failed`
/// with the coded reason [`UNRESOLVED`], appending its event.
///
/// # Errors
///
/// Returns [`FocusError::NotReached`] for a uid `reached` does not hold
/// and [`FocusError::Event`] for a move the history model refuses.
///
/// A group execution, an instance of a repeat with `instance_is_focus`,
/// takes the focus the same way; one whose patient's EHR is unresolved
/// takes the state `failed` with the same reason.
pub fn apply(
    reached: &mut Reached,
    uid: &HierObjectId,
    resolution: Resolution,
    now: &ZonedDateTime,
) -> Result<(), FocusError> {
    let (focus, ehr, unresolved) = match resolution {
        Resolution::None => return Ok(()),
        Resolution::Object(focus) => (focus, None, false),
        Resolution::Patient { focus, ehr } => (focus, Some(ehr), false),
        Resolution::Unresolved(focus) => (focus, None, true),
    };
    for event in &mut reached.events {
        if let ExecutionEvent::TaskTransitionEvent(transition) = event
            && let TaskTransitionEvent::ItemExecutionCreatedEvent(created) = transition.as_mut()
            && &created.item_execution == uid
        {
            created.focus = Some(Box::new(focus.clone()));
            created.ehr_id.clone_from(&ehr);
        }
    }
    if let Some(group) = reached.groups.iter_mut().find(|group| &group.uid == uid) {
        group.focus = Some(Box::new(focus));
        group.ehr_id = ehr;
        if unresolved {
            let event = fail_group(group, reason(UNRESOLVED, UNRESOLVED), now)?;
            reached.events.push(event);
        }
        return Ok(());
    }
    let task = reached
        .tasks
        .iter_mut()
        .find(|task| &task.uid == uid)
        .ok_or_else(|| FocusError::NotReached(uid.clone()))?;
    task.focus = Some(Box::new(focus));
    task.ehr_id = ehr;
    if unresolved {
        let event = fail(
            task,
            &EngineMove::FocusUnresolved,
            reason(UNRESOLVED, UNRESOLVED),
            now,
        )?;
        reached.events.push(event);
    }
    Ok(())
}

/// Copies the focus and `ehr_id` of each execution `reached` holds into its
/// `ITEM_EXECUTION_CREATED_EVENT` among `events`, for creation events a
/// caller keeps apart from `reached`, as [`crate::phase::Activated`] does.
pub fn stamp(events: &mut [ExecutionEvent], reached: &Reached) {
    for event in events {
        let ExecutionEvent::TaskTransitionEvent(transition) = event else {
            continue;
        };
        let TaskTransitionEvent::ItemExecutionCreatedEvent(created) = transition.as_mut() else {
            continue;
        };
        let found = reached
            .tasks
            .iter()
            .find(|task| task.uid == created.item_execution)
            .map(|task| (&task.focus, &task.ehr_id))
            .or_else(|| {
                reached
                    .groups
                    .iter()
                    .find(|group| group.uid == created.item_execution)
                    .map(|group| (&group.focus, &group.ehr_id))
            });
        if let Some((focus, ehr)) = found {
            created.focus.clone_from(focus);
            created.ehr_id.clone_from(ehr);
        }
    }
}

/// Gives the group execution `group`, just created, the state `failed`
/// with `reason`, as its aggregate state change.
pub(crate) fn fail_group(
    group: &mut GroupExecution,
    reason: DvCodedText,
    now: &ZonedDateTime,
) -> Result<ExecutionEvent, FocusError> {
    let header = Header::new(now, Attribution::system()).with_reason(reason);
    let event = history::aggregate(
        &ItemExecution {
            uid: group.uid.clone(),
            item_id: group.item_id.clone(),
            execution_number: group.execution_number,
        },
        &group.state,
        &TaskState::Failed,
        header.clone(),
    )?;
    group.state = TaskState::Failed;
    group.end_time = Some(Box::new(header.time().clone()));
    Ok(event.at(0))
}

/// Moves `task`, just created, from `planned` to `failed` for `cause` with
/// `reason`.
pub(crate) fn fail(
    task: &mut TaskExecution,
    cause: &EngineMove,
    reason: DvCodedText,
    now: &ZonedDateTime,
) -> Result<ExecutionEvent, FocusError> {
    // NOTE: PROC 2.0.0 draft, "Group subjects" and REPEAT_SPEC: an execution whose creation fails
    // is created in planned and moved to failed with a coded reason.
    let header = Header::new(now, Attribution::system()).with_reason(reason);
    let (to, event) = history::transition(
        &ItemExecution {
            uid: task.uid.clone(),
            item_id: task.item_id.clone(),
            execution_number: task.execution_number,
        },
        &Move {
            item: Item::Task(Task {
                worked_by: WorkedBy::System,
                commits: Commits::NotToEhr,
            }),
            from: &task.state,
            verb: &TaskTransition::Fail,
            cause: &Cause::Engine(cause.clone()),
        },
        header.clone(),
        Vec::new(),
        None,
    )?;
    task.state = to;
    task.end_time = Some(Box::new(header.time().clone()));
    Ok(event.at(0))
}

/// The coded reason `code` of the draft, with the text `value`.
pub(crate) fn reason(code: &str, value: &str) -> DvCodedText {
    // NOTE: PROC 2.0.0 draft, "Group subjects" and REPEAT_SPEC: the draft names its codes and no terminology id for them (FerroTASK's own).
    DvCodedText {
        value: value.to_owned(),
        hyperlink: None,
        formatting: None,
        mappings: None,
        language: None,
        encoding: None,
        defining_code: CodePhrase {
            terminology_id: TerminologyId::new("openehr_proc", ""),
            code_string: code.to_owned(),
            preferred_term: None,
        },
    }
}

/// Evaluates, resolves and applies the focus of every task execution in
/// `reached` whose task in `plan` has one, with the parameter values
/// `values`.
///
/// # Errors
///
/// Returns [`ReachedError::Focus`] for a focus that cannot be evaluated or
/// applied and [`ReachedError::Cdr`] for a CDR call that reached no answer.
pub async fn reached<C: CdrPort>(
    cdr: &C,
    plan: &WorkPlan,
    values: &[Supplied],
    reached: &mut Reached,
    now: &ZonedDateTime,
) -> Result<(), ReachedError<C::Error>> {
    let tasks: Vec<(HierObjectId, String)> = reached
        .tasks
        .iter()
        .filter(|task| task.state == TaskState::Planned)
        .map(|task| (task.uid.clone(), task.item_id.clone()))
        .collect();
    for (uid, item_id) in tasks {
        let Some(focus) = task_focus(plan, &item_id) else {
            continue;
        };
        let value = evaluate(plan, focus, values).map_err(ReachedError::Focus)?;
        let resolution = resolve(cdr, value).await?;
        apply(reached, &uid, resolution, now).map_err(ReachedError::Focus)?;
    }
    Ok(())
}

/// A focus resolution over a reach that did not complete.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReachedError<E: std::error::Error + 'static> {
    /// A focus that cannot be evaluated or applied.
    #[error(transparent)]
    Focus(FocusError),
    /// The CDR call reached no answer.
    #[error("the CDR did not answer the focus's EHR")]
    Cdr(#[source] E),
}

/// The `focus` of the task `item_id` of `plan`.
fn task_focus<'a>(plan: &'a WorkPlan, item_id: &str) -> Option<&'a ContextExpression> {
    let focus = match plan_item(plan, item_id)? {
        PlanItem::DecisionTask(task) => &task.focus,
        PlanItem::ExternalRequestTask(task) => &task.focus,
        PlanItem::HandOffTask(task) => &task.focus,
        PlanItem::PerformableTask(task) => &task.focus,
        PlanItem::SubPlanTask(task) => &task.focus,
        PlanItem::SystemRequestTask(task) => &task.focus,
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => return None,
    };
    focus.as_deref()
}
