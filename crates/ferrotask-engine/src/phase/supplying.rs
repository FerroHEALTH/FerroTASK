// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The parameters an execution is created or updated with, checked against
//! the ones its definition declares.

use super::{CreateError, Supplied};
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::parameter_variable::ParameterVariable;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;

use crate::execution::Act;
use crate::history;

/// Checks `supplied` against the definition's parameters and returns the
/// optional ones left to their `default`.
pub(super) fn parameters(
    plan: &WorkPlan,
    supplied: &[Supplied],
) -> Result<Vec<String>, CreateError> {
    let declared = declared(plan);
    check_supplied(&declared, supplied)?;
    let mut defaults = Vec::new();
    for parameter in declared {
        if supplied.iter().any(|given| given.name == parameter.name) {
            continue;
        }
        if parameter.is_mandatory == Some(true) {
            return Err(CreateError::Missing(parameter.name.clone()));
        }
        if parameter.default.is_some() {
            defaults.push(parameter.name.clone());
        }
    }
    Ok(defaults)
}

/// The parameters a definition declares.
pub(super) fn declared(plan: &WorkPlan) -> Vec<&ParameterVariable> {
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
pub(super) fn check_supplied(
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

/// The parameter values `supplied` as the context values of `execution`,
/// set by `act`.
pub(super) fn supplied_values(
    execution: &WorkPlanExecution,
    supplied: &[Supplied],
    act: &Act<'_>,
) -> Vec<ContextValue> {
    supplied
        .iter()
        .map(|supplied| ContextValue {
            uid: history::value_uid(&execution.uid, None, &supplied.name),
            work_plan_execution: execution.uid.clone(),
            variable: supplied.name.clone(),
            scope: None,
            state: ValueState::Present,
            value: Some(Box::new(supplied.value.clone())),
            as_of: act.at.clone(),
            source: None,
        })
        .collect()
}
