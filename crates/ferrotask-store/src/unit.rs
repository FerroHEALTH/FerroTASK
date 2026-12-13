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
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Stored, Write, item_head};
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

    /// The definition `execution_id` runs: the kept state's, or read alone
    /// when no state of it is kept.
    pub(crate) async fn definition(
        &mut self,
        execution_id: Uuid,
    ) -> Result<Arc<WorkPlan>, ExecutorError> {
        if let Some(kept) = self
            .kept
            .as_ref()
            .filter(|kept| kept.state.work_plan.execution_id == execution_id)
        {
            return Ok(Arc::clone(&kept.state.definition));
        }
        let definition = crate::rearm::definition(self.conn, execution_id)
            .await
            .map_err(|error| ExecutorError::Read(Box::new(error)))?;
        Ok(Arc::new(definition))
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
            put(&mut self.plans, execution_id, *plan, |plan| &plan.uid);
        }
        self.plans.sort_by(|a, b| {
            (&a.record.plan_id, a.record.execution_number)
                .cmp(&(&b.record.plan_id, b.record.execution_number))
        });
        for item in &change.items {
            put(&mut self.items, execution_id, *item, |item| {
                item_head(item).uid
            });
        }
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
    let (record, row_version) = match write {
        Write::New(record) => (record, 0),
        Write::Changed {
            record,
            row_version,
        } => (record, row_version.saturating_add(1)),
    };
    let stored = Stored {
        execution_id,
        record: record.clone(),
        row_version,
    };
    match records
        .iter_mut()
        .find(|other| uid(&other.record) == uid(record))
    {
        Some(slot) => *slot = stored,
        None => records.push(stored),
    }
}
