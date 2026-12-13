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

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use ferrotask_engine::arm::Timeline;
use ferrotask_engine::history::Pending;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Stored, Write};
use crate::executor::ExecutorError;
use crate::history::Head;
use crate::seal::SubjectKey;
use crate::timing::State;
use crate::transition::Recording;

/// The caller's connection with the state of the one execution the
/// transaction works on.
pub struct Unit<'c> {
    conn: &'c mut PgConnection,
    kept: Option<Kept>,
}

/// The state kept, with the key it was opened with.
struct Kept {
    key: Option<Uuid>,
    state: Arc<State>,
}

impl std::fmt::Debug for Unit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unit")
            .field(
                "execution",
                &self
                    .kept
                    .as_ref()
                    .map(|kept| kept.state.work_plan.execution_id),
            )
            .finish_non_exhaustive()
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

    /// The state of `execution_id`, read on the first call and kept.
    pub(crate) async fn state(
        &mut self,
        execution_id: Uuid,
        key: Option<&SubjectKey>,
    ) -> Result<Arc<State>, ExecutorError> {
        let key_id = key.map(SubjectKey::key_id);
        if let Some(kept) = &self.kept
            && kept.state.work_plan.execution_id == execution_id
            && kept.key == key_id
        {
            return Ok(Arc::clone(&kept.state));
        }
        let state = Arc::new(State::read(self.conn, execution_id, key).await?);
        self.kept = Some(Kept {
            key: key_id,
            state: Arc::clone(&state),
        });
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
        if let Some(kept) = self
            .kept
            .as_mut()
            .filter(|kept| kept.state.work_plan.execution_id == execution_id)
        {
            let applied = Arc::make_mut(&mut kept.state).apply(change);
            if applied.is_err() {
                self.kept = None;
            }
            applied?;
        }
        Ok(head)
    }
}

impl State {
    /// Applies `change`, just stored, as a read of the records would now
    /// return them: each changed record one row version on, each new one
    /// at the first, in the order the reads sort them.
    fn apply(&mut self, change: &Change<'_>) -> Result<(), ExecutorError> {
        if let Some((record, row_version)) = change.work_plan {
            let history_head = self.work_plan.record.history_head.clone();
            self.work_plan.record = record.clone();
            self.work_plan.record.history_head = history_head;
            self.work_plan.row_version = row_version.saturating_add(1);
            self.timeline = Timeline::of(&self.work_plan.record)?;
        }
        let execution_id = self.work_plan.execution_id;
        for plan in &change.plans {
            put(&mut self.plans, execution_id, *plan, |stored| {
                stored.record.uid.clone()
            });
        }
        self.plans
            .sort_by(|a, b| plan_order(&a.record).cmp(&plan_order(&b.record)));
        for item in &change.items {
            put(&mut self.items, execution_id, *item, |stored| {
                item_uid(&stored.record).clone()
            });
        }
        let mut keyed = std::mem::take(&mut self.items)
            .into_iter()
            .map(|stored| Ok((item_order(&stored.record)?, stored)))
            .collect::<Result<Vec<_>, ExecutionError>>()?;
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        self.items = keyed.into_iter().map(|(_, stored)| stored).collect();
        Ok(())
    }
}

/// Puts `write` into `records`: a new record at row version 0, a changed
/// one in place of the record with its uid, one row version on.
fn put<T: Clone, K: PartialEq>(
    records: &mut Vec<Stored<T>>,
    execution_id: Uuid,
    write: Write<'_, T>,
    uid: impl Fn(&Stored<T>) -> K,
) {
    match write {
        Write::New(record) => records.push(Stored {
            execution_id,
            record: record.clone(),
            row_version: 0,
        }),
        Write::Changed {
            record,
            row_version,
        } => {
            let changed = Stored {
                execution_id,
                record: record.clone(),
                row_version: row_version.saturating_add(1),
            };
            let key = uid(&changed);
            if let Some(slot) = records.iter_mut().find(|stored| uid(stored) == key) {
                *slot = changed;
            }
        }
    }
}

fn plan_order(
    plan: &openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution,
) -> (&str, i32) {
    (&plan.plan_id, plan.execution_number)
}

fn item_uid(
    item: &ItemExecution,
) -> &openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId {
    match item {
        ItemExecution::TaskExecution(task) => &task.uid,
        ItemExecution::GroupExecution(group) => &group.uid,
    }
}

/// The order [`execution::items`] reads in: plan execution, item id by
/// byte, execution number.
fn item_order(item: &ItemExecution) -> Result<(Uuid, String, i32), ExecutionError> {
    let (plan_execution, item_id, number) = match item {
        ItemExecution::TaskExecution(task) => {
            (&task.plan_execution, &task.item_id, task.execution_number)
        }
        ItemExecution::GroupExecution(group) => (
            &group.plan_execution,
            &group.item_id,
            group.execution_number,
        ),
    };
    Ok((execution::uuid(plan_execution)?, item_id.clone(), number))
}
