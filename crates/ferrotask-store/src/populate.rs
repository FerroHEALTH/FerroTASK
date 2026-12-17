// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An external variable read through its populating call and stored
//! (PROC 2.0.0 draft, the `EXTERNAL_VARIABLE` and `CONTEXT_VALUE`
//! classes).
//!
//! [`populate`] reads the EHR the value is read against, the work plan
//! execution's `ehr_id` or the scoping item execution's, the value the
//! variable holds, and the values a `QUERY_CALL`'s `input_map` evaluates
//! over in the variable's scope; makes the call through
//! [`ferrotask_engine::populate::populate`] with no transaction open; and
//! stores the value with its `RECORD_EVENT` through [`execution::write()`],
//! sealed under the subject's key for an individual. A call that sets no
//! value writes nothing, so the stored value stays as it was. No
//! specification governs the transaction boundaries: our own design.

use std::collections::BTreeMap;

use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::dispatch::arguments::{self, ArgumentError};
use ferrotask_engine::history::{Attribution, Header};
use ferrotask_engine::populate::Read;
use ferrotask_engine::system_call::SystemCaller;
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use serde_json::value::RawValue;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError};
use crate::history::Head;
use crate::transition::Recording;
use crate::unit::Unit;

/// One external variable to read and store.
#[derive(Debug, Clone, Copy)]
pub struct Populating<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The variable, as the definition states it.
    pub variable: &'a ExternalVariable,
    /// The item execution the value belongs to and whose `ehr_id` it is
    /// read against; `None` for the execution's own value and `ehr_id`.
    pub scope: Option<Uuid>,
    /// The instant of the read, from the clock port.
    pub now: &'a ZonedDateTime,
}

/// A read stored.
#[derive(Debug)]
pub struct Stored {
    /// The value as it is now stored.
    pub value: ContextValue,
    /// The history head after its `RECORD_EVENT`.
    pub head: Head,
}

/// A read that stored no value; the stored value stays as it was.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PopulateError<Q, S>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    /// The execution, its scope or its values could not be read.
    #[error("the execution could not be read")]
    Read(#[source] ExecutionError),
    /// Neither the scope nor the execution names an EHR to read against.
    #[error("no EHR to read the value against")]
    NoEhr,
    /// The execution's state, which the `input_map` evaluates over, could
    /// not be read.
    #[error("the execution's state could not be read")]
    State(#[source] Box<crate::executor::ExecutorError>),
    /// The call's `input_map` does not evaluate.
    #[error("the populating call's input_map does not evaluate")]
    Inputs(#[source] ArgumentError),
    /// The call set no value: refused, failed or answered without the
    /// output.
    #[error("the populating call set no value")]
    Call(#[source] ferrotask_engine::populate::PopulateError<Q, S>),
    /// The value and its event could not be written.
    #[error("the value was not written")]
    Write(#[source] ExecutionError),
    /// A transaction statement failed.
    #[error("a populate statement failed")]
    Store(#[from] sqlx::Error),
}

/// Reads `populating.variable` through its populating call on `cdr` or
/// `systems` and stores the value with its `RECORD_EVENT`.
///
/// # Errors
///
/// Returns [`PopulateError::Call`] for a call that set no value, carrying
/// the upstream failure, [`PopulateError::NoEhr`] when no EHR is named, and
/// another [`PopulateError`] when a read or the write fails. Nothing is
/// written in any of these cases.
pub async fn populate<C, S>(
    pool: &PgPool,
    cdr: &C,
    systems: &S,
    populating: &Populating<'_>,
    recording: Recording<'_>,
) -> Result<Stored, PopulateError<C::Error, S::Error>>
where
    C: CdrPort + Sync,
    S: SystemCaller + Sync,
{
    let read = prepare(pool, populating, recording).await?;
    let populated = call(&read, populating, cdr, systems).await?;
    let mut tx = pool.begin().await?;
    let stored = store(&mut tx, populating.execution_id, populated, recording).await?;
    tx.commit().await?;
    Ok(stored)
}

/// A value read again, written nowhere.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadAgain {
    /// The value the variable holds in the store.
    pub stored: Option<ContextValue>,
    /// The value the call gives now.
    pub fresh: ContextValue,
}

/// Reads the variable of `populating` again and writes nothing.
///
/// The populating call goes through `cdr` and `systems`, and its value
/// comes back beside the stored one: the worklist's re-check of a
/// background value under a user's own token (`docs/architecture.md`
/// section 11.3).
///
/// # Errors
///
/// Returns the [`PopulateError`] of [`populate`] for a read or call that
/// failed.
pub async fn read_again<C, S>(
    pool: &PgPool,
    cdr: &C,
    systems: &S,
    populating: &Populating<'_>,
    recording: Recording<'_>,
) -> Result<ReadAgain, PopulateError<C::Error, S::Error>>
where
    C: CdrPort + Sync,
    S: SystemCaller + Sync,
{
    let read = prepare(pool, populating, recording).await?;
    let populated = call(&read, populating, cdr, systems).await?;
    Ok(ReadAgain {
        stored: read.previous,
        fresh: populated.value,
    })
}

/// What a read needs from the store before its call.
pub(crate) struct Prepared {
    /// The work plan execution's uid.
    pub(crate) uid: HierObjectId,
    /// The item execution the value belongs to.
    pub(crate) scope: Option<HierObjectId>,
    /// The EHR the value is read against.
    pub(crate) ehr: EhrId,
    /// The value held before.
    pub(crate) previous: Option<ContextValue>,
    /// One canonical JSON value per `input_map` member that evaluates to
    /// a value, by its `parameter`.
    pub(crate) inputs: BTreeMap<String, Box<RawValue>>,
}

/// Reads the EHR the value of `populating` is read against and the value
/// it holds.
pub(crate) async fn prepare<Q, S>(
    pool: &PgPool,
    populating: &Populating<'_>,
    recording: Recording<'_>,
) -> Result<Prepared, PopulateError<Q, S>>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    let execution_id = populating.execution_id;
    let mut conn = pool.acquire().await?;
    let work_plan = execution::work_plan(&mut conn, execution_id, recording.subject)
        .await
        .map_err(PopulateError::Read)?;
    let (scope, ehr) = match populating.scope {
        Some(id) => {
            let item = execution::item(&mut conn, id, recording.keys())
                .await
                .map_err(PopulateError::Read)?;
            if item.execution_id != execution_id {
                return Err(PopulateError::Read(ExecutionError::Foreign));
            }
            let ehr = match &item.record {
                ItemExecution::TaskExecution(task) => task.ehr_id.clone(),
                ItemExecution::GroupExecution(group) => group.ehr_id.clone(),
            };
            (Some(HierObjectId::from(id)), ehr)
        }
        None => (None, work_plan.record.ehr_id.clone()),
    };
    let ehr = EhrId::new(ehr.ok_or(PopulateError::NoEhr)?.value());
    let stored = execution::values(&mut conn, execution_id, recording.subject)
        .await
        .map_err(PopulateError::Read)?;
    let previous = stored
        .iter()
        .find(|value| value.variable == populating.variable.name && value.scope == scope)
        .cloned();
    let mappings = match &populating.variable.populating_call {
        Call::QueryCall(call) => call.input_map.as_deref().unwrap_or_default(),
        Call::SystemCall(_) | Call::DecisionCall(_) => &[],
    };
    let mut inputs = BTreeMap::new();
    if !mappings.is_empty() {
        // NOTE: PROC 2.0.0 draft, "Data requirements and change detection": a variable is read through its populating call, whose input_map binds the query's parameters from the values its scope reads.
        let state = Unit::new(&mut conn)
            .state(execution_id, recording.subject)
            .await
            .map_err(|error| PopulateError::State(Box::new(error)))?;
        let values = crate::timing::read_by(&state, scope.as_ref(), &stored);
        let evaluated = arguments::evaluate(&state.definition, mappings, &values)
            .map_err(PopulateError::Inputs)?;
        for parameter in evaluated.parameters {
            let value = serde_json::value::to_raw_value(&parameter.value).map_err(|source| {
                PopulateError::Inputs(ArgumentError::Unwritable {
                    parameter: parameter.name.clone(),
                    source,
                })
            })?;
            inputs.insert(parameter.name, value);
        }
    }
    Ok(Prepared {
        uid: work_plan.record.uid,
        scope,
        ehr,
        previous,
        inputs,
    })
}

/// Makes the populating call of `populating` for `read`, with no
/// transaction open.
pub(crate) async fn call<C, S>(
    read: &Prepared,
    populating: &Populating<'_>,
    cdr: &C,
    systems: &S,
) -> Result<ferrotask_engine::populate::Populated, PopulateError<C::Error, S::Error>>
where
    C: CdrPort + Sync,
    S: SystemCaller + Sync,
{
    let header = Header::new(populating.now, Attribution::system());
    ferrotask_engine::populate::populate(
        &Read {
            variable: populating.variable,
            work_plan_execution: &read.uid,
            scope: read.scope.as_ref(),
            ehr: &read.ehr,
            inputs: &read.inputs,
            previous: read.previous.as_ref(),
            header: &header,
        },
        cdr,
        systems,
    )
    .await
    .map_err(PopulateError::Call)
}

/// Writes the value `populated` gives with its event in `tx`.
pub(crate) async fn store<Q, S>(
    tx: &mut PgConnection,
    execution_id: Uuid,
    populated: ferrotask_engine::populate::Populated,
    recording: Recording<'_>,
) -> Result<Stored, PopulateError<Q, S>>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    let head = execution::write(
        tx,
        execution_id,
        &Change {
            values: vec![&populated.value],
            ..Change::default()
        },
        vec![populated.event],
        recording,
    )
    .await
    .map_err(PopulateError::Write)?;
    Ok(Stored {
        value: populated.value,
        head,
    })
}
