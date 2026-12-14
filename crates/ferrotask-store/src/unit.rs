// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One transaction's unit of work over a work plan execution.
//!
//! A [`Unit`] wraps the caller's connection, reads the execution's state
//! once and keeps it: every record write of the transaction goes through
//! [`Unit::write`], which stores the change and applies it to the kept
//! state, so every later step reads the records as the database now holds
//! them without reading them again. No specification governs the read
//! strategy: our own design.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use ferrotask_engine::arm::{ArmError, Timeline};
use ferrotask_engine::history::Pending;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::head::item_head;
use crate::execution::{self, Change, ExecutionError, Stored, Write};
use crate::executor::ExecutorError;
use crate::history::Head;
use crate::keys::Keys;
use crate::seal::SubjectKey;
use crate::timing::task_definitions;
use crate::transition::Recording;

/// The caller's connection with the state of the one execution the
/// transaction works on, and the key it was opened with.
pub struct Unit<'c> {
    conn: &'c mut PgConnection,
    kept: Option<(Option<Uuid>, Arc<State>)>,
}

/// The states one transaction keeps between its units, by execution: the
/// timers of one claimed batch fire in one transaction, so a state read for
/// one timer serves every later timer of its execution.
#[derive(Default)]
pub struct Kept {
    states: BTreeMap<Uuid, (Option<Uuid>, Arc<State>)>,
}

impl Kept {
    /// Forgets every state, for a transaction or savepoint rolled back.
    pub fn clear(&mut self) {
        self.states.clear();
    }
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kept")
            .field("executions", &self.states.len())
            .finish()
    }
}

impl std::fmt::Debug for Unit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unit").finish_non_exhaustive()
    }
}

impl Deref for Unit<'_> {
    type Target = PgConnection;

    fn deref(&self) -> &PgConnection {
        self.conn
    }
}

impl DerefMut for Unit<'_> {
    fn deref_mut(&mut self) -> &mut PgConnection {
        self.conn
    }
}

impl<'c> Unit<'c> {
    /// A unit over `conn`, the caller's transaction, with nothing read yet.
    pub fn new(conn: &'c mut PgConnection) -> Self {
        Self { conn, kept: None }
    }

    /// A unit over `conn` that starts from `read`, the state a caller read
    /// before the transaction began, so its first step reads nothing again.
    pub fn from_read(
        conn: &'c mut PgConnection,
        read: &crate::executor::task::TransitionRead,
    ) -> Self {
        Self {
            conn,
            kept: Some((read.key_id, Arc::clone(&read.state))),
        }
    }

    /// A unit over `conn` that starts from the state `kept` holds for
    /// `execution_id`, if any, taking it out of `kept`.
    pub(crate) fn resuming(
        conn: &'c mut PgConnection,
        kept: &mut Kept,
        execution_id: Uuid,
    ) -> Self {
        Self {
            conn,
            kept: kept.states.remove(&execution_id),
        }
    }

    /// Puts the state the unit holds back into `kept`, for the next unit of
    /// the transaction.
    pub(crate) fn keep(self, kept: &mut Kept) {
        if let Some((key_id, state)) = self.kept {
            kept.states
                .insert(state.work_plan.execution_id, (key_id, state));
        }
    }

    /// The kept item execution `uid`, when the unit holds its state.
    pub(crate) fn kept_item(&self, uid: Uuid) -> Option<Arc<Stored<ItemExecution>>> {
        let (_, state) = self.kept.as_ref()?;
        let wanted = uid.to_string();
        state
            .items
            .iter()
            .find(|stored| item_head(&stored.record).uid.value() == wanted)
            .cloned()
    }

    /// The kept state of `execution_id` and the key it was opened with.
    fn kept(&mut self, execution_id: Uuid) -> Option<&mut (Option<Uuid>, Arc<State>)> {
        self.kept
            .as_mut()
            .filter(|(_, state)| state.work_plan.execution_id == execution_id)
    }

    /// The state of `execution_id`, read on the first call and kept.
    pub(crate) async fn state(
        &mut self,
        execution_id: Uuid,
        keys: impl Into<Keys<'_>>,
    ) -> Result<Arc<State>, ExecutorError> {
        let keys = keys.into();
        let key_id = keys.subject().map(SubjectKey::key_id);
        if let Some((_, state)) = self.kept(execution_id).filter(|(kept, _)| *kept == key_id) {
            return Ok(Arc::clone(state));
        }
        let state = Arc::new(State::read(self.conn, execution_id, keys).await?);
        self.kept = Some((key_id, Arc::clone(&state)));
        Ok(state)
    }

    /// Stores `change` with its `events` as [`execution::write`] does, and
    /// applies it to the kept state.
    ///
    /// # Errors
    ///
    /// Returns [`ExecutorError::Execution`] as [`execution::write`] does.
    pub async fn write(
        &mut self,
        execution_id: Uuid,
        change: &Change<'_>,
        events: Vec<Pending>,
        recording: Recording<'_>,
    ) -> Result<Head, ExecutorError> {
        let head = execution::write(self.conn, execution_id, change, events, recording).await?;
        if let Some((_, state)) = self.kept(execution_id)
            && let Err(error) = Arc::make_mut(state).apply(change)
        {
            self.kept = None;
            return Err(error);
        }
        Ok(head)
    }
}

/// The records of one work plan execution, read in the caller's
/// transaction, with its definition.
#[derive(Clone)]
pub(crate) struct State {
    /// The work plan execution.
    pub(crate) work_plan: Stored<WorkPlanExecution>,
    /// Its task plan executions.
    pub(crate) plans: Vec<Stored<TaskPlanExecution>>,
    /// Its group and task executions, each shared so that a copy of the
    /// state copies no record.
    pub(crate) items: Vec<Arc<Stored<ItemExecution>>>,
    /// The definition it runs.
    pub(crate) definition: Arc<WorkPlan>,
    /// The task definitions the definition's tasks refine.
    pub(crate) task_definitions: Arc<[TaskDefinition]>,
    /// Its timeline, `None` before activation sets its origin.
    timeline: Option<Timeline>,
}

impl State {
    /// The execution's task plan executions, as the engine reads them.
    pub(crate) fn plan_records(&self) -> Vec<TaskPlanExecution> {
        self.plans.iter().map(|plan| plan.record.clone()).collect()
    }

    pub(crate) async fn read(
        tx: &mut PgConnection,
        execution_id: Uuid,
        keys: impl Into<Keys<'_>>,
    ) -> Result<Self, ExecutorError> {
        let keys = keys.into();
        let work_plan = execution::work_plan(tx, execution_id, keys.subject()).await?;
        let plans = execution::plans(tx, execution_id).await?;
        let items = execution::items(tx, execution_id, keys)
            .await?
            .into_iter()
            .map(Arc::new)
            .collect();
        let definition = crate::rearm::definition(tx, execution_id)
            .await
            .map_err(|error| ExecutorError::Read(Box::new(error)))?;
        let task_definitions = task_definitions(tx, &[&definition]).await?;
        let timeline = timeline_of(&work_plan.record)?;
        Ok(Self {
            work_plan,
            plans,
            items,
            definition,
            task_definitions: task_definitions.into(),
            timeline,
        })
    }

    /// The change that stores `execution` and the changed `plans` and
    /// `items`, each under the row version this state holds for it.
    pub(crate) fn change<'a>(
        &self,
        execution: &'a WorkPlanExecution,
        plans: &'a [TaskPlanExecution],
        items: &'a [ItemExecution],
    ) -> Change<'a> {
        let plans = plans.iter().filter_map(|plan| {
            let stored = self
                .plans
                .iter()
                .find(|stored| stored.record.uid == plan.uid)?;
            Some(Write::Changed {
                record: plan,
                row_version: stored.row_version,
            })
        });
        let items = items.iter().filter_map(|item| {
            let uid = item_head(item).uid;
            let stored = self
                .items
                .iter()
                .find(|stored| item_head(&stored.record).uid == uid)?;
            Some(Write::Changed {
                record: item,
                row_version: stored.row_version,
            })
        });
        Change {
            work_plan: Some((execution, self.work_plan.row_version)),
            plans: plans.collect(),
            items: items.collect(),
            values: Vec::new(),
        }
    }

    /// The execution's timeline.
    ///
    /// # Errors
    ///
    /// Returns [`ArmError::NoOrigin`] for an execution not yet activated.
    pub(crate) fn timeline(&self) -> Result<&Timeline, ArmError> {
        self.timeline.as_ref().ok_or(ArmError::NoOrigin)
    }

    pub(crate) fn plan_id(&self, plan_execution: &HierObjectId) -> Option<&str> {
        self.plans
            .iter()
            .find(|plan| &plan.record.uid == plan_execution)
            .map(|plan| plan.record.plan_id.as_str())
    }

    pub(crate) fn tasks(&self) -> impl Iterator<Item = (&TaskExecution, i64)> {
        self.items.iter().filter_map(|stored| match &stored.record {
            ItemExecution::TaskExecution(task) => Some((task.as_ref(), stored.row_version)),
            ItemExecution::GroupExecution(_) => None,
        })
    }

    pub(crate) fn groups(&self) -> impl Iterator<Item = (&GroupExecution, i64)> {
        self.items.iter().filter_map(|stored| match &stored.record {
            ItemExecution::GroupExecution(group) => Some((group.as_ref(), stored.row_version)),
            ItemExecution::TaskExecution(_) => None,
        })
    }

    /// The group execution `uid`, with its row version.
    pub(crate) fn group(&self, uid: &HierObjectId) -> Option<(&GroupExecution, i64)> {
        self.groups().find(|(group, _)| &group.uid == uid)
    }

    /// The group executions that enclose `parent`, `parent` first.
    pub(crate) fn enclosing<'a>(
        &'a self,
        parent: Option<&'a HierObjectId>,
    ) -> Vec<&'a HierObjectId> {
        let mut chain = Vec::new();
        let mut current = parent;
        while let Some(uid) = current
            && chain.len() < self.items.len()
        {
            chain.push(uid);
            current = self
                .groups()
                .find(|(group, _)| &group.uid == uid)
                .and_then(|(group, _)| group.parent.as_ref());
        }
        chain
    }

    /// Whether the task `task` sits inside the group execution `group`.
    pub(crate) fn within(&self, task: &TaskExecution, group: &HierObjectId) -> bool {
        self.enclosing(task.parent.as_ref()).contains(&group)
    }

    /// Applies `change`, just stored, as a read of the records would now
    /// return them: each changed record one row version on, each new one
    /// at the first, in the order the reads sort them.
    fn apply(&mut self, change: &Change<'_>) -> Result<(), ExecutorError> {
        if let Some((record, row_version)) = change.work_plan {
            let history_head = self.work_plan.record.history_head.clone();
            self.work_plan.record = record.clone();
            self.work_plan.record.history_head = history_head;
            self.work_plan.row_version = row_version.saturating_add(1);
            self.timeline = timeline_of(&self.work_plan.record)?;
        }
        let execution_id = self.work_plan.execution_id;
        for plan in &change.plans {
            put(&mut self.plans, execution_id, *plan, |plan| &plan.uid);
        }
        self.plans.sort_by(|a, b| {
            (&a.record.plan_id, a.record.execution_number)
                .cmp(&(&b.record.plan_id, b.record.execution_number))
        });
        let mut added = false;
        for item in &change.items {
            let (stored, new) = stored(execution_id, *item);
            let uid = item_head(&stored.record).uid;
            match self
                .items
                .iter_mut()
                .find(|other| item_head(&other.record).uid == uid)
            {
                Some(slot) => *slot = Arc::new(stored),
                None => self.items.push(Arc::new(stored)),
            }
            added |= new;
        }
        // NOTE: a changed record keeps its sort key, so only a new one moves the order.
        if added {
            let mut keyed = std::mem::take(&mut self.items)
                .into_iter()
                .map(|stored| {
                    let head = item_head(&stored.record);
                    let plan_execution = execution::uuid(head.plan_execution)?;
                    let key = (
                        plan_execution,
                        head.item_id.to_owned(),
                        head.execution_number,
                    );
                    Ok((key, stored))
                })
                .collect::<Result<Vec<_>, ExecutionError>>()?;
            keyed.sort_by(|a, b| a.0.cmp(&b.0));
            self.items = keyed.into_iter().map(|(_, stored)| stored).collect();
        }
        Ok(())
    }
}

/// Puts `write` into `records`: a new record at row version 0, a changed
/// one in place of the record with its uid, one row version on.
fn put<T: Clone>(
    records: &mut Vec<Stored<T>>,
    execution_id: Uuid,
    write: Write<'_, T>,
    uid: impl Fn(&T) -> &HierObjectId,
) {
    let (stored, _) = stored(execution_id, write);
    match records
        .iter_mut()
        .find(|other| uid(&other.record) == uid(&stored.record))
    {
        Some(slot) => *slot = stored,
        None => records.push(stored),
    }
}

/// The record `write` stores, and whether it is new.
fn stored<T: Clone>(execution_id: Uuid, write: Write<'_, T>) -> (Stored<T>, bool) {
    let (record, row_version, new) = match write {
        Write::New(record) => (record, 0, true),
        Write::Changed {
            record,
            row_version,
        } => (record, row_version.saturating_add(1), false),
    };
    (
        Stored {
            execution_id,
            record: record.clone(),
            row_version,
        },
        new,
    )
}

/// The timeline of `record`, `None` before activation sets its origin, which
/// no step reads until then.
fn timeline_of(record: &WorkPlanExecution) -> Result<Option<Timeline>, ArmError> {
    match Timeline::of(record) {
        Ok(timeline) => Ok(Some(timeline)),
        Err(ArmError::NoOrigin) => Ok(None),
        Err(error) => Err(error),
    }
}
