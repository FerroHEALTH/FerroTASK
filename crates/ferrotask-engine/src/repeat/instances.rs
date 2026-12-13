// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The instances of a parallel repeat (PROC 2.0.0 draft, `REPEAT_SPEC`,
//! "Iterations", and "Group subjects").
//!
//! [`crate::phase::reach`] reaches a parallel repeat as a
//! [`Parallel`] with no instance. [`reached`] evaluates its `instances`
//! once, or takes its `max_count`, and creates every instance then, each
//! with its number as `iteration` and `execution_number`. An element of an
//! `instances` list is bound to `instance_variable` in its instance as a
//! `CONTEXT_VALUE` scoped to that instance. With `instance_is_focus` the
//! element becomes the instance's focus, resolved through
//! [`focus::resolve`] and written by [`focus::apply`]. [`join`] is the
//! repeat's state over its instances, with `join_count`.

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_lang::v1_1::el::value::ElValue;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::history::context_event_kind::ContextEventKind;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;

use crate::cdr::CdrPort;
use crate::condition::values::ContextValues;
use crate::execution::Act;
use crate::focus::{self, FocusError, ReachedError};
use crate::group::aggregate::{Aggregate, AggregateError, Join, Member, parallel};
use crate::history::{self, Attribution, Header};
use crate::lifecycle::EngineMove;
use crate::phase::{
    Parallel, Place, Reached, Supplied, item_id as root_id, plan_item, reach_instance,
    reach_repeat, repeat_of,
};

/// The coded reason of a parallel repeat whose `join_count` its instances
/// cannot reach.
pub const JOIN_UNREACHABLE: &str = "join_unreachable";

/// A parallel repeat whose instances cannot be created.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InstancesError {
    /// The reached item is not in the definition, or is no parallel repeat.
    #[error("{0} is no parallel repeat of the definition")]
    NotParallel(String),
    /// `instances` is absent or unknown when the repeat is reached.
    #[error("the instances of {0} are absent or unknown")]
    Unknown(String),
    /// The count of instances is negative or does not fit.
    #[error("the count of instances of {item} is out of range")]
    Count {
        /// The repeated item.
        item: String,
        /// The conversion's fault.
        #[source]
        source: std::num::TryFromIntError,
    },
    /// `instances` is neither an `Integer` nor a list.
    #[error("the instances of {0} are neither an Integer nor a List")]
    NotACount(String),
    /// Neither `instances` nor `max_count` bounds the repeat
    /// (`Inv_parallel_bounded`).
    #[error("{0} has neither instances nor max_count")]
    Unbounded(String),
    /// An element bound to `instance_variable` has no JSON form.
    #[error("an element of the instances of {0} has no JSON form")]
    Element(String),
    /// An instance was created with no creation event.
    #[error("an instance of {0} has no creation event")]
    NoInstance(String),
    /// The instances or an element's focus cannot be evaluated or applied.
    #[error(transparent)]
    Focus(#[from] FocusError),
}

/// A reach whose parallel repeats did not get their instances.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RepeatError<E: std::error::Error + 'static> {
    /// The instances of a repeat cannot be created.
    #[error(transparent)]
    Instances(#[from] InstancesError),
    /// The CDR did not answer an instance's patient's EHR.
    #[error("the CDR did not answer an instance's patient's EHR")]
    Cdr(#[source] E),
}

impl<E: std::error::Error + 'static> From<ReachedError<E>> for RepeatError<E> {
    fn from(error: ReachedError<E>) -> Self {
        match error {
            ReachedError::Focus(error) => Self::Instances(InstancesError::Focus(error)),
            ReachedError::Cdr(error) => Self::Cdr(error),
        }
    }
}

/// Where the instances go: the work plan execution, who reaches them and
/// when.
#[derive(Debug, Clone, Copy)]
pub struct Reach<'a> {
    /// The work plan execution the instance values belong to.
    pub work_plan_execution: &'a HierObjectId,
    /// Who reaches the repeat, as [`crate::phase::reach`] records it.
    pub act: &'a Act<'a>,
    /// The task definitions the definition's tasks refine by
    /// `definition_ref`.
    pub task_definitions: &'a [TaskDefinition],
    /// When the instances are created.
    pub now: &'a ZonedDateTime,
}

/// Creates the instances of every parallel repeat `reached` holds, and of
/// those their instances reach in turn, into `reached`; returns the
/// `CONTEXT_VALUE`s that bind `instance_variable` in each instance.
///
/// `uid` mints each new execution's `uid`.
///
/// # Errors
///
/// Returns [`RepeatError::Instances`] for a repeat whose instances cannot
/// be created and [`RepeatError::Cdr`] for a CDR call that reached no
/// answer.
pub async fn reached<C: CdrPort>(
    cdr: &C,
    plan: &WorkPlan,
    values: &[Supplied],
    reached: &mut Reached,
    reach: Reach<'_>,
    uid: &mut (dyn FnMut() -> HierObjectId + Send),
) -> Result<Vec<ContextValue>, RepeatError<C::Error>> {
    let mut bound = Vec::new();
    while let Some(parallel) = pop(reached) {
        let created = instances(cdr, plan, values, &parallel, reach, uid, &mut bound).await?;
        reached.groups.extend(created.groups);
        reached.tasks.extend(created.tasks);
        reached.events.extend(created.events);
        reached.parallel.extend(created.parallel);
    }
    Ok(bound)
}

fn pop(reached: &mut Reached) -> Option<Parallel> {
    if reached.parallel.is_empty() {
        None
    } else {
        Some(reached.parallel.remove(0))
    }
}

/// Creates the instances of one parallel repeat.
async fn instances<C: CdrPort>(
    cdr: &C,
    plan: &WorkPlan,
    values: &[Supplied],
    parallel: &Parallel,
    reach: Reach<'_>,
    uid: &mut (dyn FnMut() -> HierObjectId + Send),
    bound: &mut Vec<ContextValue>,
) -> Result<Reached, RepeatError<C::Error>> {
    let fault = RepeatError::Instances;
    let id = &parallel.item_id;
    let item = plan_item(plan, id).ok_or_else(|| fault(InstancesError::NotParallel(id.clone())))?;
    let repeat = repeat_of(item)
        .filter(|repeat| repeat.parallel == Some(true))
        .ok_or_else(|| fault(InstancesError::NotParallel(id.clone())))?;
    let elements = elements(plan, values, item, id).map_err(fault)?;
    let place = Place {
        plan_execution: &parallel.plan_execution,
        parent: parallel.parent.as_ref(),
    };
    if let Some(join_count) = repeat.join_count
        && usize::try_from(join_count).is_ok_and(|join_count| elements.len() < join_count)
    {
        return unreachable(item, place, elements.len(), join_count, reach, uid).map_err(fault);
    }
    let mut created = Reached::default();
    for (index, element) in elements.into_iter().enumerate() {
        let number = i32::try_from(index + 1).map_err(|source| {
            fault(InstancesError::Count {
                item: id.clone(),
                source,
            })
        })?;
        let mut instance = reach_instance(
            item,
            reach.task_definitions,
            Place {
                plan_execution: &parallel.plan_execution,
                parent: parallel.parent.as_ref(),
            },
            number,
            reach.act,
            uid,
        );
        let root = root(&instance).ok_or_else(|| fault(InstancesError::NoInstance(id.clone())))?;
        if let (Some(element), Some(variable)) = (&element, &repeat.instance_variable) {
            let json = ContextValues::object_json(element)
                .cloned()
                .or_else(|| primitive(element))
                .ok_or_else(|| fault(InstancesError::Element(id.clone())))?;
            let header = Header::new(reach.now, Attribution::system());
            bound.push(ContextValue {
                work_plan_execution: reach.work_plan_execution.clone(),
                variable: variable.clone(),
                scope: Some(root.clone()),
                state: ValueState::Present,
                value: Some(Box::new(json)),
                as_of: header.time().clone(),
                source: None,
            });
            instance
                .events
                .push(history::context(header, variable, ContextEventKind::Set).at(0));
        }
        // NOTE: PROC 2.0.0 draft, REPEAT_SPEC.instance_is_focus: each element is a PARTY_REF to a
        // patient that becomes the instance's focus, with its EHR in the instance's ehr_id.
        if repeat.instance_is_focus == Some(true) {
            let focus = element
                .as_ref()
                .map(focus::reference)
                .transpose()
                .map_err(InstancesError::Focus)?;
            let resolution = focus::resolve(cdr, focus).await?;
            focus::apply(&mut instance, &root, resolution, reach.now)
                .map_err(InstancesError::Focus)?;
        }
        created.groups.extend(instance.groups);
        created.tasks.extend(instance.tasks);
        created.events.extend(instance.events);
        created.parallel.extend(instance.parallel);
    }
    Ok(created)
}

/// The repeat's own execution, created with no instance and failed at once
/// with the coded reason [`JOIN_UNREACHABLE`] and the count of instances.
fn unreachable(
    item: &PlanItem,
    place: Place<'_>,
    count: usize,
    join_count: i32,
    reach: Reach<'_>,
    uid: &mut (dyn FnMut() -> HierObjectId + Send),
) -> Result<Reached, InstancesError> {
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC, Iterations: fewer instances than join_count end the
    // repeat failed with join_unreachable when reached, carried by its own execution.
    let mut created = reach_repeat(item, reach.task_definitions, place, reach.act, uid);
    let reason = focus::reason(
        JOIN_UNREACHABLE,
        &format!("{JOIN_UNREACHABLE}: {count} instances for a join_count of {join_count}"),
    );
    let event = if let Some(group) = created.groups.first_mut() {
        focus::fail_group(group, reason, reach.now)?
    } else if let Some(task) = created.tasks.first_mut() {
        focus::fail(task, &EngineMove::JoinUnreachable, reason, reach.now)?
    } else {
        return Err(InstancesError::NoInstance(root_id(item).to_owned()));
    };
    created.events.push(event);
    Ok(created)
}

/// The element of each instance: one per element of an `instances` list,
/// or a count of instances with no element.
fn elements(
    plan: &WorkPlan,
    values: &[Supplied],
    item: &PlanItem,
    id: &str,
) -> Result<Vec<Option<ElValue>>, InstancesError> {
    let repeat = repeat_of(item).ok_or_else(|| InstancesError::NotParallel(id.to_owned()))?;
    let count = |n: i64| {
        usize::try_from(n)
            .map(|n| vec![None; n])
            .map_err(|source| InstancesError::Count {
                item: id.to_owned(),
                source,
            })
    };
    let Some(expression) = &repeat.instances else {
        return repeat
            .max_count
            .map_or(Err(InstancesError::Unbounded(id.to_owned())), |max| {
                count(i64::from(max))
            });
    };
    match focus::value(plan, expression, values)? {
        None => Err(InstancesError::Unknown(id.to_owned())),
        Some(ElValue::Integer(n)) => count(i64::from(n)),
        Some(ElValue::Integer64(n)) => count(n),
        Some(ElValue::List(items) | ElValue::Set(items) | ElValue::Array(items)) => {
            Ok(items.into_iter().map(Some).collect())
        }
        Some(_) => Err(InstancesError::NotACount(id.to_owned())),
    }
}

/// The uid of the instance itself, the first execution its reach created.
fn root(instance: &Reached) -> Option<HierObjectId> {
    instance.events.iter().find_map(|event| match event {
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) => {
                Some(created.item_execution.clone())
            }
            TaskTransitionEvent::TaskTransitionEvent(_) => None,
        },
        _ => None,
    })
}

/// The JSON form of a primitive element.
#[expect(
    clippy::disallowed_types,
    reason = "a CONTEXT_VALUE holds its value as JSON"
)]
fn primitive(value: &ElValue) -> Option<serde_json::Value> {
    Some(match value {
        ElValue::Boolean(value) => serde_json::Value::from(*value),
        ElValue::Integer(value) => serde_json::Value::from(*value),
        ElValue::Integer64(value) => serde_json::Value::from(*value),
        ElValue::Double(value) => serde_json::Value::from(*value),
        ElValue::String(value) => serde_json::Value::from(value.clone()),
        _ => return None,
    })
}

/// A parallel repeat's join the draft's invariants refuse.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum JoinError {
    /// `join_count` is below one (`Inv_join_count`).
    #[error("the join count is below one")]
    Count,
    /// The instances' states do not aggregate.
    #[error(transparent)]
    Aggregate(#[from] AggregateError),
}

/// Returns the state of the parallel repeat `repeat` over its `instances`,
/// in instance order, with the open instances its end closes.
///
/// It ends when every instance has ended, or with `join_count` when that
/// many instances have completed, as the members of a parallel group with
/// `join = count` do.
///
/// # Errors
///
/// Returns [`JoinError::Count`] for a `join_count` below one and
/// [`JoinError::Aggregate`] for an instance state the rules do not read.
pub fn join(repeat: &RepeatSpec, instances: &[Member]) -> Result<Aggregate, JoinError> {
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC.join_count: the repeat completes when this many
    // instances completed, its open instances ended as a parallel group's with join = count.
    let join = match repeat.join_count {
        None => Join::All,
        Some(count) => Join::Count(
            usize::try_from(count)
                .ok()
                .filter(|count| *count >= 1)
                .ok_or(JoinError::Count)?,
        ),
    };
    Ok(parallel(join, instances)?)
}
