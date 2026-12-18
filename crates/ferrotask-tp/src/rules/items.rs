// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The work plan's structure: identifiers, plan links, task plans, groups,
//! choices and discretionary items.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_operator_api::artefact::MoveKind;
use openehr_proc::draft::proc_2_0::definition::choice_branch::ChoiceBranch;
use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
use openehr_proc::draft::proc_2_0::definition::choice_kind::ChoiceKind;
use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::join_kind::JoinKind;
use openehr_proc::draft::proc_2_0::definition::override_policy::OverridePolicy;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::task_plan::TaskPlan;
use openehr_proc::draft::proc_2_0::definition::timeout_spec::TimeoutSpec;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

use crate::rules::{Checker, closed};

/// The attributes every `PLAN_ITEM` has.
#[derive(Clone, Copy)]
pub(super) struct Common<'i> {
    pub(super) id: &'i str,
    pub(super) start: Option<&'i StartSpec>,
    pub(super) exit: Option<&'i ExitSpec>,
    pub(super) repeat: Option<&'i RepeatSpec>,
    pub(super) timeout: Option<&'i TimeoutSpec>,
}

macro_rules! common {
    ($item:expr) => {
        Common {
            id: &$item.id,
            start: $item.start.as_deref(),
            exit: $item.exit.as_deref(),
            repeat: $item.repeat.as_deref(),
            timeout: $item.timeout.as_deref(),
        }
    };
}

pub(super) fn common(item: &PlanItem) -> Common<'_> {
    match item {
        PlanItem::ChoiceGroup(i) => common!(i),
        PlanItem::DecisionTask(i) => common!(i),
        PlanItem::ExternalRequestTask(i) => common!(i),
        PlanItem::HandOffTask(i) => common!(i),
        PlanItem::PerformableTask(i) => common!(i),
        PlanItem::SubPlanTask(i) => common!(i),
        PlanItem::SystemRequestTask(i) => common!(i),
        PlanItem::TaskGroup(i) => common!(i),
    }
}

/// The plan items directly below `item`, with the path segments that lead
/// to each.
fn children(item: &PlanItem) -> Vec<(Vec<String>, &PlanItem)> {
    match item {
        PlanItem::TaskGroup(group) => group_children(group),
        PlanItem::ChoiceGroup(choice) => choice
            .branches
            .iter()
            .enumerate()
            .map(|(i, branch)| {
                (
                    vec!["branches".to_owned(), i.to_string(), "body".to_owned()],
                    &*branch.body,
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn group_children(group: &TaskGroup) -> Vec<(Vec<String>, &PlanItem)> {
    let members = group
        .members
        .iter()
        .enumerate()
        .map(|(i, member)| (vec!["members".to_owned(), i.to_string()], member));
    let discretionary = group
        .discretionary_items
        .iter()
        .flatten()
        .enumerate()
        .map(|(i, d)| {
            (
                vec![
                    "discretionary_items".to_owned(),
                    i.to_string(),
                    "item".to_owned(),
                ],
                &*d.item,
            )
        });
    members.chain(discretionary).collect()
}

impl Checker<'_> {
    fn at_all<R>(&mut self, segments: &[String], f: impl FnOnce(&mut Self) -> R) -> R {
        match segments.split_first() {
            None => f(self),
            Some((first, rest)) => self.at(first, |checker| checker.at_all(rest, f)),
        }
    }

    /// The first pass over a work plan: every id once (`Inv_ids_unique`,
    /// `Inv_id_valid`), the plan of every item, and the plan links
    /// (`Inv_targets_resolve`, `Inv_no_link_cycle`, `Inv_top_level_exists`).
    pub(super) fn plan_structure(&mut self, plan: &WorkPlan) {
        closed!(
            self,
            "subject_kind",
            "SUBJECT_KIND",
            opt plan.subject_kind.as_ref(),
            SubjectKind
        );
        self.plan_ids = plan.plans.iter().map(|p| p.id.clone()).collect();
        let mut seen = BTreeSet::new();
        let mut links: BTreeMap<String, Vec<String>> = BTreeMap::new();
        self.at("plans", |checker| {
            for (index, task_plan) in plan.plans.iter().enumerate() {
                checker.at(index, |checker| {
                    checker.id("TASK_PLAN", &task_plan.id, &mut seen);
                    let mut targets = Vec::new();
                    checker.at("body", |checker| {
                        checker.collect_node(
                            common!(task_plan.body),
                            None,
                            &group_children(&task_plan.body),
                            &task_plan.id,
                            &mut seen,
                            &mut targets,
                        );
                    });
                    links.insert(task_plan.id.clone(), targets);
                });
            }
        });
        let targeted: BTreeSet<&String> = links.values().flatten().collect();
        if plan.plans.iter().all(|p| targeted.contains(&p.id)) {
            self.invariant("WORK_PLAN", "Inv_top_level_exists");
        }
        for (index, task_plan) in plan.plans.iter().enumerate() {
            if reaches(&links, &task_plan.id, &task_plan.id) {
                self.at("plans", |checker| {
                    checker.invariant_at(index, "WORK_PLAN", "Inv_no_link_cycle");
                });
            }
        }
    }

    fn id(&mut self, class: &'static str, id: &str, seen: &mut BTreeSet<String>) {
        let valid = id.starts_with(|c: char| c.is_ascii_alphabetic())
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            self.invariant_at("id", class, "Inv_id_valid");
        }
        if !seen.insert(id.to_owned()) {
            self.invariant_at("id", "WORK_PLAN", "Inv_ids_unique");
        }
    }

    fn collect(
        &mut self,
        item: &PlanItem,
        plan: &str,
        seen: &mut BTreeSet<String>,
        targets: &mut Vec<String>,
    ) {
        let target = match item {
            PlanItem::SubPlanTask(task) => Some(&task.target_plan),
            PlanItem::HandOffTask(task) => task.target_plan.as_ref(),
            _ => None,
        };
        self.collect_node(common(item), target, &children(item), plan, seen, targets);
        if let PlanItem::ChoiceGroup(choice) = item {
            for (i, branch) in choice.branches.iter().enumerate() {
                self.at_all(&["branches".to_owned(), i.to_string()], |checker| {
                    checker.id("CHOICE_BRANCH", &branch.id, seen);
                });
            }
        }
    }

    fn collect_node(
        &mut self,
        common: Common<'_>,
        target: Option<&String>,
        children: &[(Vec<String>, &PlanItem)],
        plan: &str,
        seen: &mut BTreeSet<String>,
        targets: &mut Vec<String>,
    ) {
        self.id("PLAN_ITEM", common.id, seen);
        self.item_plan.insert(common.id.to_owned(), plan.to_owned());
        if let Some(target) = target {
            if self.plan_ids.contains(target) {
                targets.push(target.clone());
            } else {
                self.invariant_at("target_plan", "WORK_PLAN", "Inv_targets_resolve");
            }
        }
        for (segments, child) in children {
            self.at_all(segments, |checker| {
                checker.collect(child, plan, seen, targets);
            });
        }
    }

    /// The second pass over one task plan.
    pub(super) fn task_plan(&mut self, plan: &TaskPlan) {
        let holder = plan.id.clone();
        if let Some(performer) = &plan.performer {
            self.at("performer", |checker| checker.performer(performer));
        }
        if let Some(start) = &plan.start {
            self.at("start", |checker| checker.start(start, &holder));
        }
        if let Some(exit) = &plan.exit {
            self.at("exit", |checker| checker.exit(exit, &holder));
        }
        if let Some(timeout) = &plan.timeout {
            self.at("timeout", |checker| checker.timeout(timeout));
        }
        self.at("body", |checker| {
            checker.node(common!(plan.body), false, |checker| {
                checker.task_group(&plan.body);
            });
        });
    }

    /// One plan item: its own invariants, its specifications, its children.
    pub(super) fn item(&mut self, item: &PlanItem) {
        let focus = Self::task_focus(item);
        self.node(common(item), focus, |checker| match item {
            PlanItem::TaskGroup(group) => checker.task_group(group),
            PlanItem::ChoiceGroup(choice) => checker.choice_group(choice),
            _ => checker.task(item),
        });
    }

    /// The part every plan item shares; `focus` is a task's own patient
    /// focus.
    fn node(&mut self, common: Common<'_>, focus: bool, body: impl FnOnce(&mut Self)) {
        let id = common.id.to_owned();
        let bound_before = self.bound.len();
        let focus_before = self.focused;
        if let Some(repeat) = common.repeat {
            self.at("repeat", |checker| checker.repeat(repeat, &id));
        }
        if focus {
            self.focused += 1;
        }
        if let Some(start) = common.start {
            self.at("start", |checker| checker.start(start, &id));
        }
        if let Some(exit) = common.exit {
            self.at("exit", |checker| checker.exit(exit, &id));
        }
        if let Some(timeout) = common.timeout {
            self.at("timeout", |checker| checker.timeout(timeout));
        }
        body(self);
        self.bound.truncate(bound_before);
        self.focused = focus_before;
    }

    fn task_group(&mut self, group: &TaskGroup) {
        closed!(
            self,
            "ordering",
            "GROUP_ORDERING",
            opt group.ordering.as_ref(),
            GroupOrdering
        );
        closed!(self, "join", "JOIN_KIND", opt group.join.as_ref(), JoinKind);
        let ordering = group.ordering.clone().unwrap_or(GroupOrdering::Sequential);
        let join = group.join.clone().unwrap_or(JoinKind::All);
        if ordering == GroupOrdering::Sequential && join != JoinKind::All {
            self.invariant_at("join", "TASK_GROUP", "Inv_sequential_join");
        }
        let count_valid = match (&join, group.join_count) {
            (JoinKind::Count, Some(n)) => {
                usize::try_from(n).is_ok_and(|n| n >= 1 && n <= group.members.len())
            }
            (JoinKind::Count, None) | (_, Some(_)) => false,
            (_, None) => true,
        };
        if !count_valid {
            self.invariant_at("join_count", "TASK_GROUP", "Inv_join_count");
        }
        self.at("members", |checker| {
            for (index, member) in group.members.iter().enumerate() {
                checker.at(index, |checker| checker.item(member));
            }
        });
        let Some(items) = &group.discretionary_items else {
            return;
        };
        self.at("discretionary_items", |checker| {
            for (index, d) in items.iter().enumerate() {
                checker.at(index, |checker| {
                    if d.max_additions.is_some_and(|n| n < 1) {
                        checker.invariant_at(
                            "max_additions",
                            "DISCRETIONARY_ITEM",
                            "Inv_max_additions",
                        );
                    }
                    if common_required(&d.item) != Some(false) {
                        checker.invariant_at("item", "DISCRETIONARY_ITEM", "Inv_not_required");
                    }
                    if let Some(applicability) = &d.applicability {
                        checker.at("applicability", |checker| {
                            checker.boolean_expression(applicability);
                        });
                    }
                    checker.at("item", |checker| checker.item(&d.item));
                });
            }
        });
    }

    /// `CHOICE_GROUP.Inv_branch_count` and `Inv_one_default` over `branches`.
    fn branch_count(&mut self, branches: &[ChoiceBranch]) {
        let count_valid =
            branches.len() >= 2 || branches.iter().all(|b| b.is_default != Some(true));
        if !count_valid {
            self.invariant_at("branches", "CHOICE_GROUP", "Inv_branch_count");
        }
        let defaults: Vec<usize> = branches
            .iter()
            .enumerate()
            .filter(|(_, b)| b.is_default == Some(true))
            .map(|(i, _)| i)
            .collect();
        if defaults.len() > 1 || defaults.first().is_some_and(|i| i + 1 != branches.len()) {
            self.invariant_at("branches", "CHOICE_GROUP", "Inv_one_default");
        }
    }

    fn choice_group(&mut self, choice: &ChoiceGroup) {
        closed!(
            self,
            "choice_kind",
            "CHOICE_KIND",
            choice.choice_kind,
            ChoiceKind
        );
        closed!(
            self,
            "override",
            "OVERRIDE_POLICY",
            opt choice.r#override.as_ref(),
            OverridePolicy
        );
        closed!(
            self,
            "confirmation",
            "CONFIRMATION_POLICY",
            opt choice.confirmation.as_ref(),
            ConfirmationPolicy
        );
        let branches = &choice.branches;
        self.branch_count(branches);
        if (choice.choice_kind == ChoiceKind::Value) != choice.selector.is_some() {
            self.invariant_at("selector", "CHOICE_GROUP", "Inv_value_kind");
        }
        let mut reads = BTreeSet::new();
        let selected = choice.selector.as_ref().map(|selector| {
            reads.extend(self.at("selector", |checker| {
                checker.context_expression(selector, None)
            }));
            expression_type(selector).unwrap_or("Any").to_owned()
        });
        for (index, branch) in branches.iter().enumerate() {
            let guards = (
                branch.condition.is_some(),
                branch.value_constraint.is_some(),
                branch.event.is_some(),
            );
            let is_default = branch.is_default == Some(true);
            let (class_invariant, holds) = match choice.choice_kind {
                ChoiceKind::Condition => (
                    "Inv_condition_kind",
                    is_default || guards == (true, false, false),
                ),
                ChoiceKind::Value => (
                    "Inv_value_kind",
                    is_default || guards == (false, true, false),
                ),
                ChoiceKind::Event => (
                    "Inv_event_kind",
                    !is_default && guards == (false, false, true),
                ),
                ChoiceKind::Performer | ChoiceKind::Other(_) => {
                    ("Inv_performer_kind", guards == (false, false, false))
                }
            };
            self.at("branches", |checker| {
                checker.at(index, |checker| {
                    if !holds {
                        checker.invariant("CHOICE_GROUP", class_invariant);
                    }
                    if let Some(condition) = &branch.condition {
                        reads.extend(
                            checker
                                .at("condition", |checker| checker.boolean_expression(condition)),
                        );
                    }
                    if let Some(constraint) = &branch.value_constraint {
                        // NOTE: PROC 2.0.0 draft, CHOICE_BRANCH.value_constraint:
                        // evaluated with `selected` bound to the selector's value.
                        let ty = selected.clone().unwrap_or_else(|| "Any".to_owned());
                        checker.bound.push(("selected".to_owned(), ty));
                        reads.extend(checker.at("value_constraint", |checker| {
                            checker.boolean_expression(constraint)
                        }));
                        checker.bound.pop();
                    }
                    if let Some(event) = &branch.event {
                        checker.confirming(
                            MoveKind::Choice,
                            choice.confirmation.as_ref(),
                            |checker| {
                                checker
                                    .at("event", |checker| checker.plan_event(event, &choice.id));
                            },
                        );
                    }
                    checker.at("body", |checker| checker.item(&branch.body));
                });
            });
        }
        self.confirmed(MoveKind::Choice, choice.confirmation.as_ref(), &reads);
    }
}

fn common_required(item: &PlanItem) -> Option<bool> {
    match item {
        PlanItem::ChoiceGroup(i) => i.required,
        PlanItem::DecisionTask(i) => i.required,
        PlanItem::ExternalRequestTask(i) => i.required,
        PlanItem::HandOffTask(i) => i.required,
        PlanItem::PerformableTask(i) => i.required,
        PlanItem::SubPlanTask(i) => i.required,
        PlanItem::SystemRequestTask(i) => i.required,
        PlanItem::TaskGroup(i) => i.required,
    }
}

/// The own `type` of a `CONTEXT_EXPRESSION`, present where its holder
/// leaves the type open.
pub(super) fn expression_type(
    expression: &openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression,
) -> Option<&str> {
    expression.r#type.as_deref()
}

/// Whether `to` is reachable from `from` through one or more links.
fn reaches(links: &BTreeMap<String, Vec<String>>, from: &str, to: &str) -> bool {
    let mut stack: Vec<&str> = links
        .get(from)
        .map_or_default(|t| t.iter().map(String::as_str).collect());
    let mut visited = BTreeSet::new();
    while let Some(next) = stack.pop() {
        if next == to {
            return true;
        }
        if visited.insert(next) {
            stack.extend(links.get(next).into_iter().flatten().map(String::as_str));
        }
    }
    false
}
