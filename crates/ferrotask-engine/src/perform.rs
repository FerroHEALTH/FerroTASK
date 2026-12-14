// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task operation `transition` of the PROC 2.0.0 draft ("Service
//! model", "Task operations"): a performer's verb applied to one task
//! execution.
//!
//! The module is pure. [`work`] and [`work_of`] read what the never-list and the
//! performer's checks need from the task's plan item and its task
//! definition: who works it, whether it commits to an EHR
//! (`TASK.commits_to_ehr ()`), whether it is required and its
//! `start.override`. [`transition`] checks the verb against the table of
//! [`crate::lifecycle`] for a [`Cause::Performer`], the checks the table's
//! "caused by" column leaves to the caller (a `start_early` the override
//! allows, with its reason; a `cancel` only of a task that is not
//! required; a `release` by the owner or a party with the right to
//! reassign; a `mark_in_error` only with the right to correct records),
//! and `Inv_entries_need_commit`, and returns the task as it becomes with
//! its `TASK_TRANSITION_EVENT`, the entries recorded on both. The caller
//! places the entries in the task's patient's EHR first
//! ([`crate::patient::place`]) and writes the record and the event in one
//! transaction.

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::template_id::TemplateId;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::override_policy::OverridePolicy;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;

use crate::execution::Act;
use crate::history::{self, Attribution, EventRefusal, Header, Move, Pending};
use crate::lifecycle::{self, Cause, Commits, Item, Task, WorkedBy};
use crate::phase;

/// What a performer's checks read from a task's definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    /// The facts the never-list reads.
    pub task: Task,
    /// `PLAN_ITEM._required_`.
    pub required: bool,
    /// `start.override`, when the item has a `start`.
    pub start_override: Option<OverridePolicy>,
    /// The template the task's entries are built from: its `ENTRY_ACTION`'s,
    /// else its `capture` data set's, each from the task or its task
    /// definition.
    pub template: Option<TemplateId>,
}

/// Reads [`Work`] from the task's plan item and the task definition its
/// `definition_ref` names, if any; `None` for a group.
#[must_use]
pub fn work(item: &PlanItem, definition: Option<&TaskDefinition>) -> Option<Work> {
    let (required, capture, action, worked_by) = match item {
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => return None,
        PlanItem::PerformableTask(task) => (
            task.required,
            task.capture.as_ref(),
            task.action.as_ref(),
            WorkedBy::Person,
        ),
        PlanItem::SubPlanTask(task) => {
            (task.required, task.capture.as_ref(), None, WorkedBy::System)
        }
        PlanItem::DecisionTask(task) => {
            (task.required, task.capture.as_ref(), None, WorkedBy::System)
        }
        PlanItem::HandOffTask(task) => {
            (task.required, task.capture.as_ref(), None, WorkedBy::System)
        }
        PlanItem::ExternalRequestTask(task) => {
            (task.required, task.capture.as_ref(), None, WorkedBy::System)
        }
        PlanItem::SystemRequestTask(task) => {
            (task.required, task.capture.as_ref(), None, WorkedBy::System)
        }
    };
    let action = action.or_else(|| definition.and_then(|definition| definition.action.as_ref()));
    let capture = capture.or_else(|| definition.and_then(|definition| definition.capture.as_ref()));
    // NOTE: PROC 2.0.0 draft, TASK.commits_to_ehr (): an ENTRY_ACTION or a capture data set.
    let entry_template = action.map(|action| action.template_id.clone());
    let template = entry_template.or_else(|| capture.map(|capture| capture.template_id.clone()));
    let commits = if template.is_some() {
        Commits::ToEhr
    } else {
        Commits::NotToEhr
    };
    Some(Work {
        task: Task { worked_by, commits },
        // NOTE: PROC 2.0.0 draft, PLAN_ITEM.required and START_SPEC.override: absent is True and prohibited.
        required: required.unwrap_or(true),
        start_override: phase::start_of(item).map(|start| {
            start
                .r#override
                .clone()
                .unwrap_or(OverridePolicy::Prohibited)
        }),
        template,
    })
}

/// Reads [`Work`] for the task item `item_id` of `definition`, refined by
/// the one of `task_definitions` its `definition_ref` names; `None` for an
/// id the definition does not hold or a group.
#[must_use]
pub fn work_of(
    definition: &WorkPlan,
    task_definitions: &[TaskDefinition],
    item_id: &str,
) -> Option<Work> {
    let item = phase::plan_item(definition, item_id)?;
    work(item, refined(item, task_definitions))
}

/// The task definition among `task_definitions` that `item` refines
/// through its `definition_ref`, if any.
#[must_use]
pub fn refined<'a>(
    item: &PlanItem,
    task_definitions: &'a [TaskDefinition],
) -> Option<&'a TaskDefinition> {
    definition_ref(item).and_then(|reference| {
        task_definitions
            .iter()
            .find(|definition| definition.definition_id == *reference)
    })
}

/// The `definition_ref` of a task item; `None` for a group or a task that
/// refines no task definition.
#[must_use]
pub fn definition_ref(item: &PlanItem) -> Option<&DefinitionId> {
    match item {
        PlanItem::PerformableTask(task) => task.definition_ref.as_ref(),
        PlanItem::SubPlanTask(task) => task.definition_ref.as_ref(),
        PlanItem::DecisionTask(task) => task.definition_ref.as_ref(),
        PlanItem::HandOffTask(task) => task.definition_ref.as_ref(),
        PlanItem::ExternalRequestTask(task) => task.definition_ref.as_ref(),
        PlanItem::SystemRequestTask(task) => task.definition_ref.as_ref(),
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => None,
    }
}

/// The rights a caller holds on the task, which the server reads from its
/// roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rights {
    /// The right to reassign the task.
    pub reassign: bool,
    /// The right to correct records.
    pub correct_records: bool,
}

/// One `transition` of a task execution by its caller.
#[derive(Debug, Clone)]
pub struct Transition<'a> {
    /// The task execution as stored.
    pub task: &'a TaskExecution,
    /// What its definition says.
    pub work: &'a Work,
    /// The verb.
    pub verb: &'a TaskTransition,
    /// The entries committed with the move, each placed in the task's
    /// patient's EHR.
    pub entries: Vec<LocatableRef>,
    /// The caller's rights on the task.
    pub rights: Rights,
    /// Who calls, when and with what coded reason.
    pub act: Act<'a>,
    /// The caller's comment, which holds no clinical value and no person's
    /// name ("History model", rule 4).
    pub comment: Option<String>,
    /// The act's instant in the deployment's zone.
    pub now: &'a ZonedDateTime,
}

/// A `transition` the draft refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum TransitionRefusal {
    /// The table refuses the verb in the task's state for a performer, or
    /// the event's attribution.
    #[error(transparent)]
    Move(#[from] EventRefusal),
    /// `start_early` on an item whose `start.override` is `prohibited`, or
    /// that has no `start` to override.
    #[error("the item's start does not allow start_early")]
    NoOverride,
    /// `start_early`, or a `with_reason` override, without a coded reason.
    #[error("the move is recorded with a coded reason, and none was given")]
    NoReason,
    /// A performer cancels a required task, which takes `abandon` instead.
    #[error("a required task is abandoned, never cancelled by a performer")]
    Required,
    /// `release` by a caller who is neither the owner nor entitled to
    /// reassign the task.
    #[error("only the task's owner or a party with the right to reassign releases it")]
    NotOwner,
    /// `mark_in_error` without the right to correct records.
    #[error("marking in error needs the right to correct records")]
    NotCorrector,
    /// Entries on a task that does not commit to an EHR
    /// (`Inv_entries_need_commit`).
    #[error("a task that does not commit to an EHR records no entries")]
    EntriesNeedCommit,
}

/// The task execution after a `transition`, with its event.
#[derive(Debug, Clone, PartialEq)]
pub struct Transitioned {
    /// The task as it becomes.
    pub task: TaskExecution,
    /// Its `TASK_TRANSITION_EVENT`.
    pub event: Pending,
}

/// Applies a caller's `transition` to a task execution (PROC 2.0.0 draft,
/// "Task operations", `transition`; "Task lifecycle", Transitions).
///
/// The task takes the state the table gives, `available_time` when it
/// becomes `available` by `start_early`, `start_time` when it first
/// becomes `underway`, `end_time` when it ends, and loses its owner on
/// `release`; the entries join `entries` and the event's `entries`.
///
/// # Errors
///
/// Returns the [`TransitionRefusal`] of the first check that fails.
pub fn transition(request: &Transition<'_>) -> Result<Transitioned, TransitionRefusal> {
    let task = request.task;
    let verb = request.verb;
    if !request.entries.is_empty() && request.work.task.commits == Commits::NotToEhr {
        return Err(TransitionRefusal::EntriesNeedCommit);
    }
    match verb {
        TaskTransition::StartEarly => {
            match request.work.start_override {
                Some(OverridePolicy::WithReason | OverridePolicy::Allowed) => {}
                _ => return Err(TransitionRefusal::NoOverride),
            }
            // NOTE: PROC 2.0.0 draft, "Transitions": start_early is "recorded with a reason".
            if request.act.reason.is_none() {
                return Err(TransitionRefusal::NoReason);
            }
        }
        TaskTransition::Cancel if request.work.required => {
            return Err(TransitionRefusal::Required);
        }
        TaskTransition::Release => {
            let owner = task.owner.as_deref() == Some(&request.act.caller.actor);
            if !owner && !request.rights.reassign {
                return Err(TransitionRefusal::NotOwner);
            }
        }
        TaskTransition::MarkInError if !request.rights.correct_records => {
            return Err(TransitionRefusal::NotCorrector);
        }
        _ => {}
    }
    let attribution = Attribution::new(
        request.act.caller.source.event_source(),
        Some(request.act.caller.actor.clone()),
    )?;
    let mut header = Header::new(request.now, attribution);
    if let Some(reason) = request.act.reason {
        header = header.with_reason(reason.clone());
    }
    if let Some(comment) = &request.comment {
        header = header.with_caller_comment(comment.clone());
    }
    let time = header.time().clone();
    let step = history::transition(
        &Move {
            item: Item::Task(request.work.task),
            from: &task.state,
            verb,
            cause: &Cause::Performer,
        },
        &header,
        None,
    )?;
    let to = step.to().clone();
    let mut moved = task.clone();
    if *verb == TaskTransition::StartEarly {
        moved.available_time = Some(Box::new(time.clone()));
    }
    if to == TaskState::Underway && moved.start_time.is_none() {
        moved.start_time = Some(Box::new(time.clone()));
    }
    if *verb == TaskTransition::Release {
        moved.owner = None;
    }
    if lifecycle::outcome(&to)?.is_terminal() && moved.end_time.is_none() {
        moved.end_time = Some(Box::new(time));
    }
    if !request.entries.is_empty() {
        moved
            .entries
            .get_or_insert_with(Vec::new)
            .extend(request.entries.iter().cloned());
    }
    moved.state = to;
    let event = step.event(header, task, &moved)?;
    Ok(Transitioned { task: moved, event })
}

impl From<lifecycle::Refusal> for TransitionRefusal {
    fn from(refusal: lifecycle::Refusal) -> Self {
        Self::Move(EventRefusal::Move(refusal))
    }
}
