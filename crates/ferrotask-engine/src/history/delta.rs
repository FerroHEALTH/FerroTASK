// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A record change as the history carries it.
//!
//! [`Delta::of`] compares a record's canonical JSON before and after a move
//! and gives the attributes set and cleared, for every record class of the
//! draft's rule 5.

#![expect(
    clippy::disallowed_types,
    reason = "EXECUTION_EVENT.change is the draft's `Any`, generated as serde_json::Value: this module is the seam where a record becomes a change and a change becomes a record again"
)]

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use serde_json::{Map, Value};

use openehr_proc::draft::proc_2_0::model::TABLE;

use super::EventRefusal;

/// A record class of the history model's rule 5, whose changes events
/// carry.
pub trait Record: serde::Serialize {
    /// Returns the record's uid, which an event's `target` names.
    fn uid(&self) -> &HierObjectId;
}

macro_rules! record {
    ($($class:ty),+) => {
        $(impl Record for $class {
            fn uid(&self) -> &HierObjectId {
                &self.uid
            }
        })+
    };
}

record!(
    WorkPlanExecution,
    TaskPlanExecution,
    GroupExecution,
    TaskExecution,
    ContextValue,
    Proposal,
    Hold
);

impl Record for ItemExecution {
    fn uid(&self) -> &HierObjectId {
        match self {
            Self::GroupExecution(group) => &group.uid,
            Self::TaskExecution(task) => &task.uid,
        }
    }
}

/// The attributes no change holds: `CONTEXT_VALUE.value`, a clinical value
/// (rule 4), and `WORK_PLAN_EXECUTION.history_head`, which is always the
/// segment that holds the newest event.
// NOTE: PROC 2.0.0 draft, "History model", rule 5: the two attributes a change never holds.
pub const SILENT: [(&str, &str); 2] = [
    ("CONTEXT_VALUE", "value"),
    ("WORK_PLAN_EXECUTION", "history_head"),
];

pub(super) const TYPE: &str = "_type";

/// What an event sets on its target: the attributes it set with their new
/// values, and the names of those it made absent.
#[derive(Debug, Clone, PartialEq)]
pub struct Delta {
    target: HierObjectId,
    change: Map<String, Value>,
    cleared: Vec<String>,
}

impl Delta {
    /// Returns what turns `before` into `after`, or what creates `after`
    /// when `before` is `None`; `None` when nothing changed.
    ///
    /// # Errors
    ///
    /// Returns [`EventRefusal::Record`] when a record does not encode as a
    /// JSON object with its `_type`.
    pub fn of<R: Record>(before: Option<&R>, after: &R) -> Result<Option<Self>, EventRefusal> {
        let mut change = object(after)?;
        let class = class(&change)?.to_owned();
        change.retain(|name, _| !silent(&class, name));
        let mut cleared = Vec::new();
        if let Some(before) = before {
            let before = object(before)?;
            status_change(before.get("status"), change.get("status"))?;
            for (name, value) in before {
                if name == TYPE || silent(&class, &name) {
                    continue;
                }
                match change.get(&name) {
                    None => cleared.push(name),
                    Some(now) if *now == value => {
                        change.remove(&name);
                    }
                    Some(_) => {}
                }
            }
        }
        if change.len() == 1 && cleared.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self {
            target: after.uid().clone(),
            change,
            cleared,
        }))
    }

    /// Returns the record the delta changes.
    #[must_use]
    pub fn target(&self) -> &HierObjectId {
        &self.target
    }

    /// Returns the delta that replaces whatever its target held with
    /// `record`: every attribute it holds, and every other attribute its
    /// class declares in the draft's class table made absent.
    ///
    /// # Errors
    ///
    /// Returns [`EventRefusal::Record`] when the record does not encode or
    /// its class is not in the table.
    pub fn replacing<R: Record>(record: &R) -> Result<Self, EventRefusal> {
        let mut change = object(record)?;
        let class = class(&change)?.to_owned();
        change.retain(|name, _| !silent(&class, name));
        let declared = TABLE
            .classes
            .iter()
            .find(|declared| declared.name == class)
            .ok_or(EventRefusal::Record)?;
        let cleared = declared
            .attributes
            .iter()
            .map(|attribute| attribute.name)
            .filter(|name| !change.contains_key(*name) && !silent(&class, name))
            .map(str::to_owned)
            .collect();
        Ok(Self {
            target: record.uid().clone(),
            change,
            cleared,
        })
    }

    /// Returns the target, the attributes set and those cleared.
    #[must_use]
    pub fn into_parts(self) -> (HierObjectId, Map<String, Value>, Vec<String>) {
        (self.target, self.change, self.cleared)
    }

    /// Returns whether the delta sets or clears `attribute`.
    #[must_use]
    pub fn touches(&self, attribute: &str) -> bool {
        self.change.contains_key(attribute) || self.cleared.iter().any(|name| name == attribute)
    }
}

/// A status changes only out of an open one, or from a terminal one to
/// `entered_in_error`, which never changes ("Enumerations",
/// `EXECUTION_STATUS`).
fn status_change(from: Option<&Value>, to: Option<&Value>) -> Result<(), EventRefusal> {
    const TERMINAL: [&str; 5] = [
        "completed",
        "cancelled",
        "abandoned",
        "failed",
        "entered_in_error",
    ];
    let (Some(from), Some(to)) = (from.and_then(Value::as_str), to.and_then(Value::as_str)) else {
        return Ok(());
    };
    // NOTE: PROC 2.0.0 draft, "Enumerations", EXECUTION_STATUS: a terminal status changes only to entered_in_error, which never changes.
    if from != to
        && TERMINAL.contains(&from)
        && (from == "entered_in_error" || to != "entered_in_error")
    {
        return Err(EventRefusal::Status {
            from: from.to_owned(),
            to: to.to_owned(),
        });
    }
    Ok(())
}

pub(super) fn object<R: serde::Serialize>(record: &R) -> Result<Map<String, Value>, EventRefusal> {
    match serde_json::to_value(record).map_err(|_unencodable| EventRefusal::Record)? {
        Value::Object(map) => Ok(map),
        _ => Err(EventRefusal::Record),
    }
}

fn class(record: &Map<String, Value>) -> Result<&str, EventRefusal> {
    record
        .get(TYPE)
        .and_then(Value::as_str)
        .ok_or(EventRefusal::Record)
}

pub(super) fn silent(class: &str, attribute: &str) -> bool {
    SILENT.contains(&(class, attribute))
}
