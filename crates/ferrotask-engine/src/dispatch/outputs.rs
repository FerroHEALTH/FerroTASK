// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The outputs a completing callback reports, bound through the call's
//! `output_map` (PROC 2.0.0 draft, `SYSTEM_CALL`, `PARAMETER_MAPPING` and
//! `RECORD_EVENT`; `docs/architecture.md` section 7.6).
//!
//! [`bind`] refuses an output the operation does not declare, then sets
//! each mapped variable: to the reported value, held as the variable's
//! type, or to `unknown` when the callback left the output out, as a
//! decision call's missing output is. Each set records a `RECORD_EVENT`;
//! no value enters the history.

use std::collections::BTreeSet;

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;

use super::Values;
use crate::condition::context::{PlanContext, PlanContextError};
use crate::condition::values::{ContextValues, ValueError};
use crate::history::{self, EventRefusal, Header, Pending};
use ferrotask_operator_api::settings::schema::Parameter;

/// Outputs a callback cannot bind; nothing is set.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OutputError {
    /// The operation declares no output of this name.
    #[error("the operation declares no output {output}")]
    Undeclared {
        /// The reported output's name.
        output: String,
    },
    /// The plan context cannot be built.
    #[error("the plan context cannot be built")]
    Context(#[source] PlanContextError),
    /// A reported value is no JSON.
    #[error("the output {output} is no JSON")]
    Json {
        /// The reported output's name.
        output: String,
        /// Why.
        #[source]
        source: serde_json::Error,
    },
    /// A reported value cannot be held as its variable's type.
    #[error("the output {output} cannot be held by its variable")]
    Value {
        /// The reported output's name.
        output: String,
        /// Why.
        #[source]
        source: ValueError,
    },
    /// The history model refuses a value's event.
    #[error(transparent)]
    Event(EventRefusal),
}

/// The values a callback sets, with their events in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    /// The context values to write.
    pub values: Vec<ContextValue>,
    /// One `RECORD_EVENT` per value.
    pub events: Vec<Pending>,
}

/// Binds `reported`, the outputs of `call` its callback reported, to the
/// variables of its `output_map` over the context of `plan`, for the work
/// plan execution `execution`, under `header`.
///
/// # Errors
///
/// Returns [`OutputError::Undeclared`] for an output `declared` lacks, and
/// another [`OutputError`] for a value its variable cannot hold.
#[expect(
    clippy::disallowed_types,
    reason = "a CONTEXT_VALUE holds its value as JSON, the wire seam of the generated model"
)]
pub fn bind(
    plan: &WorkPlan,
    call: &SystemCall,
    (reported, declared): (&Values, &[Parameter]),
    execution: &HierObjectId,
    header: &Header,
) -> Result<Bound, OutputError> {
    let names: BTreeSet<&str> = declared.iter().map(|output| output.name.as_str()).collect();
    if let Some(output) = reported
        .values()
        .keys()
        .find(|output| !names.contains(output.as_str()))
    {
        return Err(OutputError::Undeclared {
            output: output.clone(),
        });
    }
    let context = PlanContext::of(plan).map_err(OutputError::Context)?;
    let mut bound = Bound {
        values: Vec::new(),
        events: Vec::new(),
    };
    for mapping in call.output_map.iter().flatten() {
        let Some(variable) = &mapping.variable else {
            continue;
        };
        let output = || mapping.parameter.clone();
        let (state, value) = match reported.values().get(&mapping.parameter) {
            Some(raw) => {
                let json: serde_json::Value =
                    serde_json::from_str(raw.get()).map_err(|source| OutputError::Json {
                        output: output(),
                        source,
                    })?;
                ContextValues::new(&context)
                    .set_json(variable, &json)
                    .map_err(|source| OutputError::Value {
                        output: output(),
                        source,
                    })?;
                (ValueState::Present, Some(Box::new(json)))
            }
            // NOTE: PROC 2.0.0 draft, decision tasks, `completed`: each mapped output sets its variable with its state, so one left out is unknown.
            None => (ValueState::Unknown, None),
        };
        let value = ContextValue {
            uid: history::value_uid(execution, None, variable),
            work_plan_execution: execution.clone(),
            variable: variable.clone(),
            scope: None,
            state,
            value,
            as_of: header.time().clone(),
            source: None,
        };
        bound
            .events
            .push(history::value_set(header.clone(), &value).map_err(OutputError::Event)?);
        bound.values.push(value);
    }
    Ok(bound)
}
