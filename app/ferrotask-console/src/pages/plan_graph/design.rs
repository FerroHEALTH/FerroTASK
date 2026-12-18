// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The design form of a plan's items, from the PROC 2.0.0 draft's
//! definition model in the notation of its appendix "Visual notation":
//! each class's kind and label, the groups with their ordering, join and
//! choice, the badges, the repeat and the optional and discretionary
//! tags, with the run marks over them in run mode.

use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::view::plan_graph::{
    Choice, ChoiceKind, JoinKind, NodeKind, NodeLink, PlanNode, RunState,
};
use ferrotask_operator_api::artefact::Move;
use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
use openehr_proc::draft::proc_2_0::definition::choice_kind;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::join_kind;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::timeout_spec::TimeoutSpec;

use super::run::Marks;
use super::words::{Words, overridden};
use super::{Unreadable, expression, text};
use crate::locale::messages::Msg;
use crate::locale::tr;

/// The attributes every plan item carries, which the badges, the repeat
/// and the optional tag draw.
struct Common<'d> {
    /// Its `id`.
    id: &'d str,
    /// Its `required`.
    required: Option<bool>,
    /// Its `start`.
    start: Option<&'d StartSpec>,
    /// Its `exit`.
    exit: Option<&'d ExitSpec>,
    /// Its `repeat`.
    repeat: Option<&'d RepeatSpec>,
    /// Its `timeout`.
    timeout: Option<&'d TimeoutSpec>,
    /// A dispatch task's `callback_timeout`.
    callback: Option<&'d TimeoutSpec>,
}

/// What the items are drawn with: the page's locale, the engine moves of
/// the load report and, in run mode, the execution's run marks.
pub(super) struct Drawing<'a> {
    /// The page's locale.
    locale: &'a Locale,
    /// The words of the badges and repeats.
    words: Words<'a>,
    /// The engine moves of the work plan's load report.
    moves: &'a [Move],
    /// The run marks, in run mode.
    marks: Option<&'a Marks<'a>>,
}

impl<'a> Drawing<'a> {
    /// The drawing in `locale` with `moves` and, in run mode, `marks`.
    pub(super) const fn new(
        locale: &'a Locale,
        moves: &'a [Move],
        marks: Option<&'a Marks<'a>>,
    ) -> Self {
        Self {
            locale,
            words: Words::new(locale),
            moves,
            marks,
        }
    }

    /// The node of `item` in the plan `plan`, at the JSON pointer
    /// `pointer`.
    fn item(
        &self,
        plan: &str,
        item: &PlanItem,
        pointer: &str,
        discretionary: bool,
    ) -> Result<PlanNode, Unreadable> {
        // Every task class carries the `TASK` attributes a box shows.
        macro_rules! task {
            ($kind:expr, $task:expr, $callback:expr) => {{
                let task = $task;
                // NOTE: PROC 2.0.0 draft, "Visual notation", "Plans and plan items": a box's
                // label is a task's `description`, or its `id`.
                let label = task.description.as_deref().map_or(task.id.as_str(), text);
                let mut node = PlanNode::new(&task.id, $kind, label);
                node.definition = task.definition_ref.as_ref().map(link);
                let common = Common {
                    id: &task.id,
                    required: task.required,
                    start: task.start.as_deref(),
                    exit: task.exit.as_deref(),
                    repeat: task.repeat.as_deref(),
                    timeout: task.timeout.as_deref(),
                    callback: $callback,
                };
                (node, common)
            }};
        }
        let (mut node, common) = match item {
            PlanItem::TaskGroup(group) => return self.group(plan, group, pointer, discretionary),
            PlanItem::ChoiceGroup(choice) => {
                return self.choice(plan, choice, pointer, discretionary);
            }
            PlanItem::PerformableTask(t) => task!(NodeKind::Task, &**t, None),
            PlanItem::DecisionTask(t) => task!(NodeKind::DecisionTask, &**t, None),
            PlanItem::ExternalRequestTask(t) => task!(
                NodeKind::ExternalRequest,
                &**t,
                t.callback_timeout.as_deref()
            ),
            PlanItem::SystemRequestTask(t) => {
                task!(NodeKind::SystemRequest, &**t, t.callback_timeout.as_deref())
            }
            PlanItem::SubPlanTask(t) => {
                let (mut node, common) = task!(NodeKind::SubPlan, &**t, None);
                node.target_plan = Some(t.target_plan.clone());
                (node, common)
            }
            PlanItem::HandOffTask(t) => {
                let (mut node, common) =
                    task!(NodeKind::HandOff, &**t, t.callback_timeout.as_deref());
                // NOTE: PROC 2.0.0 draft, "HAND_OFF_TASK class", `Inv_one_target`: a hand-off
                // names a plan of this work plan or another work plan definition.
                node.target_plan = t.target_plan.clone().or_else(|| {
                    t.target_definition
                        .as_ref()
                        .map(|target| target.value.clone())
                });
                (node, common)
            }
        };
        self.decorate(plan, &mut node, &common, pointer, discretionary)?;
        Ok(node)
    }

    /// The node of the task group `group` in the plan `plan`, its members
    /// followed by its discretionary items.
    pub(super) fn group(
        &self,
        plan: &str,
        group: &TaskGroup,
        pointer: &str,
        discretionary: bool,
    ) -> Result<PlanNode, Unreadable> {
        // NOTE: PROC 2.0.0 draft, "TASK_GROUP class", `ordering`: absent is `sequential`, and a
        // value the draft does not define refuses the graph (FerroTASK #1329).
        let kind = match &group.ordering {
            None | Some(GroupOrdering::Sequential) => NodeKind::Sequential,
            Some(GroupOrdering::Parallel) => NodeKind::Parallel,
            Some(GroupOrdering::Other(_)) => return Err(Unreadable::Definition),
        };
        // NOTE: PROC 2.0.0 draft, "Visual notation", "Plans and plan items": a frame is headed
        // by its `id`.
        let mut node = PlanNode::new(&group.id, kind, &group.id);
        if kind == NodeKind::Parallel {
            node.join = Some(join(group)?);
        }
        let mut children = Vec::new();
        for (index, member) in group.members.iter().enumerate() {
            children.push(self.item(plan, member, &format!("{pointer}/members/{index}"), false)?);
        }
        for (index, offered) in group.discretionary_items.iter().flatten().enumerate() {
            let at = format!("{pointer}/discretionary_items/{index}/item");
            children.push(self.item(plan, &offered.item, &at, true)?);
        }
        node.children = children;
        let common = Common {
            id: &group.id,
            required: group.required,
            start: group.start.as_deref(),
            exit: group.exit.as_deref(),
            repeat: group.repeat.as_deref(),
            timeout: group.timeout.as_deref(),
            callback: None,
        };
        self.decorate(plan, &mut node, &common, pointer, discretionary)?;
        Ok(node)
    }

    /// The node of the choice group `choice` in the plan `plan`, each
    /// branch labelled by its guard.
    fn choice(
        &self,
        plan: &str,
        choice: &ChoiceGroup,
        pointer: &str,
        discretionary: bool,
    ) -> Result<PlanNode, Unreadable> {
        let kind = match &choice.choice_kind {
            choice_kind::ChoiceKind::Condition => ChoiceKind::Condition,
            choice_kind::ChoiceKind::Value => ChoiceKind::Value,
            choice_kind::ChoiceKind::Event => ChoiceKind::Event,
            choice_kind::ChoiceKind::Performer => ChoiceKind::Performer,
            choice_kind::ChoiceKind::Other(_) => return Err(Unreadable::Definition),
        };
        let mut node = PlanNode::new(&choice.id, NodeKind::Choice, &choice.id);
        node.choice = Some(Choice {
            kind,
            overridable: overridden(choice.r#override.as_ref())?,
        });
        let chosen = self
            .marks
            .and_then(|marks| marks.latest(plan, &choice.id))
            .and_then(|execution| execution.chosen_branch.as_deref());
        let mut branches = Vec::new();
        for (index, branch) in choice.branches.iter().enumerate() {
            // NOTE: PROC 2.0.0 draft, "Visual notation", "Groups": a branch is labelled by its
            // `condition` or `value_constraint` as written, its event, or "otherwise".
            let guard = match (
                branch
                    .condition
                    .as_deref()
                    .or(branch.value_constraint.as_deref()),
                branch.event.as_deref(),
            ) {
                (Some(guard), _) => expression(guard),
                (None, Some(event)) => self.words.event(event)?.1,
                (None, None) if branch.is_default == Some(true) => {
                    tr(self.locale, Msg::BranchOtherwise)
                }
                (None, None) => branch.id.clone(),
            };
            let mut drawn = PlanNode::new(&branch.id, NodeKind::Branch, guard);
            let at = format!("{pointer}/branches/{index}/body");
            drawn.children = vec![self.item(plan, &branch.body, &at, false)?];
            // NOTE: PROC 2.0.0 draft, "Visual notation", "Run marks": a branch not chosen is
            // drawn not reached; the chosen branch carries no mark.
            if self.marks.is_some() && chosen != Some(branch.id.as_str()) {
                drawn.state = Some(RunState::NotReached);
            }
            branches.push(drawn);
        }
        node.children = branches;
        let common = Common {
            id: &choice.id,
            required: choice.required,
            start: choice.start.as_deref(),
            exit: choice.exit.as_deref(),
            repeat: choice.repeat.as_deref(),
            timeout: choice.timeout.as_deref(),
            callback: None,
        };
        self.decorate(plan, &mut node, &common, pointer, discretionary)?;
        Ok(node)
    }

    /// Adds to `node`, at the JSON pointer `pointer`, the optional and
    /// discretionary tags, its badges in edge order, its repeat and, in
    /// run mode, its run marks.
    fn decorate(
        &self,
        plan: &str,
        node: &mut PlanNode,
        common: &Common<'_>,
        pointer: &str,
        discretionary: bool,
    ) -> Result<(), Unreadable> {
        // NOTE: PROC 2.0.0 draft, "Visual notation", "Repeats and optional items": only
        // `required` False carries the tag "optional".
        node.required = common.required != Some(false);
        node.discretionary = discretionary;
        if let Some(start) = common.start {
            node.badges.extend(self.words.start(start)?);
        }
        node.badges.extend(
            self.words
                .confirm(self.moves.iter().filter(|found| owns(pointer, &found.path))),
        );
        let timeout = common
            .timeout
            .map(|timeout| self.words.timeout(timeout))
            .transpose()?;
        let [due, ends] = match timeout {
            Some([due, ends]) => [Some(due), Some(ends)],
            None => [None, None],
        };
        node.badges.extend(due);
        if let Some(exit) = common.exit {
            node.badges.extend(self.words.exit(exit)?);
        }
        node.badges.extend(ends);
        if let Some(callback) = common.callback {
            node.badges.push(self.words.callback(callback)?);
        }
        node.repeat = common
            .repeat
            .map(|repeat| self.words.repeat(repeat))
            .transpose()?;
        if let Some(marks) = self.marks {
            marks.mark(plan, common.id, node)?;
        }
        Ok(())
    }
}

/// When the parallel group `group` completes; absent is `all`.
// NOTE: PROC 2.0.0 draft, "TASK_GROUP class": `join` absent is `all`, and `count` takes
// `join_count`.
fn join(group: &TaskGroup) -> Result<JoinKind, Unreadable> {
    match &group.join {
        None | Some(join_kind::JoinKind::All) => Ok(JoinKind::All),
        Some(join_kind::JoinKind::Any) => Ok(JoinKind::Any),
        Some(join_kind::JoinKind::Count) => group
            .join_count
            .and_then(|count| u32::try_from(count).ok())
            .map(JoinKind::Count)
            .ok_or(Unreadable::Definition),
        Some(join_kind::JoinKind::Other(_)) => Err(Unreadable::Definition),
    }
}

/// Whether the item at the JSON pointer `item` holds the engine move at
/// `path`: the move is the item's own or sits in its start, exit, repeat,
/// priority or a branch's guard, never in an item below it.
fn owns(item: &str, path: &str) -> bool {
    match path.strip_prefix(item) {
        Some("") => true,
        Some(rest) => {
            rest.starts_with('/')
                && !rest
                    .split('/')
                    .any(|segment| matches!(segment, "members" | "discretionary_items" | "body"))
        }
        None => false,
    }
}

/// The link of a node to the task definition `reference` names, labelled
/// by the definition's concept.
// NOTE: PROC 2.0.0 draft, "Visual notation", "Plans and plan items": a task that refines a task
// definition writes the definition's concept under its label.
fn link(reference: &DefinitionId) -> NodeLink {
    let concept = crate::pages::compare::versions::filters(&reference.value)
        .and_then(|filters| {
            filters
                .into_iter()
                .find_map(|(name, value)| (name == "concept").then(|| value.to_owned()))
        })
        .unwrap_or_else(|| reference.value.clone());
    NodeLink {
        label: concept,
        href: crate::paths::artefact(&reference.value),
    }
}

#[cfg(test)]
mod tests {
    use super::owns;

    const ITEM: &str = "/plans/0/body/members/1";

    #[test]
    fn an_item_owns_its_own_move_and_those_of_its_specs() {
        assert!(owns(ITEM, ITEM));
        assert!(owns(ITEM, &format!("{ITEM}/start")));
        assert!(owns(ITEM, &format!("{ITEM}/exit/events/0")));
        assert!(owns(ITEM, &format!("{ITEM}/priority")));
        assert!(owns(ITEM, &format!("{ITEM}/branches/0/event")));
    }

    #[test]
    fn an_item_owns_no_move_of_an_item_below_it_or_beside_it() {
        assert!(!owns(ITEM, &format!("{ITEM}/branches/0/body")));
        assert!(!owns(ITEM, &format!("{ITEM}/members/0/start")));
        assert!(!owns(ITEM, &format!("{ITEM}/discretionary_items/0/item")));
        assert!(!owns(ITEM, "/plans/0/body/members/10"));
        assert!(!owns(ITEM, "/plans/0/start"));
    }
}
