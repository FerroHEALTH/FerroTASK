// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The conditions a watched variable's new value re-evaluates.
//!
//! PROC 2.0.0 draft, "Data requirements and change detection": "On a
//! matching change it reads the variable again through its populating
//! call, records a `CONTEXT_EVENT`, and re-evaluates only the conditions
//! that read it".
//!
//! The caller holds what is armed: the state triggers, the open exits, the
//! waiting choices and preconditions and the pending `until_condition`s,
//! each as an [`Armed`] condition under a key of its own. [`reevaluate`]
//! evaluates those that read the variable read again, and no other.

use crate::condition::compile::{Condition, EvaluationError};
use crate::condition::context::{ContextError, PlanContext, VariableName};
use crate::condition::values::ContextValues;

/// One armed condition, under the key the caller acts on it by.
#[derive(Debug, Clone, Copy)]
pub struct Armed<'c, K> {
    /// The caller's key: the trigger, exit, choice or wait it belongs to.
    pub key: K,
    /// The condition, a Boolean context expression.
    pub condition: &'c Condition,
}

/// What one re-evaluation gave.
#[derive(Debug)]
pub struct Verdict<K> {
    /// The armed condition's key.
    pub key: K,
    /// Whether it holds: `Some(true)`, `Some(false)`, or `None` when it is
    /// unknown; or why it could not be evaluated.
    pub holds: Result<Option<bool>, EvaluationError>,
}

/// Re-evaluates, over `values`, each of `armed` that reads `variable`
/// itself or through a context expression of `context`, in the order
/// given.
///
/// # Errors
///
/// Returns [`ContextError`] when `variable` is no variable name.
pub fn reevaluate<K: Clone>(
    armed: &[Armed<'_, K>],
    variable: &str,
    context: &PlanContext,
    values: &ContextValues<'_>,
) -> Result<Vec<Verdict<K>>, ContextError> {
    let variable = VariableName::new(variable)?;
    Ok(armed
        .iter()
        .filter(|one| context.reads(one.condition, &variable))
        .map(|one| Verdict {
            key: one.key.clone(),
            holds: one.condition.holds(values),
        })
        .collect())
}
