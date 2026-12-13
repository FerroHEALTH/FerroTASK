// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The worklist of the PROC 2.0.0 draft ("Worklist operations", rule W1):
//! which open task executions a caller sees, the `WORKLIST_FILTER` over
//! them, the `WORKLIST_ENTRY` each becomes and the draft's order.
//!
//! The worklist stores nothing of its own. [`Offered`] is one open task
//! execution with the definition it runs; [`visible`] decides whether a
//! [`Viewer`] sees it, by owning it or by holding a role its
//! `PERFORMER_SPEC` names; [`matches()`] holds it to a `WORKLIST_FILTER`; and
//! [`order`] sorts the entries by `priority` (`stat`, `asap`, `urgent`,
//! `routine`, then any other code and none), then `due_time` and
//! `available_time` (earliest first, none last), then the task execution's
//! `uid`, so two queries over the same state answer the same order.
//!
//! A performer is identified by the subject of their access token, and a
//! `PERFORMER_SPEC`'s role is matched against the role claims the
//! deployment maps (`docs/architecture.md` section 7.7): no specification
//! governs that mapping, our own design.

use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use std::cmp::Ordering;

use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::object_id::ObjectId;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::base_types::identification::party_ref::PartyRef;
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::execution::worklist_entry::WorklistEntry;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentified;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use openehr_rm::v1_2::data_types::text::dv_text::DvText;

use crate::lifecycle::Commits;
use crate::perform;

/// The terminology the `task priority` group belongs to.
pub const PRIORITY_TERMINOLOGY: &str = "openehr";

/// A code of the openEHR terminology group `task priority` the PROC 2.0.0
/// draft proposes (`TASK.priority`), in the draft's worklist order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// `stat`.
    Stat,
    /// `asap`.
    Asap,
    /// `urgent`.
    Urgent,
    /// `routine`.
    Routine,
}

impl Priority {
    /// Every code, in the draft's worklist order.
    pub const ALL: [Self; 4] = [Self::Stat, Self::Asap, Self::Urgent, Self::Routine];

    /// Returns the code string.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Stat => "stat",
            Self::Asap => "asap",
            Self::Urgent => "urgent",
            Self::Routine => "routine",
        }
    }

    /// Returns the code `code_string` names, `None` for any other.
    #[must_use]
    pub fn from_code(code_string: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|priority| priority.code() == code_string)
    }

    /// Returns the code `coded` carries, `None` for a code of another
    /// terminology or outside the group.
    #[must_use]
    pub fn of(coded: &TerminologyCode) -> Option<Self> {
        (coded.terminology_id == PRIORITY_TERMINOLOGY)
            .then(|| Self::from_code(&coded.code_string))
            .flatten()
    }

    /// Returns the code as the `DV_CODED_TEXT` a task execution carries.
    #[must_use]
    pub fn coded(self) -> DvCodedText {
        DvCodedText {
            value: self.code().to_owned(),
            hyperlink: None,
            formatting: None,
            mappings: None,
            language: None,
            encoding: None,
            defining_code: CodePhrase {
                terminology_id: TerminologyId {
                    value: PRIORITY_TERMINOLOGY.to_owned(),
                },
                code_string: self.code().to_owned(),
                preferred_term: None,
            },
        }
    }
}

/// The rank of a priority in the draft's order: the four codes first, then
/// any other code and none, which rank equal.
fn rank(priority: Option<&TerminologyCode>) -> usize {
    priority
        .and_then(Priority::of)
        .and_then(|priority| Priority::ALL.iter().position(|code| *code == priority))
        .unwrap_or(Priority::ALL.len())
}

/// A worklist entry whose times do not read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WorklistError {
    /// A `due_time`, `available_time` or `due_before` is no RFC 3339
    /// instant.
    #[error("a worklist time is no RFC 3339 instant")]
    Instant,
}

fn instant(value: &Iso8601DateTime) -> Result<Timestamp, WorklistError> {
    value
        .value
        .parse()
        .map_err(|_not_an_instant| WorklistError::Instant)
}

fn optional_instant(value: Option<&Iso8601DateTime>) -> Result<Option<Timestamp>, WorklistError> {
    value.map(instant).transpose()
}

/// Where an entry sorts in the draft's order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    rank: usize,
    due: Option<Timestamp>,
    available: Option<Timestamp>,
    uid: String,
}

/// Earliest first, none last.
fn earliest_first(a: Option<&Timestamp>, b: Option<&Timestamp>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

impl Ord for Place {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank
            .cmp(&other.rank)
            .then_with(|| earliest_first(self.due.as_ref(), other.due.as_ref()))
            .then_with(|| earliest_first(self.available.as_ref(), other.available.as_ref()))
            .then_with(|| self.uid.cmp(&other.uid))
    }
}

impl PartialOrd for Place {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn place(entry: &WorklistEntry) -> Result<Place, WorklistError> {
    Ok(Place {
        rank: rank(entry.priority.as_deref()),
        due: optional_instant(entry.due_time.as_deref())?,
        available: optional_instant(entry.available_time.as_deref())?,
        uid: entry.task_execution.value().to_owned(),
    })
}

/// Sorts `entries` in the draft's order (rule W1): `priority`, then
/// `due_time`, then `available_time`, then the task execution's `uid`.
///
/// # Errors
///
/// Returns [`WorklistError::Instant`] for an entry whose `due_time` or
/// `available_time` is no RFC 3339 instant.
pub fn order(entries: Vec<WorklistEntry>) -> Result<Vec<WorklistEntry>, WorklistError> {
    let mut placed = entries
        .into_iter()
        .map(|entry| place(&entry).map(|at| (at, entry)))
        .collect::<Result<Vec<_>, _>>()?;
    placed.sort_by(|(a, _), (b, _)| a.cmp(b));
    Ok(placed.into_iter().map(|(_, entry)| entry).collect())
}

/// The party a `PARTY_PROXY` refers to, when it names one.
#[must_use]
pub fn party_ref(proxy: &PartyProxy) -> Option<&PartyRef> {
    match proxy {
        PartyProxy::PartySelf(party) => party.external_ref.as_deref(),
        PartyProxy::PartyIdentified(PartyIdentified::PartyIdentified(party)) => {
            party.external_ref.as_deref()
        }
        PartyProxy::PartyIdentified(PartyIdentified::PartyRelated(party)) => {
            party.external_ref.as_deref()
        }
    }
}

/// The namespace and id of a focus that names a party.
#[must_use]
pub fn focus_party(focus: &ObjectRef) -> Option<(&str, &ObjectId)> {
    match focus {
        ObjectRef::PartyRef(reference) => Some((reference.namespace.as_str(), &reference.id)),
        ObjectRef::ObjectRef(reference) => Some((reference.namespace.as_str(), &reference.id)),
        ObjectRef::LocatableRef(_) | ObjectRef::AccessGroupRef(_) => None,
    }
}

fn same_party(a: &PartyRef, b: &PartyRef) -> bool {
    a.namespace == b.namespace && a.id == b.id
}

fn same_code(a: &DvCodedText, b: &DvCodedText) -> bool {
    a.defining_code.terminology_id.value == b.defining_code.terminology_id.value
        && a.defining_code.code_string == b.defining_code.code_string
}

/// The caller of `query_worklist`: the party their acts are recorded as,
/// and the `PERFORMER_SPEC` roles their role claims map to.
#[derive(Debug, Clone, Copy)]
pub struct Viewer<'a> {
    /// The caller, as the `owner` of a task they claimed.
    pub party: &'a PartyProxy,
    /// The roles the deployment maps the caller's role claims to.
    pub roles: &'a [DvCodedText],
}

/// One open task execution the worklist may offer, with what its entry
/// reads.
#[derive(Debug, Clone, Copy)]
pub struct Offered<'a> {
    /// The task execution.
    pub task: &'a TaskExecution,
    /// Its work plan execution.
    pub execution: &'a WorkPlanExecution,
    /// Its plan item.
    pub item: &'a PlanItem,
    /// The task definition the item refines, if any.
    pub refined: Option<&'a TaskDefinition>,
    /// The `PROPOSAL` in `pending` whose target is the task, if any.
    pub pending_proposal: Option<&'a HierObjectId>,
    /// The `HOLD` in `open` on the task, if any.
    pub open_hold: Option<&'a HierObjectId>,
}

impl<'a> Offered<'a> {
    /// Returns the task's `PERFORMER_SPEC`: its own, else its task
    /// definition's (the draft's refinement rule).
    #[must_use]
    pub fn performer(&self) -> Option<&'a PerformerSpec> {
        performer(self.item, self.refined)
    }

    /// Returns whether bulk operations admit the task: it commits nothing
    /// to an EHR (`TASK.is_coordination ()`).
    #[must_use]
    pub fn is_coordination(&self) -> bool {
        coordination(self.item, self.refined)
    }

    fn name(&self) -> DvText {
        let name = match self.item {
            PlanItem::PerformableTask(task) => &task.name,
            PlanItem::SubPlanTask(task) => &task.name,
            PlanItem::DecisionTask(task) => &task.name,
            PlanItem::HandOffTask(task) => &task.name,
            PlanItem::ExternalRequestTask(task) => &task.name,
            PlanItem::SystemRequestTask(task) => &task.name,
            PlanItem::TaskGroup(group) => &group.name,
            PlanItem::ChoiceGroup(group) => &group.name,
        };
        name.clone()
    }

    /// Returns the task's `WORKLIST_ENTRY`.
    #[must_use]
    pub fn entry(&self) -> WorklistEntry {
        let task = self.task;
        WorklistEntry {
            task_execution: task.uid.clone(),
            work_plan_execution: self.execution.uid.clone(),
            definition: self.execution.definition.clone(),
            item_id: task.item_id.clone(),
            name: self.name(),
            subject: self.execution.subject.clone(),
            focus: task.focus.clone(),
            state: task.state.clone(),
            owner: task.owner.clone(),
            priority: task.priority.clone(),
            due_time: task.due_time.clone(),
            available_time: task.available_time.clone(),
            is_coordination: self.is_coordination(),
            pending_proposal: self.pending_proposal.cloned(),
            open_hold: self.open_hold.cloned(),
            dispatch_refusal: task.dispatch_refusal.clone(),
        }
    }
}

/// Returns the `PERFORMER_SPEC` of the task `item`: its own, else the one
/// of the task definition it refines (the draft's refinement rule); `None`
/// for a group or a task that names none.
#[must_use]
pub fn performer<'a>(
    item: &'a PlanItem,
    refined: Option<&'a TaskDefinition>,
) -> Option<&'a PerformerSpec> {
    let own = match item {
        PlanItem::PerformableTask(task) => task.performer.as_ref(),
        PlanItem::SubPlanTask(task) => task.performer.as_ref(),
        PlanItem::DecisionTask(task) => task.performer.as_ref(),
        PlanItem::HandOffTask(task) => task.performer.as_ref(),
        PlanItem::ExternalRequestTask(task) => task.performer.as_ref(),
        PlanItem::SystemRequestTask(task) => task.performer.as_ref(),
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => return None,
    };
    own.or_else(|| refined.and_then(|definition| definition.performer.as_ref()))
}

/// Returns whether bulk operations admit the task `item`, refining
/// `refined`: it commits nothing to an EHR (`TASK.is_coordination ()`).
#[must_use]
pub fn coordination(item: &PlanItem, refined: Option<&TaskDefinition>) -> bool {
    perform::work(item, refined).is_some_and(|work| work.task.commits == Commits::NotToEhr)
}

/// Whether `viewer` sees `offered`: they own the task, or its
/// `PERFORMER_SPEC` names a role they hold.
#[must_use]
pub fn visible(offered: &Offered<'_>, viewer: &Viewer<'_>) -> bool {
    let owns = offered.task.owner.as_deref() == Some(viewer.party);
    let by_role = offered
        .performer()
        .and_then(|performer| performer.roles.as_ref())
        .is_some_and(|roles| {
            roles
                .iter()
                .any(|role| viewer.roles.iter().any(|held| same_code(role, held)))
        });
    owns || by_role
}

/// The states `query_worklist` selects when its filter names none.
pub const DEFAULT_STATES: [TaskState; 3] = [
    TaskState::Available,
    TaskState::Underway,
    TaskState::Suspended,
];

/// Returns whether `offered` satisfies every member `filter` sets
/// (`WORKLIST_FILTER`), each absent member selecting everything.
///
/// # Errors
///
/// Returns [`WorklistError::Instant`] when `due_before` or the task's
/// `due_time` is no RFC 3339 instant.
pub fn matches(filter: &WorklistFilter, offered: &Offered<'_>) -> Result<bool, WorklistError> {
    let task = offered.task;
    let performer = offered.performer();
    let state = match &filter.states {
        Some(states) => states.contains(&task.state),
        None => DEFAULT_STATES.contains(&task.state),
    };
    let roles = filter.roles.as_ref().is_none_or(|wanted| {
        performer
            .and_then(|performer| performer.roles.as_ref())
            .is_some_and(|roles| {
                roles
                    .iter()
                    .any(|role| wanted.iter().any(|want| same_code(role, want)))
            })
    });
    let location = filter.location.as_deref().is_none_or(|wanted| {
        performer
            .and_then(|performer| performer.location.as_deref())
            .is_some_and(|location| same_code(location, wanted))
    });
    let owner = filter.owner.as_deref().is_none_or(|wanted| {
        task.owner
            .as_deref()
            .and_then(party_ref)
            .is_some_and(|owner| same_party(owner, wanted))
    });
    let unowned = filter.unowned != Some(true) || task.owner.is_none();
    let subject = filter.subjects.as_ref().is_none_or(|wanted| {
        let of_subject = party_ref(&offered.execution.subject);
        let of_focus = task.focus.as_deref().and_then(focus_party);
        wanted.iter().any(|want| {
            of_subject.is_some_and(|subject| same_party(subject, want))
                || of_focus
                    .is_some_and(|(namespace, id)| namespace == want.namespace && *id == want.id)
        })
    });
    let definition = filter
        .definitions
        .as_ref()
        .is_none_or(|wanted| wanted.contains(&offered.execution.definition));
    let priority = filter.priorities.as_ref().is_none_or(|wanted| {
        task.priority.as_deref().is_some_and(|priority| {
            wanted.iter().any(|want| {
                want.terminology_id == priority.terminology_id
                    && want.code_string == priority.code_string
            })
        })
    });
    let due = match filter.due_before.as_deref() {
        None => true,
        Some(before) => {
            let before = instant(before)?;
            optional_instant(task.due_time.as_deref())?.is_some_and(|due| due < before)
        }
    };
    let coordination = filter.coordination_only != Some(true) || offered.is_coordination();
    Ok(state
        && roles
        && location
        && owner
        && unowned
        && subject
        && definition
        && priority
        && due
        && coordination)
}
