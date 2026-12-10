// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What section 7.4 reads of a `TASK_GROUP` definition at load, and what it
//! refuses there.

use openehr_proc::v1_7::task_planning::definition::concurrency_mode::ConcurrencyMode;
use openehr_proc::v1_7::task_planning::definition::execution_rule::ExecutionRule;
use openehr_proc::v1_7::task_planning::definition::execution_type::ExecutionType;
use openehr_proc::v1_7::task_planning::definition::override_type::OverrideType;
use openehr_proc::v1_7::task_planning::definition::plan_item::PlanItem;
use openehr_proc::v1_7::task_planning::definition::task_group::TaskGroup;
use openehr_proc::v1_7::task_planning::definition::timer_wait::TimerWait;

use crate::group::{Choice, Kind, Mode, Override};
use crate::lifecycle::{Handler, NextStateRefusal, check_next_state};

/// A group definition as the executor runs it: its kind and the plan items
/// of each branch.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape<'a> {
    /// The group's kind.
    pub kind: Kind,
    /// Each branch's members, in order; a sequential group has one branch,
    /// and each member of a parallel `TASK_GROUP` is a branch of its own.
    pub branches: Vec<Vec<&'a PlanItem>>,
}

/// What the load reads of one task of a branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskFacts {
    /// Whether the task changes the care of the subject, by its declared
    /// action class.
    pub changes_care: bool,
    /// Whether a performer is able to cancel or abandon it.
    pub performer: bool,
}

/// Why a group definition refuses its artefact at load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadRefusal {
    /// A non-empty `execution_rules` (#137: "a Task Group that has an
    /// execution rule is not valid").
    #[error("a Task Group that has an execution rule is not valid")]
    ExecutionRules,
    /// An `execution_type` outside the PROC set.
    #[error("unknown execution_type {0:?}")]
    ExecutionType(String),
    /// A parallel group with no `concurrency_mode`, or one outside the set.
    #[error("a parallel group needs a concurrency_mode in the PROC set, not {0:?}")]
    ConcurrencyMode(Option<String>),
    /// A choice group whose `execution_type` is not `parallel` (§6.7.1).
    #[error("a choice group's execution_type is constrained to parallel")]
    ChoiceNotParallel,
    /// An `override_type` outside the PROC set.
    #[error("unknown override_type {0:?}")]
    OverrideType(String),
    /// The `success_action` of a `CHOICE_GROUP.timeout` names a state the
    /// table refuses (section 7.3).
    #[error("the choice group's timeout names a refused next state: {0}")]
    TimeoutNextState(NextStateRefusal),
    /// A `prohibited` or unset choice group whose branch holds a task that
    /// changes care with no performer able to cancel or abandon it (#112).
    #[error(
        "a prohibited choice group holds a care-changing task with no performer at branch {branch}"
    )]
    ProhibitedUnattended {
        /// The branch.
        branch: usize,
    },
}

/// Reads `group` into its [`Shape`], asking `facts` about each task of a
/// choice group's branches, at any depth.
///
/// # Errors
///
/// A [`LoadRefusal`] for an execution rule, an `execution_type`,
/// `concurrency_mode` or `override_type` outside the PROC set, a parallel
/// group with no `concurrency_mode`, a choice group not `parallel`, a
/// `CHOICE_GROUP.timeout` naming a refused next state, and a `prohibited` or
/// unset choice group holding a care-changing task no performer can end.
pub fn shape(
    group: &TaskGroup,
    facts: impl Fn(&PlanItem) -> TaskFacts,
) -> Result<Shape<'_>, LoadRefusal> {
    let shape = match group {
        TaskGroup::TaskGroup(g) => {
            rules(g.execution_rules.as_deref())?;
            let members = items(g.members.as_deref());
            if execution(g.execution_type.as_ref())? {
                Shape {
                    kind: Kind::Parallel(mode(g.concurrency_mode.as_ref())?),
                    branches: members.into_iter().map(|m| vec![m]).collect(),
                }
            } else {
                Shape {
                    kind: Kind::Sequential,
                    branches: vec![members],
                }
            }
        }
        TaskGroup::AdhocBranch(b) => {
            sequential(b.execution_rules.as_deref(), b.members.as_deref())?
        }
        TaskGroup::ConditionBranch(b) => {
            sequential(b.execution_rules.as_deref(), b.members.as_deref())?
        }
        TaskGroup::DecisionBranch(b) => {
            sequential(b.execution_rules.as_deref(), b.members.as_deref())?
        }
        TaskGroup::EventBranch(b) => {
            sequential(b.execution_rules.as_deref(), b.members.as_deref())?
        }
        TaskGroup::AdhocGroup(g) => choice(
            Choice::Adhoc,
            Head::of(
                g.execution_rules.as_deref(),
                g.execution_type.as_ref(),
                g.override_type.as_ref(),
                g.timeout.as_ref(),
            ),
            g.members
                .iter()
                .flatten()
                .map(|b| items(b.members.as_deref())),
        )?,
        TaskGroup::ConditionGroup(g) => choice(
            Choice::Condition,
            Head::of(
                g.execution_rules.as_deref(),
                g.execution_type.as_ref(),
                g.override_type.as_ref(),
                g.timeout.as_ref(),
            ),
            g.members
                .iter()
                .flatten()
                .map(|b| items(b.members.as_deref())),
        )?,
        TaskGroup::DecisionGroup(g) => choice(
            Choice::Decision,
            Head::of(
                g.execution_rules.as_deref(),
                g.execution_type.as_ref(),
                g.override_type.as_ref(),
                g.timeout.as_ref(),
            ),
            g.members
                .iter()
                .flatten()
                .map(|b| items(b.members.as_deref())),
        )?,
        TaskGroup::EventGroup(g) => choice(
            Choice::Event,
            Head::of(
                g.execution_rules.as_deref(),
                g.execution_type.as_ref(),
                g.override_type.as_ref(),
                g.timeout.as_ref(),
            ),
            g.members
                .iter()
                .flatten()
                .map(|b| items(b.members.as_deref())),
        )?,
    };
    if let Kind::Choice(_, Override::Prohibited) = shape.kind {
        for (b, branch) in shape.branches.iter().enumerate() {
            if branch.iter().any(|item| unattended(item, &facts)) {
                return Err(LoadRefusal::ProhibitedUnattended { branch: b });
            }
        }
    }
    Ok(shape)
}

/// The head attributes every choice group carries.
#[derive(Clone, Copy)]
struct Head<'a> {
    rules: Option<&'a [ExecutionRule]>,
    execution: Option<&'a ExecutionType>,
    policy: Option<&'a OverrideType>,
    timeout: Option<&'a TimerWait>,
}

impl<'a> Head<'a> {
    const fn of(
        rules: Option<&'a [ExecutionRule]>,
        execution: Option<&'a ExecutionType>,
        policy: Option<&'a OverrideType>,
        timeout: Option<&'a TimerWait>,
    ) -> Self {
        Self {
            rules,
            execution,
            policy,
            timeout,
        }
    }
}

fn choice<'a>(
    kind: Choice,
    head: Head<'_>,
    branches: impl Iterator<Item = Vec<&'a PlanItem>>,
) -> Result<Shape<'a>, LoadRefusal> {
    rules(head.rules)?;
    if !execution(head.execution)? {
        return Err(LoadRefusal::ChoiceNotParallel);
    }
    let policy = match head.policy {
        Some(OverrideType::Allowed) => Override::Allowed,
        Some(OverrideType::AllowedWithReason) => Override::AllowedWithReason,
        // NOTE: docs/architecture.md section 7.4, an unset override_type names no accepted override and reads as prohibited.
        Some(OverrideType::Prohibited) | None => Override::Prohibited,
        Some(OverrideType::Other(other)) => return Err(LoadRefusal::OverrideType(other.clone())),
    };
    if let Some(state) = head
        .timeout
        .and_then(|t| t.success_action.as_ref())
        .and_then(|a| a.receiver_thread_next_state)
    {
        check_next_state(Handler::ChoiceGroupTimeout, state)
            .map_err(LoadRefusal::TimeoutNextState)?;
    }
    Ok(Shape {
        kind: Kind::Choice(kind, policy),
        branches: branches.collect(),
    })
}

fn sequential<'a>(
    rules_: Option<&[ExecutionRule]>,
    members: Option<&'a [PlanItem]>,
) -> Result<Shape<'a>, LoadRefusal> {
    rules(rules_)?;
    Ok(Shape {
        kind: Kind::Sequential,
        branches: vec![items(members)],
    })
}

fn rules(rules: Option<&[ExecutionRule]>) -> Result<(), LoadRefusal> {
    match rules {
        Some(list) if !list.is_empty() => Err(LoadRefusal::ExecutionRules),
        _ => Ok(()),
    }
}

/// Whether the group is parallel; an absent `execution_type` is
/// `sequential` (§6.3).
fn execution(execution: Option<&ExecutionType>) -> Result<bool, LoadRefusal> {
    match execution {
        None | Some(ExecutionType::Sequential) => Ok(false),
        Some(ExecutionType::Parallel) => Ok(true),
        Some(ExecutionType::Other(other)) => Err(LoadRefusal::ExecutionType(other.clone())),
    }
}

fn mode(mode: Option<&ConcurrencyMode>) -> Result<Mode, LoadRefusal> {
    match mode {
        Some(ConcurrencyMode::AndAllPaths) => Ok(Mode::AndAllPaths),
        Some(ConcurrencyMode::XorOnePath) => Ok(Mode::XorOnePath),
        Some(ConcurrencyMode::OrFirstCompleted) => Ok(Mode::OrFirstCompleted),
        Some(ConcurrencyMode::OrAllStarted) => Ok(Mode::OrAllStarted),
        Some(ConcurrencyMode::Other(other)) => {
            Err(LoadRefusal::ConcurrencyMode(Some(other.clone())))
        }
        None => Err(LoadRefusal::ConcurrencyMode(None)),
    }
}

fn items(members: Option<&[PlanItem]>) -> Vec<&PlanItem> {
    members.unwrap_or_default().iter().collect()
}

/// Whether `item`, or a task inside it at any depth, changes care with no
/// performer able to end it.
fn unattended(item: &PlanItem, facts: &impl Fn(&PlanItem) -> TaskFacts) -> bool {
    match item {
        PlanItem::TaskGroup(group) => nested(group).iter().any(|i| unattended(i, facts)),
        task => {
            let f = facts(task);
            f.changes_care && !f.performer
        }
    }
}

fn nested(group: &TaskGroup) -> Vec<&PlanItem> {
    match group {
        TaskGroup::TaskGroup(g) => g.members.iter().flatten().collect(),
        TaskGroup::AdhocBranch(b) => b.members.iter().flatten().collect(),
        TaskGroup::ConditionBranch(b) => b.members.iter().flatten().collect(),
        TaskGroup::DecisionBranch(b) => b.members.iter().flatten().collect(),
        TaskGroup::EventBranch(b) => b.members.iter().flatten().collect(),
        TaskGroup::AdhocGroup(g) => g
            .members
            .iter()
            .flatten()
            .flat_map(|b| b.members.iter().flatten())
            .collect(),
        TaskGroup::ConditionGroup(g) => g
            .members
            .iter()
            .flatten()
            .flat_map(|b| b.members.iter().flatten())
            .collect(),
        TaskGroup::DecisionGroup(g) => g
            .members
            .iter()
            .flatten()
            .flat_map(|b| b.members.iter().flatten())
            .collect(),
        TaskGroup::EventGroup(g) => g
            .members
            .iter()
            .flatten()
            .flat_map(|b| b.members.iter().flatten())
            .collect(),
    }
}
