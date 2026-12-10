// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's materialised runtime model: a work plan definition copied for
//! execution, each top-level task plan with its execution history root.
//!
//! TP §9.1 calls the materialised model neither normative nor complete, so
//! these are FerroTASK's own types, shaped by TP §8 and §9 and named as
//! FerroTASK types (`docs/architecture.md` section 4.1). No specification
//! governs their shape: our own design.

use std::collections::BTreeMap;
use std::fmt;

use openehr_proc::v1_7::task_planning::definition::task_plan::TaskPlan;
use openehr_proc::v1_7::task_planning::definition::work_plan::WorkPlan;
use openehr_proc::v1_7::task_planning::history::task_plan_execution_history::TaskPlanExecutionHistory;

/// A work plan materialised from its definition (TP §8.1.1).
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialisedWorkPlan {
    definition: WorkPlan,
    task_plans: Vec<MaterialisedTaskPlan>,
    repeats: Repeats,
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
            repeats: Repeats::default(),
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

    /// How far each repeat section is unrolled.
    #[must_use]
    pub fn repeats(&self) -> &Repeats {
        &self.repeats
    }

    /// Returns the definition beside the repeat sections, so a caller can
    /// walk the one while it unrolls the other.
    pub fn split_mut(&mut self) -> (&WorkPlan, &mut Repeats) {
        (&self.definition, &mut self.repeats)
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

/// How many iterations of each repeat section are unrolled (TP §8.1.1).
///
/// TP §8.1.1 unrolls a repeatable section "into literal copies"; each copy
/// is the section's definition item at its own [`ItemPath`], so the record
/// keeps the count per section and the copies share the definition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repeats(BTreeMap<ItemPath, u32>);

impl Repeats {
    /// Returns how many iterations of the section at `section` are unrolled.
    #[must_use]
    pub fn unrolled(&self, section: &ItemPath) -> u32 {
        self.0.get(section).copied().unwrap_or(0)
    }

    /// Unrolls the section at `section` to `iterations`; an iteration once
    /// unrolled is never taken back.
    pub fn unroll_to(&mut self, section: &ItemPath, iterations: u32) {
        if iterations > self.unrolled(section) {
            self.0.insert(section.clone(), iterations);
        }
    }
}

/// The place of a plan item in a materialised work plan, with the iteration
/// of every repeat section on the way to it.
///
/// A path is the index of the top-level task plan, then the index of each
/// member down the definition tree. A step into an iteration of a repeat
/// section names it after an `@`, as TP §6.8 writes a cycle (`name@n`), so
/// each unrolled copy of one definition item has its own path. No
/// specification governs the form: our own design.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemPath(Vec<Step>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Step {
    index: u32,
    iteration: Option<u32>,
}

impl ItemPath {
    /// Returns the path of top-level task plan `index`'s definition group.
    #[must_use]
    pub fn task_plan(index: u32) -> Self {
        Self(vec![Step {
            index,
            iteration: None,
        }])
    }

    /// Returns the path of member `index` of the item at this path.
    #[must_use]
    pub fn member(&self, index: u32) -> Self {
        let mut steps = self.0.clone();
        steps.push(Step {
            index,
            iteration: None,
        });
        Self(steps)
    }

    /// Returns the path of iteration `iteration` of the repeat section at
    /// this path.
    #[must_use]
    pub fn iteration(&self, iteration: u32) -> Self {
        let mut steps = self.0.clone();
        if let Some(last) = steps.last_mut() {
            last.iteration = Some(iteration);
        }
        Self(steps)
    }

    /// Returns the index of the top-level task plan the path lies in.
    #[must_use]
    pub fn task_plan_index(&self) -> u32 {
        self.0.first().map_or(0, |step| step.index)
    }
}

impl fmt::Display for ItemPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, step) in self.0.iter().enumerate() {
            if at > 0 {
                f.write_str("/")?;
            }
            write!(f, "{}", step.index)?;
            if let Some(iteration) = step.iteration {
                write!(f, "@{iteration}")?;
            }
        }
        Ok(())
    }
}
