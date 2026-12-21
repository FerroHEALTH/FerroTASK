// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definitions lists' props: the tab, the lifecycle filter, the order
//! and one page of the artefacts.
//!
//! An artefact is a definition, never a patient's record, so a row names
//! its identifier, kind, version, lifecycle and approval state, authors and
//! upload time, and no execution (`docs/architecture.md` section 12,
//! "Definitions").

use ferrotask_operator_api::artefact::{ApprovalState, Artefact};
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use serde::Serialize;

use crate::ferrotask::definitions::DefinitionFilter;
use crate::views::executions::Order;
use crate::views::page_size::PageSize;
use crate::views::part::Part;

/// A tab of the definitions lists, one per sidebar entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Tab {
    /// Every artefact.
    #[default]
    All,
    /// The work plan definitions.
    WorkPlans,
    /// The decision modules.
    Modules,
    /// The task definitions.
    TaskDefinitions,
}

impl Tab {
    /// The tab the address segment after `/definitions/` names.
    #[must_use]
    pub fn named(segment: &str) -> Option<Self> {
        match segment {
            "work-plans" => Some(Self::WorkPlans),
            "modules" => Some(Self::Modules),
            "task-definitions" => Some(Self::TaskDefinitions),
            _ => None,
        }
    }

    /// The artefacts the tab lists.
    #[must_use]
    pub const fn filter(self, lifecycle_state: Option<LifecycleState>) -> DefinitionFilter {
        let (kind, class) = match self {
            Self::All => (None, None),
            Self::WorkPlans => (Some(ArtefactKind::Tp), Some(DefinitionClass::WorkPlan)),
            Self::Modules => (Some(ArtefactKind::Cds), None),
            Self::TaskDefinitions => (
                Some(ArtefactKind::Tp),
                Some(DefinitionClass::TaskDefinition),
            ),
        };
        DefinitionFilter {
            kind,
            class,
            lifecycle_state,
            namespace: None,
            concept: None,
            dependency: None,
        }
    }
}

/// What an artefact is, as a row names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// A work plan definition.
    WorkPlan,
    /// A task definition.
    TaskDefinition,
    /// A decision module.
    Module,
}

/// One artefact as a list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    /// Its content hash, which tells two versions under one identifier
    /// apart.
    pub hash: String,
    /// The complete identifier it declares.
    pub id: String,
    /// What it is; `None` for a Task Planning identifier of neither class.
    pub kind: Option<Kind>,
    /// Its version label.
    pub version: String,
    /// The lifecycle state it is in now, `None` when it has none.
    pub lifecycle: Option<LifecycleState>,
    /// Its approval state.
    pub approval: ApprovalState,
    /// The identities its description names as its authors.
    pub authors: Vec<String>,
    /// When it was uploaded, RFC 3339.
    pub uploaded: String,
}

impl From<Artefact> for Definition {
    fn from(artefact: Artefact) -> Self {
        let kind = match artefact.kind {
            ArtefactKind::Cds => Some(Kind::Module),
            ArtefactKind::Tp => match DefinitionClass::of(&artefact.declared_id) {
                Some(DefinitionClass::WorkPlan) => Some(Kind::WorkPlan),
                Some(DefinitionClass::TaskDefinition) => Some(Kind::TaskDefinition),
                None => None,
            },
        };
        Self {
            hash: artefact.content_hash,
            id: artefact.declared_id,
            kind,
            version: artefact.version_label,
            lifecycle: artefact.lifecycle_state,
            approval: artefact.approval_state,
            authors: artefact.authors,
            uploaded: artefact.uploaded_at,
        }
    }
}

/// One page of a tab's artefacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    /// The artefacts of the page.
    pub definitions: Vec<Definition>,
    /// Whether a page follows.
    pub more: bool,
}

impl Listed {
    /// The page of `read`, which holds one artefact past `size` when a
    /// page follows.
    #[must_use]
    pub fn of(read: Vec<Artefact>, size: usize) -> Self {
        let more = read.len() > size;
        Self {
            definitions: read.into_iter().take(size).map(Definition::from).collect(),
            more,
        }
    }
}

/// The definitions list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// The tab shown.
    pub tab: Tab,
    /// The lifecycle state the list keeps, every state when `None`.
    pub lifecycle: Option<LifecycleState>,
    /// The order of the page.
    pub order: Order,
    /// The zero-based page shown.
    pub page: u32,
    /// The rows of a page.
    pub size: PageSize,
    /// The artefacts of the page.
    pub listed: Part<Listed>,
}
