// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The plan graph of `docs/architecture.md` section 12.
//!
//! A work plan is drawn from its definition with FerroUI's plan graph (K1)
//! in the notation of the PROC 2.0.0 draft's appendix "Visual notation":
//! in design mode on its artefact's page, and in run mode on an
//! execution's page with that execution's run marks over it.
//!
//! The graph reads the draft's definition model through `openehr-proc`
//! (`design`), the words of its badges and repeats (`words`), and in run
//! mode the execution's item states, proposals and holds (`run`). A
//! definition or an execution holding a value the draft does not define
//! draws no graph and says so. A definition carries no patient data, and
//! an execution lends only the fields section 12 lists.

mod design;
pub(crate) mod run;
mod words;

use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::flow::rule_button;
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::plan_graph::{
    PlanBox, PlanGraph, PlanRule, RunState, StateRule, anchor, plan_graph, rule_dialog,
};
use ferrohealth_ui::view::surface::{card, titled_panel};
use ferrotask_operator_api::artefact::{Described, Move};
use ferrotask_operator_api::execution::WorkPlanExecution;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::data_types::text::dv_text::DvText;

use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};

use design::Drawing;
use run::Marks;

/// The graph's id, which its title, description and plan anchors take.
const GRAPH: &str = "plan-graph";

/// The id of the dialog that explains the drawing.
const RULE: &str = "plan-graph-rule";

/// The states the rule explains, each with its meaning.
// NOTE: PROC 2.0.0 draft, "Visual notation", "Run marks": the nine states of "Task lifecycle"
// and "not reached" for an item with no item execution.
const STATES: [(RunState, Msg); 10] = [
    (RunState::Planned, Msg::StatePlannedMeaning),
    (RunState::Available, Msg::StateAvailableMeaning),
    (RunState::Underway, Msg::StateUnderwayMeaning),
    (RunState::Suspended, Msg::StateSuspendedMeaning),
    (RunState::Completed, Msg::StateCompletedMeaning),
    (RunState::Cancelled, Msg::StateCancelledMeaning),
    (RunState::Abandoned, Msg::StateAbandonedMeaning),
    (RunState::Failed, Msg::StateFailedMeaning),
    (RunState::EnteredInError, Msg::StateEnteredInErrorMeaning),
    (RunState::NotReached, Msg::StateNotReachedMeaning),
];

/// Why a graph is not drawn from what the server gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unreadable {
    /// The definition is no work plan the draft's model reads.
    Model,
    /// The definition holds an enumeration value the draft does not
    /// define.
    Definition,
    /// The execution holds a state or a time the draft does not define.
    Execution,
}

impl Unreadable {
    /// The notice that says why.
    const fn notice(self) -> Msg {
        match self {
            Self::Model => Msg::PlanGraphUnreadable,
            Self::Definition => Msg::PlanGraphUnknownValue,
            Self::Execution => Msg::PlanGraphUnknownState,
        }
    }
}

/// An execution drawn over its work plan, at the instant `now` the page
/// handler read, which decides what is overdue.
#[derive(Debug, Clone, Copy)]
pub struct Run<'a> {
    /// The execution.
    pub execution: &'a WorkPlanExecution,
    /// The instant the page is drawn at.
    pub now: jiff::Timestamp,
}

/// Whether `id` names a work plan, whose definition the graph draws.
// NOTE: PROC 2.0.0 draft, "Definition identifiers": the `class` after `openEHR-PROC-` names
// the definition class, `WORK_PLAN` or `TASK_DEFINITION`.
#[must_use]
pub fn is_work_plan(id: &str) -> bool {
    id.split_once("::")
        .is_some_and(|(_, rest)| rest.starts_with("openEHR-PROC-WORK_PLAN."))
}

/// Returns the panel of the work plan `read` brought back, with the engine
/// moves `moves` of its load report and, when one is drawn, the run marks
/// of `run` over it, or a notice that says why no graph is drawn.
///
/// `moves` is `None` when the load report could not be read.
#[must_use]
pub fn graph_panel(
    locale: &Locale,
    read: Result<Described, CallError>,
    moves: Option<&[Move]>,
    run: Option<Run<'_>>,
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
    let Some(moves) = moves else {
        return refusal(Msg::PlanGraphReportRefused);
    };
    let drawn = work_plan(&described).and_then(|work_plan| {
        let marks = run.map(Marks::of).transpose()?;
        graph(locale, &work_plan, moves, marks.as_ref())
    });
    let graph = match drawn {
        Ok(graph) => graph,
        Err(unreadable) => return refusal(unreadable.notice()),
    };
    let rule = rule_dialog(
        locale,
        PlanRule {
            id: RULE.into(),
            states: STATES
                .iter()
                .map(|(state, meaning)| StateRule {
                    state: *state,
                    meaning: tr(locale, *meaning),
                })
                .collect(),
            note: tr(locale, Msg::PlanGraphNote),
        },
    );
    titled_panel(title, rule_button(locale, RULE), plan_graph(locale, &graph)).then(rule)
}

/// The work plan `described` holds.
///
/// # Errors
///
/// [`Unreadable::Model`] when it holds another kind of definition or one
/// the draft's model does not read.
fn work_plan(described: &Described) -> Result<WorkPlan, Unreadable> {
    if described.artefact.kind != ArtefactKind::Tp {
        return Err(Unreadable::Model);
    }
    // NOTE: PROC 2.0.0 draft, "Serialisation": a reader refuses a member the class model
    // does not define, so a definition the model refuses draws no graph and says so.
    match serde_json::from_str::<ProcDefinition>(described.definition.get()) {
        Ok(ProcDefinition::WorkPlan(work_plan)) => Ok(*work_plan),
        Ok(ProcDefinition::TaskDefinition(_)) | Err(_) => Err(Unreadable::Model),
    }
}

/// The graph of `work_plan`, its items marked with `moves` and, in run
/// mode, with `marks`.
fn graph(
    locale: &Locale,
    work_plan: &WorkPlan,
    moves: &[Move],
    marks: Option<&Marks<'_>>,
) -> Result<PlanGraph, Unreadable> {
    let name = text(&work_plan.name);
    let drawing = Drawing::new(locale, moves, marks);
    let plans = work_plan
        .plans
        .iter()
        .enumerate()
        .map(|(index, plan)| {
            // NOTE: PROC 2.0.0 draft, "Visual notation", "Plans and plan items": a task plan
            // is a frame headed by its `id`.
            Ok(PlanBox {
                id: plan.id.clone(),
                name: plan.id.clone(),
                href: format!("#{}", anchor(GRAPH, &plan.id)),
                root: drawing.group(
                    &plan.id,
                    &plan.body,
                    &format!("/plans/{index}/body"),
                    false,
                )?,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(PlanGraph {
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
        plans,
    })
}

/// The text of the `DV_TEXT` `name`, coded or not.
#[must_use]
pub fn text(name: &DvText) -> &str {
    match name {
        DvText::DvCodedText(coded) => &coded.value,
        DvText::DvText(plain) => &plain.value,
    }
}

/// The text of `expression` as written: its inline text, or the library
/// and the public definition it names.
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
