// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Reading an `EXTERNAL_VARIABLE` through its populating call (PROC 2.0.0
//! draft, the `EXTERNAL_VARIABLE`, `QUERY_CALL` and `SYSTEM_CALL`
//! classes).
//!
//! [`populate`] makes the variable's `QUERY_CALL` through the [`CdrPort`]
//! or its non-decision `SYSTEM_CALL` through the [`SystemCaller`] port,
//! takes the call's output the variable's `output` names, and returns the
//! `CONTEXT_VALUE` it becomes with the `RECORD_EVENT` that records it. A
//! `QUERY_CALL` runs the stored query it names at its version, with the AQL
//! parameter `ehr_id` bound to the EHR the value is read against and the
//! others from `input_map`; its outputs are the result's columns by alias.
//! A call that is refused or fails returns its port's error and no value,
//! so the value stored before stays as it was. A variable a `DECISION_CALL`
//! populates is read through [`crate::dispatch::decision`] instead.

use std::collections::BTreeMap;

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_proc::draft::proc_2_0::definition::query_call::QueryCall;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use serde_json::value::RawValue;

use crate::cdr::{CdrPort, EhrId, Parameter, Query, QueryRequest, Rows};
use crate::history::{self, EventRefusal, Header, Pending};
use crate::system_call::{self, BuiltIn, SystemCaller, SystemRequest};

/// The AQL parameter a `QUERY_CALL` binds to the EHR the value is read
/// against.
pub const EHR_PARAMETER: &str = "ehr_id";

/// One read of an external variable.
#[derive(Debug, Clone)]
pub struct Read<'a> {
    /// The variable, as the definition states it.
    pub variable: &'a ExternalVariable,
    /// The work plan execution the value belongs to.
    pub work_plan_execution: &'a HierObjectId,
    /// The item execution the value belongs to, when it is not the whole
    /// execution's (`CONTEXT_VALUE.scope`).
    pub scope: Option<&'a HierObjectId>,
    /// The EHR the value is read against: the execution's `ehr_id`, or in
    /// a group-subject execution the focused item execution's.
    pub ehr: &'a EhrId,
    /// One canonical JSON value per `input_map` member, by its
    /// `parameter`, the caller having evaluated each expression and left
    /// out each absent or unknown one.
    pub inputs: &'a BTreeMap<String, Box<RawValue>>,
    /// The value the variable holds in its scope, when it has been read
    /// before.
    pub previous: Option<&'a ContextValue>,
    /// The header of the event, whose time is the read's `as_of`.
    pub header: &'a Header,
}

/// What a read gives: the value to store and the event that records it.
#[derive(Debug)]
pub struct Populated {
    /// The variable's new `CONTEXT_VALUE`.
    pub value: ContextValue,
    /// Its event, which never holds the value.
    pub event: Pending,
}

/// A read that set no value: the variable keeps the value it had.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PopulateError<Q, S>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    /// The populating call is a `DECISION_CALL`, which
    /// [`crate::dispatch::decision`] makes.
    #[error("a decision call populates the variable")]
    DecisionCall,
    /// The `SYSTEM_CALL` names a built-in system, which runs no operation
    /// of its own: a stored query is a `QUERY_CALL`.
    #[error("the system call names the built-in system {0}")]
    BuiltIn(&'static str),
    /// An input of a `QUERY_CALL` is no AQL parameter value: a string, an
    /// integer, a real or a boolean.
    #[error("the input {parameter} is no AQL parameter value")]
    Parameter {
        /// The input's name.
        parameter: String,
    },
    /// `input_map` binds the parameter the engine binds to the EHR.
    #[error("input_map binds the parameter {EHR_PARAMETER}, which the engine binds")]
    EhrBound,
    /// The CDR refused or failed the query; its error carries the
    /// upstream status.
    #[error("the CDR did not answer the stored query")]
    Query(#[source] Q),
    /// The system refused or failed the call; its error carries the
    /// upstream status.
    #[error("the system did not answer the call")]
    System(#[source] S),
    /// The stored query selected more rows than a `QUERY_CALL` reads
    /// whole.
    #[error("the stored query selects more than {} rows", crate::cdr::PAGE_ROWS - 1)]
    TooManyRows,
    /// The result set has no column the variable's `output` names.
    #[error("the result has no column {output}")]
    NoColumn {
        /// The output.
        output: String,
    },
    /// A value the call returned is no JSON.
    #[error("a value the call returned does not read")]
    Value(#[source] serde_json::Error),
    /// The history model refuses the value's event.
    #[error(transparent)]
    Event(EventRefusal),
}

/// Reads `read.variable` through its populating call, a `QUERY_CALL` on
/// `cdr` or a non-decision `SYSTEM_CALL` on `systems`.
///
/// The value's state follows the CDS 3.0.0 draft's rule for a
/// requirement's rows (master06, "The retrieve", step 8): a variable of a
/// `List` type takes the output of every row in order, present and empty
/// when there is none; any other takes the output of its one row, absent
/// with no row and unknown with more than one. A `null` output is absent.
/// The event is `populated` for the first read, `refreshed` for a later
/// one and `became_unknown` when the value is unknown.
///
/// # Errors
///
/// Returns the [`PopulateError`] of a call that set no value: refused or
/// failed upstream, or answered with no output the variable names.
pub async fn populate<C, S>(
    read: &Read<'_>,
    cdr: &C,
    systems: &S,
) -> Result<Populated, PopulateError<C::Error, S::Error>>
where
    C: CdrPort + Sync,
    S: SystemCaller + Sync,
{
    let variable = read.variable;
    let (state, value) = match &variable.populating_call {
        Call::QueryCall(call) => {
            let rows = cdr
                .query(&query_request(call, read)?)
                .await
                .map_err(PopulateError::Query)?;
            // NOTE: no specification governs this: our own design; a plan's stored query has no order to page by, so a full page is refused, never read as the whole.
            if u32::try_from(rows.rows.len()).map_or(true, |n| n >= crate::cdr::PAGE_ROWS) {
                return Err(PopulateError::TooManyRows);
            }
            column(&rows, &variable.output, is_list(&variable.r#type))?
        }
        Call::SystemCall(call) => {
            let answer = systems
                .call(&system_request(call, read)?)
                .await
                .map_err(PopulateError::System)?;
            match answer.outputs.get(&variable.output) {
                Some(output) => one(Some(output.as_ref()))?,
                None => (ValueState::Absent, None),
            }
        }
        Call::DecisionCall(_) => {
            return Err(PopulateError::DecisionCall);
        }
    };
    let value = ContextValue {
        uid: history::value_uid(read.work_plan_execution, read.scope, &variable.name),
        work_plan_execution: read.work_plan_execution.clone(),
        variable: variable.name.clone(),
        scope: read.scope.cloned(),
        state,
        value: value.map(Box::new),
        as_of: read.header.time().clone(),
        source: None,
    };
    let event = history::value_set(read.header.clone(), &value).map_err(PopulateError::Event)?;
    Ok(Populated { value, event })
}

/// The request that runs a `QUERY_CALL` for `read`.
fn query_request<Q, S>(
    call: &QueryCall,
    read: &Read<'_>,
) -> Result<QueryRequest, PopulateError<Q, S>>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    let mut request = QueryRequest::new(Query::new(
        call.query_name.clone(),
        call.query_version.clone(),
    ));
    request.ehr = Some(read.ehr.clone());
    for (name, value) in read.inputs {
        if name == EHR_PARAMETER {
            return Err(PopulateError::EhrBound);
        }
        let parameter = parameter(value).ok_or_else(|| PopulateError::Parameter {
            parameter: name.clone(),
        })?;
        request.parameters.insert(name.clone(), parameter);
    }
    request.parameters.insert(
        EHR_PARAMETER.to_owned(),
        Parameter::Text(read.ehr.as_str().to_owned()),
    );
    request.fetch = Some(crate::cdr::PAGE_ROWS);
    Ok(request)
}

/// The request that makes a non-decision `SYSTEM_CALL` for `read`, its
/// inputs passed under the signature's names.
fn system_request<Q, S>(
    call: &SystemCall,
    read: &Read<'_>,
) -> Result<SystemRequest, PopulateError<Q, S>>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    let system = system_call::service(call);
    if let Some(BuiltIn::CdrAql) = BuiltIn::named(system) {
        return Err(PopulateError::BuiltIn(system_call::CDR_AQL));
    }
    Ok(SystemRequest {
        system: system.to_owned(),
        operation: call.operation.clone(),
        inputs: read.inputs.clone(),
    })
}

/// The AQL parameter value a canonical JSON input gives, if it is one.
fn parameter(value: &RawValue) -> Option<Parameter> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Primitive {
        Boolean(bool),
        Integer(i64),
        Real(f64),
        Text(String),
    }
    // NOTE: no specification governs this: our own design; a value that is no primitive has no
    // AQL parameter form, which the caller refuses.
    Some(match serde_json::from_str(value.get()).ok()? {
        Primitive::Boolean(b) => Parameter::Boolean(b),
        Primitive::Integer(i) => Parameter::Integer(i),
        Primitive::Real(r) => Parameter::Real(r),
        Primitive::Text(t) => Parameter::Text(t),
    })
}

/// Whether a BMM type name is a `List`.
fn is_list(type_name: &str) -> bool {
    type_name.starts_with("List<")
}

/// The state and value the column `output` of `rows` gives.
#[expect(
    clippy::disallowed_types,
    reason = "CONTEXT_VALUE.value is the generated model's open Any slot, filled from the CDR's canonical JSON"
)]
fn column<Q, S>(
    rows: &Rows,
    output: &str,
    list: bool,
) -> Result<(ValueState, Option<serde_json::Value>), PopulateError<Q, S>>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    let index = rows
        .columns
        .iter()
        .position(|column| column.name == output)
        .ok_or_else(|| PopulateError::NoColumn {
            output: output.to_owned(),
        })?;
    let cells: Vec<&RawValue> = rows
        .rows
        .iter()
        .filter_map(|row| row.get(index).map(AsRef::as_ref))
        .collect();
    if list {
        let mut values = Vec::with_capacity(cells.len());
        for cell in cells {
            let value: serde_json::Value =
                serde_json::from_str(cell.get()).map_err(PopulateError::Value)?;
            if !value.is_null() {
                values.push(value);
            }
        }
        return Ok((ValueState::Present, Some(serde_json::Value::Array(values))));
    }
    match cells.as_slice() {
        [] => Ok((ValueState::Absent, None)),
        [cell] => one(Some(*cell)),
        // NOTE: CDS 3.0.0 draft master06 "The retrieve" step 8; more than one row for one value is unknown (ambiguous).
        _ => Ok((ValueState::Unknown, None)),
    }
}

/// The state and value one returned output gives: absent for none or
/// `null`, present otherwise.
#[expect(
    clippy::disallowed_types,
    reason = "CONTEXT_VALUE.value is the generated model's open Any slot, filled from the call's canonical JSON"
)]
fn one<Q, S>(
    output: Option<&RawValue>,
) -> Result<(ValueState, Option<serde_json::Value>), PopulateError<Q, S>>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    let Some(output) = output else {
        return Ok((ValueState::Absent, None));
    };
    let value: serde_json::Value =
        serde_json::from_str(output.get()).map_err(PopulateError::Value)?;
    Ok(if value.is_null() {
        (ValueState::Absent, None)
    } else {
        (ValueState::Present, Some(value))
    })
}
