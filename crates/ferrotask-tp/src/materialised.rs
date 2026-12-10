// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's materialised runtime model: a work plan definition copied for
//! execution, each top-level task plan with its execution history root.
//!
//! TP §9.1 calls the materialised model neither normative nor complete, so
//! these are FerroTASK's own types, shaped by TP §8 and §9 and named as
//! FerroTASK types (`docs/architecture.md` section 4.1). No specification
//! governs their shape: our own design.

use openehr_proc::v1_7::task_planning::definition::task_plan::TaskPlan;
use openehr_proc::v1_7::task_planning::definition::work_plan::WorkPlan;
use openehr_proc::v1_7::task_planning::history::task_plan_execution_history::TaskPlanExecutionHistory;

/// A work plan materialised from its definition (TP §8.1.1).
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialisedWorkPlan {
    definition: WorkPlan,
    task_plans: Vec<MaterialisedTaskPlan>,
}

impl MaterialisedWorkPlan {
    /// Materialises `definition`: each top-level task plan is copied with a
    /// new, empty execution history root.
    #[must_use]
    pub fn new(definition: WorkPlan) -> Self {
        let task_plans = definition
            .top_level_plans
            .iter()
            .flatten()
            .cloned()
            .map(MaterialisedTaskPlan::new)
            .collect();
        Self {
            definition,
            task_plans,
        }
    }

    /// The work plan definition this plan was materialised from.
    #[must_use]
    pub fn definition(&self) -> &WorkPlan {
        &self.definition
    }

    /// The materialised top-level task plans, in definition order.
    #[must_use]
    pub fn task_plans(&self) -> &[MaterialisedTaskPlan] {
        &self.task_plans
    }
}

/// A task plan materialised for execution, carrying its execution history.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialisedTaskPlan {
    plan: TaskPlan,
}

impl MaterialisedTaskPlan {
    // NOTE: FerroTASK #117, TP §8.1.1, §10.1 and §10.2.1: materialisation creates the history root, a `TASK_PLAN_EXECUTION_HISTORY`, on `TASK_PLAN.execution_history`.
    fn new(mut plan: TaskPlan) -> Self {
        plan.execution_history = Some(TaskPlanExecutionHistory {
            task_events: None,
            plan_events: None,
        });
        Self { plan }
    }

    /// The task plan, its `execution_history` the root this materialisation
    /// created.
    #[must_use]
    pub fn plan(&self) -> &TaskPlan {
        &self.plan
    }
}
