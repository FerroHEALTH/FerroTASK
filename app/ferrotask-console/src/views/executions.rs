// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executions list's props: the tab, its counts and one page of it.
//!
//! Each execution is shown by its uid, the work plan it runs, its status,
//! when it was created and what it needs attention for, never by its
//! subject (`docs/architecture.md` section 12).

use ferrotask_operator_api::execution::{ExecutionPage, ExecutionSummary};
use serde::Serialize;

use crate::views::overview::Counts;
use crate::views::page_size::PageSize;
use crate::views::part::Part;

/// What an execution needs attention for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attention {
    /// The condition, as the operator API names it.
    pub condition: &'static str,
    /// Since when it holds, RFC 3339.
    pub since: Option<String>,
    /// The code a refused callback was answered with.
    pub refusal: Option<String>,
    /// The name of the task it is about.
    pub task: Option<String>,
    /// When that task is due, RFC 3339.
    pub due: Option<String>,
}

/// One execution that needs attention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Execution {
    /// Its uid.
    pub uid: String,
    /// The `DEFINITION_ID` of the work plan it runs.
    pub definition: String,
    /// Its status.
    pub status: String,
    /// When it was created, RFC 3339.
    pub created: String,
    /// What it needs attention for.
    pub attention: Option<Attention>,
}

/// The executions of a page, in its order.
#[must_use]
pub fn executions(page: ExecutionPage) -> Vec<Execution> {
    rows(page.executions)
}

/// The rows of `executions`, in their order.
fn rows(executions: Vec<ExecutionSummary>) -> Vec<Execution> {
    executions
        .into_iter()
        .map(|execution| Execution {
            uid: execution.uid,
            definition: execution.definition,
            status: execution.status,
            created: execution.created_time,
            attention: execution.attention.map(|attention| {
                let (task, due) = attention
                    .task
                    .map_or((None, None), |task| (Some(task.name), task.due_time));
                Attention {
                    condition: attention.condition.as_str(),
                    since: attention.since,
                    refusal: attention.refusal,
                    task,
                    due,
                }
            }),
        })
        .collect()
}

/// A tab of the executions list (`docs/architecture.md` section 12).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Tab {
    /// The executions that need attention, the list's first tab.
    #[default]
    Attention,
    /// The executions in `active`.
    Active,
    /// The executions in a terminal status.
    Ended,
    /// Every execution, with a status filter.
    All,
}

impl Tab {
    /// The tab `text` names.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        match text {
            "attention" => Some(Self::Attention),
            "active" => Some(Self::Active),
            "ended" => Some(Self::Ended),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// One page of a tab's executions and the continuation of the next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    /// The executions of the page.
    pub executions: Vec<Execution>,
    /// The continuation of the next page, when there is one.
    pub next: Option<String>,
}

impl From<ExecutionPage> for Listed {
    fn from(page: ExecutionPage) -> Self {
        Self {
            executions: rows(page.executions),
            next: page.continuation,
        }
    }
}

/// The order a list is drawn in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    /// The key, `created` or `status`.
    pub key: &'static str,
    /// Whether it runs from the last to the first.
    pub descending: bool,
}

/// The executions list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// The tab shown.
    pub tab: Tab,
    /// The counts of the tabs.
    pub counts: Part<Counts>,
    /// The page of the tab.
    pub page: Part<Listed>,
    /// The continuations of the pages before this one, in order.
    pub trail: Vec<String>,
    /// The order of the page.
    pub order: Order,
    /// The statuses the All tab keeps, every status when empty.
    pub statuses: Vec<String>,
    /// The rows of a page.
    pub size: PageSize,
}
