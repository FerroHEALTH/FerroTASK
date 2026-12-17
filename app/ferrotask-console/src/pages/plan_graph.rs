// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The plan graph of `docs/architecture.md` section 12.
//!
//! A work plan is drawn from its definition with FerroUI's plan graph (K1),
//! on its artefact's page alone and on an execution's page with that
//! execution's states over it.
//!
//! The graph reads the PROC 2.0.0 draft's definition model through
//! `openehr-proc`: each `TASK_PLAN` is a box, its `TASK_GROUP`s and
//! `CHOICE_GROUP`s with their branches and discretionary items its tree,
//! each task's `definition_ref` a link, each item's `repeat` and `exit` a
//! line, and the `target_plan` of a sub-plan or hand-off task an arrow. A
//! definition carries no patient data, and an execution's records lend
//! only their item states. No specification governs the drawing: our own
//! design.

use std::collections::BTreeMap;

use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::{Locale, Word};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::flow::rule_button;
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::plan_graph::{
    NodeKind, NodeLink, NodeState, PlanBox, PlanGraph, PlanNode, PlanRule, StateRule, anchor,
    plan_graph, rule_dialog,
};
use ferrohealth_ui::view::state::Mark;
use ferrohealth_ui::view::surface::{card, titled_panel};
use ferrotask_operator_api::artefact::Described;
use ferrotask_operator_api::execution::{ItemExecution, WorkPlanExecution};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
use openehr_proc::draft::proc_2_0::definition::choice_kind::ChoiceKind;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::data_types::text::dv_text::DvText;

use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};
use crate::pages::instances::mark;

/// The graph's id, which its title, description and plan anchors take.
const GRAPH: &str = "plan-graph";

/// The id of the dialog that explains the drawing.
const RULE: &str = "plan-graph-rule";

/// The task lifecycle states the rule explains, each with its meaning.
// NOTE: PROC 2.0.0 draft, "Task lifecycle", "States": the nine states and their meanings.
const STATES: [(&str, Msg); 9] = [
    ("planned", Msg::StatePlannedMeaning),
    ("available", Msg::StateAvailableMeaning),
    ("underway", Msg::StateUnderwayMeaning),
    ("suspended", Msg::StateSuspendedMeaning),
    ("completed", Msg::StateCompletedMeaning),
    ("cancelled", Msg::StateCancelledMeaning),
    ("abandoned", Msg::StateAbandonedMeaning),
    ("failed", Msg::StateFailedMeaning),
    ("entered_in_error", Msg::StateEnteredInErrorMeaning),
];

/// Whether `id` names a work plan, whose definition the graph draws.
// NOTE: PROC 2.0.0 draft, "Definition identifiers": the `class` after `openEHR-PROC-` names
// the definition class, `WORK_PLAN` or `TASK_DEFINITION`.
#[must_use]
pub fn is_work_plan(id: &str) -> bool {
    id.split_once("::")
        .is_some_and(|(_, rest)| rest.starts_with("openEHR-PROC-WORK_PLAN."))
}

/// Returns the panel of the work plan `read` brought back, with the states
/// of `execution` over it when one is drawn, or a notice that says why no
/// graph is drawn.
#[must_use]
pub fn graph_panel(
    locale: &Locale,
    read: Result<Described, CallError>,
    execution: Option<&WorkPlanExecution>,
) -> Html {
    let title = tr(locale, Msg::PlanGraph);
    let refusal = |msg| {
        card(
            title.clone(),
            notice_text(Tone::Warn, Announce::Status, tr(locale, msg)),
        )
    };
    let described = match read {
        Ok(described) => described,
        Err(_refused) => return refusal(Msg::PlanGraphRefused),
    };
    let Some(work_plan) = work_plan(&described) else {
        return refusal(Msg::PlanGraphUnreadable);
    };
    let states = execution.map(States::of);
    let graph = graph(locale, &work_plan, states.as_ref());
    let rule = rule_dialog(
        locale,
        PlanRule {
            id: RULE.into(),
            states: STATES
                .iter()
                .map(|(state, meaning)| StateRule {
                    mark: mark(state),
                    word: Word::new(*state),
                    meaning: tr(locale, *meaning),
                })
                .collect(),
            note: tr(locale, Msg::PlanGraphNote),
        },
    );
    titled_panel(title, rule_button(locale, RULE), plan_graph(locale, &graph)).then(rule)
}

/// The work plan `described` holds, or `None` when it holds another kind
/// of definition or one the draft's model does not read.
fn work_plan(described: &Described) -> Option<WorkPlan> {
    if described.artefact.kind != ArtefactKind::Tp {
        return None;
    }
    // NOTE: PROC 2.0.0 draft, "Serialisation": a reader refuses a member the class model
    // does not define, so a definition the model refuses draws no graph and says so.
    match serde_json::from_str::<ProcDefinition>(described.definition.get()) {
        Ok(ProcDefinition::WorkPlan(work_plan)) => Some(*work_plan),
        Ok(ProcDefinition::TaskDefinition(_)) | Err(_) => None,
    }
}

/// The graph of `work_plan`, each node in the state `states` gives it.
fn graph(locale: &Locale, work_plan: &WorkPlan, states: Option<&States<'_>>) -> PlanGraph {
    let name = text(&work_plan.name);
    let drawn = Drawing { locale, states };
    PlanGraph {
        id: GRAPH.to_owned(),
        label: tr_with(
            locale,
            Msg::PlanGraphLabel,
            &[("value", name.to_owned().into())],
        ),
        list_label: tr_with(
            locale,
            Msg::PlanGraphListLabel,
            &[("value", name.to_owned().into())],
        ),
        plans: work_plan
            .plans
            .iter()
            .map(|plan| PlanBox {
                id: plan.id.clone(),
                name: text(&plan.name).to_owned(),
                href: format!("#{}", anchor(GRAPH, &plan.id)),
                root: drawn.group(&plan.id, &plan.body, false),
            })
            .collect(),
    }
}

/// What a node is drawn with: the page's locale and the states of the
/// execution drawn, if any.
struct Drawing<'a> {
    /// The page's locale.
    locale: &'a Locale,
    /// The states of the execution drawn.
    states: Option<&'a States<'a>>,
}

impl Drawing<'_> {
    /// The node of `item` in the plan `plan`.
    fn item(&self, plan: &str, item: &PlanItem, discretionary: bool) -> PlanNode {
        // Every task class carries the `TASK` attributes the node shows.
        macro_rules! task {
            ($kind:expr, $task:expr) => {{
                let task = $task;
                let mut node = PlanNode::new(&task.id, $kind, text(&task.name));
                node.definition = task.definition_ref.as_ref().map(link);
                (node, task.repeat.as_deref(), task.exit.as_deref())
            }};
        }
        let (mut node, repeat, exit) = match item {
            PlanItem::TaskGroup(group) => return self.group(plan, group, discretionary),
            PlanItem::ChoiceGroup(choice) => return self.choice(plan, choice, discretionary),
            PlanItem::PerformableTask(t) => task!(NodeKind::Task, t),
            PlanItem::DecisionTask(t) => task!(NodeKind::Task, t),
            PlanItem::ExternalRequestTask(t) => task!(NodeKind::Task, t),
            PlanItem::SystemRequestTask(t) => task!(NodeKind::Task, t),
            PlanItem::SubPlanTask(t) => {
                let (mut node, repeat, exit) = task!(NodeKind::SubPlan, t);
                node.target_plan = Some(t.target_plan.clone());
                (node, repeat, exit)
            }
            PlanItem::HandOffTask(t) => {
                let (mut node, repeat, exit) = task!(NodeKind::HandOff, t);
                // NOTE: PROC 2.0.0 draft, "HAND_OFF_TASK class", `Inv_one_target`: a hand-off
                // names a plan of this work plan or another work plan definition.
                node.target_plan = t.target_plan.clone().or_else(|| {
                    t.target_definition
                        .as_ref()
                        .map(|target| target.value.clone())
                });
                (node, repeat, exit)
            }
        };
        node.discretionary = discretionary;
        node.repeat = repeat.map(|repeat| self.repeat(repeat));
        node.exit = exit.map(|exit| self.exit(exit));
        node.state = self.state(plan, &node.key);
        node
    }

    /// The node of the task group `group` in the plan `plan`, its members
    /// followed by its discretionary items.
    fn group(&self, plan: &str, group: &TaskGroup, discretionary: bool) -> PlanNode {
        // NOTE: PROC 2.0.0 draft, "TASK_GROUP class", `ordering`: absent is `sequential`.
        let kind = match group.ordering {
            Some(GroupOrdering::Parallel) => NodeKind::Parallel,
            Some(GroupOrdering::Sequential | GroupOrdering::Other(_)) | None => {
                NodeKind::Sequential
            }
        };
        let mut node = PlanNode::new(&group.id, kind, text(&group.name));
        node.children = group
            .members
            .iter()
            .map(|member| self.item(plan, member, false))
            .chain(
                group
                    .discretionary_items
                    .iter()
                    .flatten()
                    .map(|offered| self.item(plan, &offered.item, true)),
            )
            .collect();
        node.discretionary = discretionary;
        node.repeat = group.repeat.as_deref().map(|repeat| self.repeat(repeat));
        node.exit = group.exit.as_deref().map(|exit| self.exit(exit));
        node.state = self.state(plan, &group.id);
        node
    }

    /// The node of the choice group `choice` in the plan `plan`, each branch
    /// named by its guard and, in an execution, marked chosen or not.
    fn choice(&self, plan: &str, choice: &ChoiceGroup, discretionary: bool) -> PlanNode {
        let chosen = self
            .states
            .and_then(|states| states.latest(plan, &choice.id))
            .and_then(|execution| execution.chosen_branch.as_deref());
        let mut node = PlanNode::new(&choice.id, NodeKind::Choice, text(&choice.name));
        node.children = choice
            .branches
            .iter()
            .map(|branch| {
                // NOTE: PROC 2.0.0 draft, "CHOICE_GROUP class": a branch is guarded by a
                // condition, a value, an event or a performer's choice, or is the default.
                let guard = branch
                    .condition
                    .as_deref()
                    .or(branch.value_constraint.as_deref())
                    .map(expression);
                let name = match (guard, branch.is_default, &choice.choice_kind) {
                    (Some(guard), _, _) => guard,
                    (None, Some(true), _) => tr(self.locale, Msg::BranchOtherwise),
                    (None, _, ChoiceKind::Event) => tr(self.locale, Msg::BranchEvent),
                    (None, _, _) => tr(self.locale, Msg::BranchPerformer),
                };
                let mut drawn = PlanNode::new(&branch.id, NodeKind::Branch, name);
                drawn.children = vec![self.item(plan, &branch.body, false)];
                drawn.state = chosen.map(|chosen| {
                    let (mark, words) = if chosen == branch.id {
                        (Mark::Ok, Msg::BranchChosen)
                    } else {
                        (Mark::Off, Msg::BranchNotChosen)
                    };
                    NodeState {
                        mark,
                        word: Word::new(tr(self.locale, words)),
                    }
                });
                drawn
            })
            .collect();
        node.discretionary = discretionary;
        node.repeat = choice.repeat.as_deref().map(|repeat| self.repeat(repeat));
        node.exit = choice.exit.as_deref().map(|exit| self.exit(exit));
        node.state = self.state(plan, &choice.id);
        node
    }

    /// The state the execution drawn puts the item `item` of the plan
    /// `plan` in: its latest execution's `state`.
    fn state(&self, plan: &str, item: &str) -> Option<NodeState> {
        let execution = self.states?.latest(plan, item)?;
        Some(NodeState {
            mark: mark(&execution.state),
            word: Word::new(execution.state.clone()),
        })
    }

    /// The line of `repeat`: its instances, its counts, its pace and what
    /// ends it.
    // NOTE: PROC 2.0.0 draft, "REPEAT_SPEC class": the attributes each part of the line names.
    fn repeat(&self, repeat: &RepeatSpec) -> String {
        let with = |msg, value: String| tr_with(self.locale, msg, &[("value", value.into())]);
        let mut parts = Vec::new();
        if let Some(instances) = repeat.instances.as_deref() {
            parts.push(with(Msg::RepeatInstances, expression(instances)));
        } else if repeat.parallel == Some(true) {
            parts.push(tr(self.locale, Msg::RepeatParallel));
        }
        if let Some(period) = repeat.period.as_deref() {
            parts.push(with(Msg::RepeatEvery, period.value.clone()));
        }
        if repeat.schedule.is_some() {
            parts.push(tr(self.locale, Msg::RepeatSchedule));
        }
        if let Some(least) = repeat.min_count {
            parts.push(with(Msg::RepeatAtLeast, least.to_string()));
        }
        if let Some(most) = repeat.max_count {
            parts.push(with(Msg::RepeatAtMost, most.to_string()));
        }
        if let Some(until) = repeat.until_condition.as_deref() {
            parts.push(with(Msg::RepeatUntil, expression(until)));
        }
        if repeat.until.is_some() {
            parts.push(tr(self.locale, Msg::RepeatUntilEvent));
        }
        if parts.is_empty() {
            parts.push(tr(self.locale, Msg::RepeatAgain));
        }
        parts.join(", ")
    }

    /// The line of `exit`: its condition, its events, or both.
    // NOTE: PROC 2.0.0 draft, "EXIT_SPEC class": any one event or the condition becoming
    // `True` ends the item.
    fn exit(&self, exit: &ExitSpec) -> String {
        let mut parts = Vec::new();
        if let Some(condition) = exit.condition.as_deref() {
            parts.push(tr_with(
                self.locale,
                Msg::ExitWhen,
                &[("value", expression(condition).into())],
            ));
        }
        if exit
            .events
            .as_ref()
            .is_some_and(|events| !events.is_empty())
        {
            parts.push(tr(self.locale, Msg::ExitEvent));
        }
        parts.join(", ")
    }
}

/// The link of a node to the task definition `reference` names.
fn link(reference: &DefinitionId) -> NodeLink {
    NodeLink {
        label: reference.value.clone(),
        href: crate::paths::artefact(&reference.value),
    }
}

/// The text of the `DV_TEXT` `name`, coded or not.
#[must_use]
pub fn text(name: &DvText) -> &str {
    match name {
        DvText::DvCodedText(coded) => &coded.value,
        DvText::DvText(plain) => &plain.value,
    }
}

/// The text of `expression`: its inline text, or the library and the
/// public definition it names.
// NOTE: PROC 2.0.0 draft, "CONTEXT_EXPRESSION class", `Inv_one_form`: inline text, or a
// library with the name of one of its definitions.
fn expression(expression: &ContextExpression) -> String {
    match (
        &expression.expression,
        &expression.library_ref,
        &expression.expression_name,
    ) {
        (Some(text), _, _) => text.clone(),
        (None, Some(library), Some(name)) => format!("{}.{name}", library.value),
        (None, Some(library), None) => library.value.clone(),
        (None, None, name) => name.clone().unwrap_or_default(),
    }
}

/// The latest execution of each item of an execution, by plan and item.
struct States<'e> {
    /// The latest item execution, by the plan id and the item id.
    latest: BTreeMap<(&'e str, &'e str), &'e ItemExecution>,
}

impl<'e> States<'e> {
    /// The states of `execution`: for each item, the execution in the
    /// plan's latest execution with the highest execution number.
    // NOTE: PROC 2.0.0 draft, "REPEAT_SPEC class", "Iterations": each iteration takes the
    // next `execution_number`, so the highest is the latest.
    fn of(execution: &'e WorkPlanExecution) -> Self {
        let plans: BTreeMap<&str, (&str, i32)> = execution
            .plans
            .iter()
            .map(|plan| {
                (
                    plan.uid.as_str(),
                    (plan.plan_id.as_str(), plan.execution_number),
                )
            })
            .collect();
        let mut latest: BTreeMap<(&str, &str), (i32, &ItemExecution)> = BTreeMap::new();
        for item in &execution.items {
            let Some(&(plan, plan_number)) = plans.get(item.plan_execution.as_str()) else {
                continue;
            };
            let entry = latest
                .entry((plan, item.item_id.as_str()))
                .or_insert((plan_number, item));
            if (plan_number, item.execution_number) > (entry.0, entry.1.execution_number) {
                *entry = (plan_number, item);
            }
        }
        Self {
            latest: latest
                .into_iter()
                .map(|(key, (_, item))| (key, item))
                .collect(),
        }
    }

    /// The latest execution of the item `item` of the plan `plan`.
    fn latest(&self, plan: &str, item: &str) -> Option<&'e ItemExecution> {
        self.latest.get(&(plan, item)).copied()
    }
}
