// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The three phases of a PROC 2.0.0 work plan execution: creation,
//! activation and termination.
//!
//! [`create`] is `create_execution` for one subject, [`update`] is
//! `update_execution` before activation, [`activate`] is `activate`, and [`terminate`] reads whether the execution has ended by
//! the aggregate of its top-level plans (PROC 2.0.0 draft, "Phases",
//! "Aggregate state", "Execution operations"). [`reach`] creates the item
//! executions of an item execution reaches, and nothing beyond it: a group
//! that starts reaches its first members, a sequential group only its
//! first, a choice group none until a branch is chosen, and a repeated
//! item only its first iteration. Each function is pure and returns the
//! records it creates or changes with their history events in order, as
//! [`crate::execution`] does.

use std::collections::BTreeSet;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_lang::v1_1::el::value::ElValue;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::parameter_variable::ParameterVariable;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::task_plan::TaskPlan;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::context_event::ContextEvent;
use openehr_proc::draft::proc_2_0::history::context_event_kind::ContextEventKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::{
    ExecutionStatusEvent, ExecutionStatusEventData,
};
use openehr_proc::draft::proc_2_0::history::execution_updated_event::ExecutionUpdatedEvent;
use openehr_proc::draft::proc_2_0::history::item_execution_created_event::ItemExecutionCreatedEvent;
use openehr_proc::draft::proc_2_0::history::task_plan_execution_created_event::TaskPlanExecutionCreatedEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_proc::draft::proc_2_0::history::work_plan_execution_created_event::WorkPlanExecutionCreatedEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::arm::Timeline;
use crate::execution::{Act, Loaded};
use crate::focus::{self, FocusError};
use crate::halt::{Halted, Halts};
use crate::lifecycle::START;
use crate::perform;

/// One parameter value a caller supplies, with the type it names.
#[derive(Debug, Clone, PartialEq)]
pub struct Supplied {
    /// The parameter's `name`.
    pub name: String,
    /// The type of the value, as `CONTEXT_VARIABLE.type` spells it.
    pub r#type: String,
    /// The value, held as a `CONTEXT_VALUE` and never in the history.
    #[expect(
        clippy::disallowed_types,
        reason = "the request's parameter value, kept as the JSON value the generated CONTEXT_VALUE.value holds"
    )]
    pub value: serde_json::Value,
}

/// A `create_execution` for one subject.
#[derive(Debug, Clone, PartialEq)]
pub struct Create<'a> {
    /// The work plan definition.
    pub definition: &'a WorkPlan,
    /// The content hash of the definition version, lower-case hexadecimal,
    /// that a halt names.
    pub content_hash: &'a str,
    /// Whether the definition is loaded and usable.
    pub loaded: Loaded,
    /// The definition versions it resolved: its `dependencies ()`.
    pub manifest: Option<Vec<DefinitionId>>,
    /// The decision module versions it resolved.
    pub modules: Option<Vec<ModuleId>>,
    /// The subject's kind as the request names it.
    pub subject_kind: &'a SubjectKind,
    /// The subject, an identifier only.
    pub subject: &'a PartyProxy,
    /// The subject's EHR, resolved for an individual subject.
    pub ehr_id: Option<HierObjectId>,
    /// The IANA time zone, the request's or the deployment's default,
    /// checked by the caller.
    pub time_zone: &'a str,
    /// The encounter.
    pub encounter: Option<ObjectRef>,
    /// The authorising entries.
    pub based_on: Option<Vec<LocatableRef>>,
    /// The hand-off that starts it.
    pub part_of: Option<ObjectRef>,
    /// The parameter values supplied.
    pub parameters: &'a [Supplied],
    /// The execution's `uid`.
    pub uid: HierObjectId,
    /// Its first history segment.
    pub history_head: HierObjectId,
    /// Who creates it, when and why.
    pub act: Act<'a>,
}

/// A creation the operation refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum CreateError {
    /// The definition is halted.
    #[error("the definition is halted: {0}")]
    Halted(#[from] Halted),
    /// The definition is not loaded.
    #[error("the definition is not loaded")]
    NotLoaded,
    /// The definition is not in `published` or `release_candidate`.
    #[error("the definition is not published or a release candidate")]
    NotUsable,
    /// The subject's kind is not the definition's `subject_kind`.
    #[error("the subject is of kind {}, the definition's {}", .given.as_str(), .expected.as_str())]
    SubjectKind {
        /// The kind given.
        given: SubjectKind,
        /// The definition's kind.
        expected: SubjectKind,
    },
    /// An individual subject has no EHR, or a group subject names one
    /// (`Inv_ehr_for_individual`).
    #[error("the subject's EHR does not fit its kind")]
    Ehr,
    /// A supplied parameter is not one the definition declares.
    #[error("{0:?} is not a parameter of the definition")]
    Unknown(String),
    /// A parameter is supplied twice.
    #[error("parameter {0:?} is supplied twice")]
    Twice(String),
    /// A supplied value is not of the parameter's type.
    #[error("parameter {name:?} takes {expected}, not {found}")]
    IllTyped {
        /// The parameter.
        name: String,
        /// Its declared type.
        expected: String,
        /// The type supplied.
        found: String,
    },
    /// A mandatory parameter has no value.
    #[error("mandatory parameter {0:?} has no value")]
    Missing(String),
}

/// A new execution, its first event, and the context values it starts with.
#[derive(Debug, Clone, PartialEq)]
pub struct Created {
    /// The execution, in `planned`.
    pub execution: WorkPlanExecution,
    /// Its first event, then one `CONTEXT_EVENT` of kind `set` per supplied
    /// parameter.
    pub events: Vec<ExecutionEvent>,
    /// The supplied parameter values, each a `CONTEXT_VALUE` to store.
    pub values: Vec<Supplied>,
    /// The optional parameters with no value supplied whose `default` the
    /// caller evaluates.
    pub defaults: Vec<String>,
}

/// Creates a work plan execution in `planned` for one subject, unless
/// `halts` halt its definition.
///
/// Nothing of the definition is copied: the execution names its
/// definition, manifest and modules by identifier (rule E1).
///
/// # Errors
///
/// Returns a [`CreateError`] for a halted, unloaded or unusable definition,
/// a subject of the wrong kind or EHR, and a parameter that is unknown,
/// supplied twice, ill-typed or missing.
pub fn create(create: &Create<'_>, halts: &Halts) -> Result<Created, CreateError> {
    halts.admit(create.content_hash)?;
    match create.loaded {
        Loaded::Usable => {}
        Loaded::NotUsable => return Err(CreateError::NotUsable),
        Loaded::No => return Err(CreateError::NotLoaded),
    }
    let plan = create.definition;
    if *create.subject_kind != plan.subject_kind {
        return Err(CreateError::SubjectKind {
            given: create.subject_kind.clone(),
            expected: plan.subject_kind.clone(),
        });
    }
    if (plan.subject_kind == SubjectKind::Individual) != create.ehr_id.is_some() {
        return Err(CreateError::Ehr);
    }
    let defaults = parameters(plan, create.parameters)?;
    let execution = WorkPlanExecution {
        uid: create.uid.clone(),
        definition: plan.definition_id.clone(),
        manifest: create.manifest.clone(),
        modules: create.modules.clone(),
        subject_kind: plan.subject_kind.clone(),
        subject: Box::new(create.subject.clone()),
        ehr_id: create.ehr_id.clone(),
        time_zone: create.time_zone.to_owned(),
        encounter: create.encounter.clone().map(Box::new),
        based_on: create.based_on.clone(),
        part_of: create.part_of.clone().map(Box::new),
        replaces: None,
        replaced_by: None,
        status: ExecutionStatus::Planned,
        created_time: create.act.at.clone(),
        activation_time: None,
        timeline_origin: None,
        termination_time: None,
        history_head: create.history_head.clone(),
    };
    let header = create.act.header();
    let mut events = vec![ExecutionEvent::ExecutionStatusEvent(Box::new(
        ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(Box::new(
            WorkPlanExecutionCreatedEvent {
                sequence: 0,
                time: header.time,
                source: header.source,
                actor: header.actor,
                reason: header.reason,
                comment: None,
                target: execution.uid.clone(),
                from_status: None,
                to_status: execution.status.clone(),
                related_execution: None,
                definition: execution.definition.clone(),
                manifest: execution.manifest.clone(),
                modules: execution.modules.clone(),
                subject_kind: execution.subject_kind.clone(),
                subject: execution.subject.clone(),
                ehr_id: execution.ehr_id.clone(),
                time_zone: execution.time_zone.clone(),
                encounter: execution.encounter.clone(),
                based_on: execution.based_on.clone(),
                part_of: execution.part_of.clone(),
                replaces: None,
            },
        )),
    ))];
    for supplied in create.parameters {
        let header = create.act.header();
        events.push(ExecutionEvent::ContextEvent(ContextEvent {
            sequence: 0,
            time: header.time,
            source: header.source,
            actor: header.actor,
            reason: None,
            comment: None,
            variable: supplied.name.clone(),
            kind: ContextEventKind::Set,
            source_entry: None,
        }));
    }
    Ok(Created {
        execution,
        events,
        values: create.parameters.to_vec(),
        defaults,
    })
}

/// Checks `supplied` against the definition's parameters and returns the
/// optional ones left to their `default`.
fn parameters(plan: &WorkPlan, supplied: &[Supplied]) -> Result<Vec<String>, CreateError> {
    let declared = declared(plan);
    check_supplied(&declared, supplied)?;
    let mut defaults = Vec::new();
    for parameter in declared {
        if supplied.iter().any(|given| given.name == parameter.name) {
            continue;
        }
        if parameter.is_mandatory {
            return Err(CreateError::Missing(parameter.name.clone()));
        }
        if parameter.default.is_some() {
            defaults.push(parameter.name.clone());
        }
    }
    Ok(defaults)
}

/// The parameters a definition declares.
fn declared(plan: &WorkPlan) -> Vec<&ParameterVariable> {
    plan.context
        .iter()
        .flatten()
        .filter_map(|variable| match variable {
            ContextVariable::ParameterVariable(parameter) => Some(parameter),
            _ => None,
        })
        .collect()
}

/// Checks that each supplied value names a declared parameter once, with
/// its type.
fn check_supplied(
    declared: &[&ParameterVariable],
    supplied: &[Supplied],
) -> Result<(), CreateError> {
    for (index, given) in supplied.iter().enumerate() {
        if supplied
            .iter()
            .take(index)
            .any(|earlier| earlier.name == given.name)
        {
            return Err(CreateError::Twice(given.name.clone()));
        }
        let parameter = declared
            .iter()
            .find(|parameter| parameter.name == given.name)
            .ok_or_else(|| CreateError::Unknown(given.name.clone()))?;
        if parameter.r#type != given.r#type {
            return Err(CreateError::IllTyped {
                name: given.name.clone(),
                expected: parameter.r#type.clone(),
                found: given.r#type.clone(),
            });
        }
    }
    Ok(())
}

/// An `update_execution` of a `planned` execution: the parameters, and the
/// `based_on`, `encounter` and `timeline_origin` it sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Update<'a> {
    /// The execution.
    pub execution: &'a WorkPlanExecution,
    /// Its definition.
    pub definition: &'a WorkPlan,
    /// The parameter values it sets.
    pub parameters: &'a [Supplied],
    /// The new `based_on`.
    pub based_on: Option<Vec<LocatableRef>>,
    /// The new `encounter`.
    pub encounter: Option<ObjectRef>,
    /// The new `timeline_origin`.
    pub timeline_origin: Option<Iso8601DateTime>,
    /// Who updates it, when and why.
    pub act: Act<'a>,
}

/// An update the operation refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum UpdateError {
    /// The execution is not `planned`: after activation none of the four
    /// changes (rule E28).
    #[error("the execution is {}, not planned", .0.as_str())]
    NotPlanned(ExecutionStatus),
    /// A parameter value is unknown, supplied twice or ill-typed.
    #[error("a parameter is refused: {0}")]
    Parameter(#[source] CreateError),
    /// The update changes nothing.
    #[error("the update changes nothing")]
    Nothing,
}

/// An updated execution, its events and the values it sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Updated {
    /// The execution as it becomes.
    pub execution: WorkPlanExecution,
    /// One `CONTEXT_EVENT` of kind `set` per parameter, then one
    /// `EXECUTION_UPDATED_EVENT` with the other fields it changes.
    pub events: Vec<ExecutionEvent>,
    /// The parameter values, each a `CONTEXT_VALUE` to store.
    pub values: Vec<Supplied>,
}

/// Changes a `planned` execution's parameters, `based_on`, `encounter` and
/// `timeline_origin` ("Phases", Creation; rule E28).
///
/// Each parameter set is recorded as a `CONTEXT_EVENT` of kind `set`, never
/// its value, and the other fields in one `EXECUTION_UPDATED_EVENT` holding
/// each field changed. A `timeline_origin` set so is kept at activation.
///
/// # Errors
///
/// Returns [`UpdateError::NotPlanned`] for an execution that is not
/// `planned`, [`UpdateError::Parameter`] for a parameter value the
/// definition refuses, and [`UpdateError::Nothing`] for an update with no
/// change.
pub fn update(update: &Update<'_>) -> Result<Updated, UpdateError> {
    let old = update.execution;
    if old.status != ExecutionStatus::Planned {
        return Err(UpdateError::NotPlanned(old.status.clone()));
    }
    check_supplied(&declared(update.definition), update.parameters)
        .map_err(UpdateError::Parameter)?;
    let fields =
        update.based_on.is_some() || update.encounter.is_some() || update.timeline_origin.is_some();
    if update.parameters.is_empty() && !fields {
        return Err(UpdateError::Nothing);
    }
    let mut execution = old.clone();
    let mut events = Vec::new();
    for supplied in update.parameters {
        let header = update.act.header();
        events.push(ExecutionEvent::ContextEvent(ContextEvent {
            sequence: 0,
            time: header.time,
            source: header.source,
            actor: header.actor,
            reason: None,
            comment: None,
            variable: supplied.name.clone(),
            kind: ContextEventKind::Set,
            source_entry: None,
        }));
    }
    if fields {
        if let Some(based_on) = &update.based_on {
            execution.based_on = Some(based_on.clone());
        }
        if let Some(encounter) = &update.encounter {
            execution.encounter = Some(Box::new(encounter.clone()));
        }
        if let Some(origin) = &update.timeline_origin {
            execution.timeline_origin = Some(Box::new(origin.clone()));
        }
        let header = update.act.header();
        events.push(ExecutionEvent::ExecutionUpdatedEvent(
            ExecutionUpdatedEvent {
                sequence: 0,
                time: header.time,
                source: header.source,
                actor: header.actor,
                reason: header.reason,
                comment: None,
                target: execution.uid.clone(),
                based_on: update.based_on.clone(),
                encounter: update.encounter.clone().map(Box::new),
                timeline_origin: update.timeline_origin.clone().map(Box::new),
            },
        ));
    }
    Ok(Updated {
        execution,
        events,
        values: update.parameters.to_vec(),
    })
}

/// The item executions one reach creates, with their creation events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reached {
    /// The group executions, in the order reached.
    pub groups: Vec<GroupExecution>,
    /// The task executions, in the order reached.
    pub tasks: Vec<TaskExecution>,
    /// One `ITEM_EXECUTION_CREATED_EVENT` per execution, in the order
    /// reached.
    pub events: Vec<ExecutionEvent>,
    /// The parallel repeats reached, whose instances
    /// `crate::repeat::instances` creates once it has evaluated
    /// `instances`.
    pub parallel: Vec<Parallel>,
}

/// A parallel repeat that was reached and has no instance yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Parallel {
    /// The repeated item's id.
    pub item_id: String,
    /// The task plan execution.
    pub plan_execution: HierObjectId,
    /// The group execution that holds it; `None` for a plan's body.
    pub parent: Option<HierObjectId>,
}

/// Where a reached item sits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place<'a> {
    /// The task plan execution.
    pub plan_execution: &'a HierObjectId,
    /// The group execution that holds it; `None` for a plan's body.
    pub parent: Option<&'a HierObjectId>,
}

/// Creates the execution of `item`, reached at `place`, and of what that
/// reaches in turn ("Phases": "Task and group executions are created only
/// when execution reaches their item").
///
/// A task is created in `planned`. A group is created in `planned`; a task
/// group with no `start` starts at once and reaches its first member when
/// sequential and every member when parallel, and a group with a `start`
/// waits for it. A choice group reaches no branch until one is chosen. A
/// sequential repeat is reached as its first iteration only, and a
/// parallel repeat as a [`Parallel`] with no instance. A task takes its
/// `priority` from its item, else from the one of `task_definitions` the
/// item refines. `uid` mints each new execution's `uid`.
pub fn reach(
    item: &PlanItem,
    task_definitions: &[TaskDefinition],
    place: Place<'_>,
    act: &Act<'_>,
    uid: &mut dyn FnMut() -> HierObjectId,
) -> Reached {
    let mut reached = Reached::default();
    let reach = Reach {
        task_definitions,
        act,
    };
    reach_into(item, place, Reaching::Item, reach, uid, &mut reached);
    reached
}

/// Creates instance `instance` of the parallel repeat `item`, reached at
/// `place`, with that number as its `iteration` and `execution_number`,
/// and what it reaches in turn as [`reach`] does.
pub fn reach_instance(
    item: &PlanItem,
    task_definitions: &[TaskDefinition],
    place: Place<'_>,
    instance: i32,
    act: &Act<'_>,
    uid: &mut dyn FnMut() -> HierObjectId,
) -> Reached {
    let mut reached = Reached::default();
    let reach = Reach {
        task_definitions,
        act,
    };
    reach_into(
        item,
        place,
        Reaching::Instance(instance),
        reach,
        uid,
        &mut reached,
    );
    reached
}

/// Creates the parallel repeat `item`'s own execution, reached at `place`,
/// with no `iteration`, number 1 and nothing it would reach: the record
/// that carries the end of a repeat that creates no instance.
pub fn reach_repeat(
    item: &PlanItem,
    task_definitions: &[TaskDefinition],
    place: Place<'_>,
    act: &Act<'_>,
    uid: &mut dyn FnMut() -> HierObjectId,
) -> Reached {
    let mut reached = Reached::default();
    let reach = Reach {
        task_definitions,
        act,
    };
    reach_into(item, place, Reaching::Repeat, reach, uid, &mut reached);
    reached
}

/// What every item a reach creates shares: the task definitions its tasks
/// refine and the act that reaches them.
#[derive(Clone, Copy)]
struct Reach<'a> {
    task_definitions: &'a [TaskDefinition],
    act: &'a Act<'a>,
}

/// What a reach of an item creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reaching {
    /// The item as execution reaches it.
    Item,
    /// Instance n of a parallel repeat.
    Instance(i32),
    /// A parallel repeat's own execution, alone.
    Repeat,
}

fn reach_into(
    item: &PlanItem,
    place: Place<'_>,
    reaching: Reaching,
    reach: Reach<'_>,
    uid: &mut dyn FnMut() -> HierObjectId,
    reached: &mut Reached,
) {
    let (id, repeat, start) = head(item);
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC, Iterations: a parallel repeat evaluates `instances`
    // once, when the item is reached, and creates every instance then.
    if reaching == Reaching::Item && repeat.is_some_and(|repeat| repeat.parallel) {
        reached.parallel.push(Parallel {
            item_id: id.to_owned(),
            plan_execution: place.plan_execution.clone(),
            parent: place.parent.cloned(),
        });
        return;
    }
    let (iteration, number) = match reaching {
        Reaching::Item => (repeat.map(|_| 1), 1),
        Reaching::Instance(instance) => (Some(instance), instance),
        Reaching::Repeat => (None, 1),
    };
    let new = uid();
    let header = reach.act.header();
    let group = matches!(item, PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_));
    let created = ItemExecutionCreatedEvent {
        sequence: 0,
        time: header.time,
        source: header.source,
        actor: header.actor,
        reason: None,
        comment: None,
        item_execution: new.clone(),
        item_id: id.to_owned(),
        execution_number: number,
        transition: None,
        from_state: None,
        to_state: START,
        entries: None,
        proposal: None,
        plan_execution: place.plan_execution.clone(),
        is_group: group,
        iteration,
        parent: place.parent.cloned(),
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        priority: priority(item, reach.task_definitions),
        earliest_start: None,
        due_time: None,
    };
    let task = (!group).then(|| task_of(&created));
    reached
        .events
        .push(ExecutionEvent::TaskTransitionEvent(Box::new(
            TaskTransitionEvent::ItemExecutionCreatedEvent(Box::new(created)),
        )));
    if let Some(task) = task {
        reached.tasks.push(task);
        return;
    }
    reached.groups.push(GroupExecution {
        uid: new.clone(),
        plan_execution: place.plan_execution.clone(),
        item_id: id.to_owned(),
        execution_number: number,
        iteration,
        parent: place.parent.cloned(),
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        state: START,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        chosen_branch: None,
        added_items: None,
    });
    if let (PlanItem::TaskGroup(group), None, false) = (item, start, reaching == Reaching::Repeat) {
        start_group(group, place.plan_execution, &new, reach, uid, reached);
    }
}

/// The task execution in `START` that `created` creates.
fn task_of(created: &ItemExecutionCreatedEvent) -> TaskExecution {
    TaskExecution {
        uid: created.item_execution.clone(),
        plan_execution: created.plan_execution.clone(),
        item_id: created.item_id.clone(),
        execution_number: created.execution_number,
        iteration: created.iteration,
        parent: created.parent.clone(),
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        state: START,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        owner: None,
        business_status: None,
        priority: created.priority.clone(),
        correlation_id: None,
        entries: None,
        reported_entries: None,
        decision_result: None,
        started_execution: None,
    }
}

/// The `priority` a task execution of `item` starts with: the item's own,
/// else the one of the task definition among `task_definitions` it
/// refines; `None` for a group.
fn priority(item: &PlanItem, task_definitions: &[TaskDefinition]) -> Option<Box<DvCodedText>> {
    let own = match item {
        PlanItem::PerformableTask(task) => task.priority.as_ref(),
        PlanItem::SubPlanTask(task) => task.priority.as_ref(),
        PlanItem::DecisionTask(task) => task.priority.as_ref(),
        PlanItem::HandOffTask(task) => task.priority.as_ref(),
        PlanItem::ExternalRequestTask(task) => task.priority.as_ref(),
        PlanItem::SystemRequestTask(task) => task.priority.as_ref(),
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => return None,
    };
    // NOTE: PROC 2.0.0 draft, TASK_EXECUTION.priority and the refinement rule: the task's own, else its definition's.
    own.or_else(|| {
        perform::refined(item, task_definitions).and_then(|definition| definition.priority.as_ref())
    })
    .cloned()
}

/// Reaches the first members of a task group that starts.
fn start_group(
    group: &TaskGroup,
    plan_execution: &HierObjectId,
    execution: &HierObjectId,
    reach: Reach<'_>,
    uid: &mut dyn FnMut() -> HierObjectId,
    reached: &mut Reached,
) {
    let place = Place {
        plan_execution,
        parent: Some(execution),
    };
    let first = match group.ordering {
        GroupOrdering::Sequential => 1,
        _ => group.members.len(),
    };
    for member in group.members.iter().take(first) {
        reach_into(member, place, Reaching::Item, reach, uid, reached);
    }
}

/// The plan item `id` of `plan`, in any of its task plans.
#[must_use]
pub fn plan_item<'a>(plan: &'a WorkPlan, id: &str) -> Option<&'a PlanItem> {
    plan.plans
        .iter()
        .find_map(|task_plan| in_members(task_plan.body.members.iter(), id))
}

/// Every plan item of `plan`, in the order [`plan_item`] searches them: each
/// task plan's body members in order, an item before the items it holds, a
/// group's members before its discretionary items.
#[must_use]
pub fn plan_items(plan: &WorkPlan) -> Vec<&PlanItem> {
    let mut items = Vec::new();
    for task_plan in &plan.plans {
        for member in &task_plan.body.members {
            walk(member, &mut items);
        }
    }
    items
}

fn walk<'a>(item: &'a PlanItem, items: &mut Vec<&'a PlanItem>) {
    items.push(item);
    match item {
        PlanItem::TaskGroup(group) => {
            for member in &group.members {
                walk(member, items);
            }
            for discretionary in group.discretionary_items.iter().flatten() {
                walk(&discretionary.item, items);
            }
        }
        PlanItem::ChoiceGroup(group) => {
            for branch in &group.branches {
                walk(&branch.body, items);
            }
        }
        _ => {}
    }
}

fn in_members<'a>(
    mut members: impl Iterator<Item = &'a PlanItem>,
    id: &str,
) -> Option<&'a PlanItem> {
    members.find_map(|item| in_item(item, id))
}

fn in_item<'a>(item: &'a PlanItem, id: &str) -> Option<&'a PlanItem> {
    if head(item).0 == id {
        return Some(item);
    }
    match item {
        PlanItem::TaskGroup(group) => in_members(group.members.iter(), id).or_else(|| {
            group
                .discretionary_items
                .iter()
                .flatten()
                .find_map(|discretionary| in_item(&discretionary.item, id))
        }),
        PlanItem::ChoiceGroup(group) => group
            .branches
            .iter()
            .find_map(|branch| in_item(&branch.body, id)),
        _ => None,
    }
}

/// The `id` of a plan item.
#[must_use]
pub fn item_id(item: &PlanItem) -> &str {
    head(item).0
}

/// The `start` of a plan item.
#[must_use]
pub fn start_of(item: &PlanItem) -> Option<&StartSpec> {
    head(item).2
}

/// The `repeat` of a plan item.
#[must_use]
pub fn repeat_of(item: &PlanItem) -> Option<&RepeatSpec> {
    head(item).1
}

/// The `id`, `repeat` and `start` of a plan item.
fn head(item: &PlanItem) -> (&str, Option<&RepeatSpec>, Option<&StartSpec>) {
    match item {
        PlanItem::ChoiceGroup(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
        PlanItem::DecisionTask(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
        PlanItem::ExternalRequestTask(item) => {
            (&item.id, item.repeat.as_deref(), item.start.as_deref())
        }
        PlanItem::HandOffTask(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
        PlanItem::PerformableTask(item) => {
            (&item.id, item.repeat.as_deref(), item.start.as_deref())
        }
        PlanItem::SubPlanTask(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
        PlanItem::SystemRequestTask(item) => {
            (&item.id, item.repeat.as_deref(), item.start.as_deref())
        }
        PlanItem::TaskGroup(item) => (&item.id, item.repeat.as_deref(), item.start.as_deref()),
    }
}

/// An `activate`.
#[derive(Debug, Clone, PartialEq)]
pub struct Activate<'a> {
    /// The execution.
    pub execution: &'a WorkPlanExecution,
    /// Its definition.
    pub definition: &'a WorkPlan,
    /// The task definitions its tasks refine by `definition_ref`.
    pub task_definitions: &'a [TaskDefinition],
    /// The content hash of the definition version that a halt names.
    pub content_hash: &'a str,
    /// The value of `WORK_PLAN._timeline_origin_` [`origin`] evaluated;
    /// `None` when the definition has none.
    pub origin: Option<Iso8601DateTime>,
    /// Who activates it, when and why.
    pub act: Act<'a>,
}

/// An activation the operation refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ActivateError {
    /// The definition is halted.
    #[error("the definition is halted: {0}")]
    Halted(#[from] Halted),
    /// The execution is not `planned`.
    #[error("the execution is {}, not planned", .0.as_str())]
    NotPlanned(ExecutionStatus),
}

/// A `WORK_PLAN._timeline_origin_` that gives the timeline no origin.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OriginError {
    /// The expression cannot be evaluated.
    #[error("the timeline origin cannot be evaluated")]
    Evaluation(#[source] FocusError),
    /// The expression's value is unknown at activation.
    #[error("the timeline origin is unknown at activation")]
    Unknown,
    /// The value is no `Iso8601_date_time`.
    #[error("the timeline origin is no Iso8601_date_time")]
    NotADateTime,
    /// The value is no date and time the execution's zone places on the
    /// time line.
    #[error("the timeline origin is no instant")]
    NotAnInstant,
    /// The execution's zone is no IANA zone.
    #[error("the execution's time zone {0} is no IANA zone")]
    Zone(String),
}

/// Evaluates the `WORK_PLAN._timeline_origin_` of `definition` for the
/// `planned` execution `execution` over its context values `values`
/// ("Phases", Activation; "Timing and events", The timeline).
///
/// `None` when the definition states no origin, or when `update_execution`
/// set one, which activation keeps (E28). A date and time with no offset
/// is placed in the execution's zone. The result is what
/// [`Activate::origin`] takes.
///
/// # Errors
///
/// Returns an [`OriginError`] for an expression that cannot be evaluated,
/// a value that is unknown or is no date and time, and a zone that is no
/// IANA zone.
pub fn origin(
    definition: &WorkPlan,
    execution: &WorkPlanExecution,
    values: &[Supplied],
) -> Result<Option<Iso8601DateTime>, OriginError> {
    let Some(expression) = definition.timeline_origin.as_deref() else {
        return Ok(None);
    };
    if execution.timeline_origin.is_some() {
        return Ok(None);
    }
    // NOTE: no specification governs this: our own design; an unknown origin is
    // refused, since the activation time in its place would arm every timer wrongly.
    let value = focus::value(definition, expression, values)
        .map_err(OriginError::Evaluation)?
        .ok_or(OriginError::Unknown)?;
    let ElValue::DateTime(text) = value else {
        return Err(OriginError::NotADateTime);
    };
    let zone = TimeZone::get(&execution.time_zone)
        .map_err(|_unknown| OriginError::Zone(execution.time_zone.clone()))?;
    let at = placed(&text, &zone).ok_or(OriginError::NotAnInstant)?;
    Ok(Some(Timeline::new(zone, at).text(at)))
}

/// The instant `text` names: an RFC 3339 instant, or a civil date and time
/// in `zone`.
fn placed(text: &str, zone: &TimeZone) -> Option<Timestamp> {
    // NOTE: PROC 2.0.0 draft, "Timing and events": a text with no offset is
    // legitimately a civil date and time, read in the execution's zone.
    if let Ok(instant) = text.parse::<Timestamp>() {
        return Some(instant);
    }
    let civil = text.parse::<DateTime>().ok()?;
    civil
        .to_zoned_datetime(zone.clone())
        .ok()
        .map(|zoned| zoned.timestamp())
}

/// An activated execution with what its activation created.
#[derive(Debug, Clone, PartialEq)]
pub struct Activated {
    /// The execution, `active`.
    pub execution: WorkPlanExecution,
    /// One task plan execution per top-level plan.
    pub plans: Vec<TaskPlanExecution>,
    /// The item executions the started plans reach.
    pub reached: Reached,
    /// The events: the execution's status change, then each plan's creation
    /// followed by what it reached.
    pub events: Vec<ExecutionEvent>,
}

/// Activates a `planned` execution unless `halts` halt its definition
/// ("Phases", Activation).
///
/// It sets `activation_time` and `timeline_origin` (one set before
/// activation is kept, else the evaluated origin, else the activation
/// time), moves the execution to `active` and creates a task plan
/// execution per top-level plan. A plan with no `start` is `active` at
/// once and reaches its body; one with a `start` waits in `planned`. The
/// caller arms the timers and triggers of what is reached.
///
/// # Errors
///
/// Returns an [`ActivateError`] for a halted definition or an execution
/// that is not `planned`.
pub fn activate(
    activate: &Activate<'_>,
    halts: &Halts,
    uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<Activated, ActivateError> {
    halts.admit(activate.content_hash)?;
    let old = activate.execution;
    if old.status != ExecutionStatus::Planned {
        return Err(ActivateError::NotPlanned(old.status.clone()));
    }
    let at = activate.act.at;
    let mut execution = old.clone();
    execution.status = ExecutionStatus::Active;
    execution.activation_time = Some(Box::new(at.clone()));
    execution.timeline_origin = Some(
        old.timeline_origin
            .clone()
            .unwrap_or_else(|| Box::new(activate.origin.clone().unwrap_or_else(|| at.clone()))),
    );
    let header = activate.act.header();
    let mut events = vec![ExecutionEvent::ExecutionStatusEvent(Box::new(
        ExecutionStatusEvent::ExecutionStatusEvent(ExecutionStatusEventData {
            sequence: 0,
            time: header.time,
            source: header.source,
            actor: header.actor,
            reason: header.reason,
            comment: None,
            target: execution.uid.clone(),
            from_status: Some(ExecutionStatus::Planned),
            to_status: ExecutionStatus::Active,
            related_execution: None,
        }),
    ))];
    let mut plans = Vec::new();
    let mut reached = Reached::default();
    for plan in top_level_plans(activate.definition) {
        let starts = plan.start.is_none();
        let status = if starts {
            ExecutionStatus::Active
        } else {
            ExecutionStatus::Planned
        };
        let record = TaskPlanExecution {
            uid: uid(),
            work_plan_execution: execution.uid.clone(),
            plan_id: plan.id.clone(),
            execution_number: 1,
            started_by: None,
            performer: None,
            status: status.clone(),
            start_time: starts.then(|| Box::new(at.clone())),
            end_time: None,
        };
        let header = activate.act.header();
        events.push(ExecutionEvent::ExecutionStatusEvent(Box::new(
            ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(Box::new(
                TaskPlanExecutionCreatedEvent {
                    sequence: 0,
                    time: header.time,
                    source: header.source,
                    actor: header.actor,
                    reason: None,
                    comment: None,
                    target: record.uid.clone(),
                    from_status: None,
                    to_status: status,
                    related_execution: None,
                    plan_id: record.plan_id.clone(),
                    execution_number: 1,
                    started_by: None,
                },
            )),
        )));
        if starts {
            let body = PlanItem::TaskGroup(plan.body.clone());
            let mut more = reach(
                &body,
                activate.task_definitions,
                Place {
                    plan_execution: &record.uid,
                    parent: None,
                },
                &activate.act,
                uid,
            );
            events.append(&mut more.events);
            reached.groups.append(&mut more.groups);
            reached.tasks.append(&mut more.tasks);
            reached.parallel.append(&mut more.parallel);
        }
        plans.push(record);
    }
    Ok(Activated {
        execution,
        plans,
        reached,
        events,
    })
}

/// Returns the members of `plan.plans` that no `SUB_PLAN_TASK` or
/// `HAND_OFF_TASK` of the work plan names in `target_plan`, in order: the
/// plans started at activation (PROC 2.0.0 draft, `WORK_PLAN.top_level_plans`).
#[must_use]
pub fn top_level_plans(plan: &WorkPlan) -> Vec<&TaskPlan> {
    let mut targeted = BTreeSet::new();
    let mut pending: Vec<&PlanItem> = Vec::new();
    for task_plan in &plan.plans {
        push_members(&task_plan.body, &mut pending);
    }
    while let Some(item) = pending.pop() {
        match item {
            PlanItem::SubPlanTask(task) => {
                targeted.insert(task.target_plan.as_str());
            }
            PlanItem::HandOffTask(task) => {
                if let Some(target) = &task.target_plan {
                    targeted.insert(target.as_str());
                }
            }
            PlanItem::TaskGroup(inner) => push_members(inner, &mut pending),
            PlanItem::ChoiceGroup(choice) => {
                pending.extend(choice.branches.iter().map(|branch| &*branch.body));
            }
            _ => {}
        }
    }
    plan.plans
        .iter()
        .filter(|task_plan| !targeted.contains(task_plan.id.as_str()))
        .collect()
}

/// Pushes the members and discretionary items of `group` onto `pending`.
fn push_members<'a>(group: &'a TaskGroup, pending: &mut Vec<&'a PlanItem>) {
    pending.extend(group.members.iter());
    pending.extend(
        group
            .discretionary_items
            .iter()
            .flatten()
            .map(|discretionary| &*discretionary.item),
    );
}

/// Whether a hand-off the execution started is still open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandOffs {
    /// None is open.
    Closed,
    /// One is open.
    Open,
}

/// Returns the status an execution ends in once its top-level plans end.
///
/// It is `None` while the execution is not active or suspended, while a
/// top-level plan in `plans` is open, or while a hand-off it started is
/// open ("Aggregate state", Work plan execution).
///
/// It completes when every top-level plan completed, a cancelled plan
/// counting as success as it does for a group ("Task lifecycle, States");
/// it ends `abandoned` or `failed` as the first plan in `plans` that ended
/// so. A plan in `entered_in_error` counts as if it did not exist.
#[must_use]
pub fn terminal_status(
    execution: &WorkPlanExecution,
    plans: &[TaskPlanExecution],
    hand_offs: HandOffs,
) -> Option<ExecutionStatus> {
    if !matches!(
        execution.status,
        ExecutionStatus::Active | ExecutionStatus::Suspended
    ) || hand_offs == HandOffs::Open
    {
        return None;
    }
    let top: Vec<_> = plans
        .iter()
        .filter(|plan| plan.started_by.is_none() && plan.status != ExecutionStatus::EnteredInError)
        .collect();
    if top.iter().any(|plan| {
        matches!(
            plan.status,
            ExecutionStatus::Planned
                | ExecutionStatus::Active
                | ExecutionStatus::Suspended
                | ExecutionStatus::Other(_)
        )
    }) {
        return None;
    }
    // NOTE: PROC 2.0.0 draft, "Aggregate state": a top-level plan that ended
    // cancelled counts as success, as a cancelled member does for a group.
    Some(
        top.iter()
            .find(|plan| {
                matches!(
                    plan.status,
                    ExecutionStatus::Abandoned | ExecutionStatus::Failed
                )
            })
            .map_or(ExecutionStatus::Completed, |plan| plan.status.clone()),
    )
}

/// Ends an execution whose [`terminal_status`] is `status`, at `at`, as an
/// engine move recorded with `source` `system`.
#[must_use]
pub fn terminate(
    execution: &WorkPlanExecution,
    status: ExecutionStatus,
    at: &Iso8601DateTime,
) -> (WorkPlanExecution, ExecutionEvent) {
    let mut ended = execution.clone();
    ended.status = status.clone();
    ended.termination_time = Some(Box::new(at.clone()));
    let event = ExecutionEvent::ExecutionStatusEvent(Box::new(
        ExecutionStatusEvent::ExecutionStatusEvent(ExecutionStatusEventData {
            sequence: 0,
            time: at.clone(),
            source: EventSource::System,
            actor: None,
            reason: None,
            comment: None,
            target: execution.uid.clone(),
            from_status: Some(execution.status.clone()),
            to_status: status,
            related_execution: None,
        }),
    ));
    (ended, event)
}
