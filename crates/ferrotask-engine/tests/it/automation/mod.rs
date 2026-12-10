// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The automation policy of `docs/architecture.md` section 10: the load
//! classification, the approval of classes and the enabling of a grant.
//! Every system, operation, plan and person here is invented.

mod approval;
mod gdl2;
mod load;

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::automation::class::{ActionClass, RmClass};
use ferrotask_engine::automation::load::{
    ExternalRef, LoadRefused, Operation, OutputDecl, PlanTasks, Sink, Systems,
};
use ferrotask_engine::automation::trigger::{Attendance, Trigger};

/// The invented system every configured operation lives on.
pub(crate) const SYSTEM: &str = "lab.test";

/// A `systems` snapshot over fixed operations and endpoints.
#[derive(Debug, Clone, Default)]
pub(crate) struct FixedSystems {
    pub(crate) operations: BTreeMap<(String, String), Operation>,
    pub(crate) endpoints: BTreeSet<ExternalRef>,
}

impl FixedSystems {
    /// Declares the operation `call` on [`SYSTEM`] with `class`.
    pub(crate) fn with(mut self, call: &str, class: ActionClass) -> Self {
        self.operations.insert(
            (SYSTEM.to_owned(), call.to_owned()),
            Operation {
                class,
                signature: format!("{call}(order_id: String)"),
            },
        );
        self
    }
}

impl Systems for FixedSystems {
    fn operation(&self, system_id: &str, call_name: &str) -> Option<Operation> {
        self.operations
            .get(&(system_id.to_owned(), call_name.to_owned()))
            .cloned()
    }

    fn endpoint(&self, organisation: &ExternalRef) -> bool {
        self.endpoints.contains(organisation)
    }
}

/// The task definitions of fixed plan artefacts.
#[derive(Debug, Clone, Default)]
pub(crate) struct FixedPlans(pub(crate) BTreeSet<(String, String)>);

impl FixedPlans {
    /// One plan, `plan.test`, with one task, `task.review`.
    pub(crate) fn one() -> Self {
        Self(BTreeSet::from([(
            "plan.test".to_owned(),
            "task.review".to_owned(),
        )]))
    }
}

impl PlanTasks for FixedPlans {
    fn defines(&self, plan: &str, task: &str) -> bool {
        self.0.contains(&(plan.to_owned(), task.to_owned()))
    }
}

/// An unattended output of `class` committed as `rm`, on a workflow trigger.
pub(crate) fn unattended(class: ActionClass, rm: RmClass) -> OutputDecl {
    OutputDecl {
        id: "gt0002".to_owned(),
        path: "definition/data_bindings/gt0002".to_owned(),
        declared: Some(class.as_str().to_owned()),
        sink: Sink::Cdr(Some(rm)),
        count: false,
        attendance: Attendance::Unattended,
        trigger: Trigger::Workflow,
    }
}

/// Returns the refusals of a refused load, panicking on anything else.
pub(crate) fn refused<T: std::fmt::Debug>(
    result: Result<T, LoadRefused>,
) -> Vec<ferrotask_engine::automation::load::LoadRefusal> {
    match result {
        Err(refused) => refused.refusals,
        Ok(other) => panic!("expected a refusal, got {other:?}"),
    }
}
