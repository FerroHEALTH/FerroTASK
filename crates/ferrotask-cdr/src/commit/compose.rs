// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An engine commit's composition, built through the customer's Web Template
//! with `openehr-sdt` and checked as an RM instance before it is sent
//! (`docs/architecture.md` section 9.4).
//!
//! The composition is built from a FLAT document (ITS-REST 1.1.0 Simplified
//! Formats), each entry is stamped with the commit key in `workflow_id` and,
//! for a decision module's output, with the module in `guideline_id` or, on
//! an `ADMIN_ENTRY`, in `feeder_audit`. The stamped composition is then
//! checked against the RM invariants, the openEHR terminology and the
//! template, so a malformed composition is refused with its path before the
//! CDR sees it. No error names a value: an `openehr-sdt` message can quote
//! the value it refused, so only its path and kind are kept. Our own design.

use std::fmt;

use jiff::Timestamp;
use openehr_base::containers::NonEmptyVec;
use openehr_base::v1_3::base_types::identification::generic_id::GenericId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_id::ObjectId;
use openehr_base::v1_3::base_types::identification::object_ref::{ObjectRef, ObjectRefData};
use openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId;
use openehr_base::v1_3::base_types::identification::uid_based_id::UidBasedId;
use openehr_rm::v1_2::common::archetyped::feeder_audit::FeederAudit;
use openehr_rm::v1_2::common::archetyped::feeder_audit_details::FeederAuditDetails;
use openehr_rm::v1_2::composition::composition::Composition;
use openehr_rm::v1_2::composition::content::content_item::ContentItem;
use openehr_rm::v1_2::data_types::basic::dv_identifier::DvIdentifier;
use openehr_sdt::flat::convert::submitted_rm_from_flat;
use openehr_sdt::flat::error::FlatError;
use openehr_sdt::flat::webtemplate::builder::build_web_template;
use openehr_sdt::flat::webtemplate::model::{WebTemplate, WebTemplateNode};
use openehr_sdt::rm_instance::{ValidationKind, validate_composition_typed};

use ferrotask_engine::cdr::VersionUid;

use crate::commit::key::{CommitKey, NAMESPACE};

/// The system id FerroTASK names itself by in a `FEEDER_AUDIT`, and the
/// issuer of the identifiers it writes there.
pub const SYSTEM_ID: &str = "ferrotask";

/// The `GENERIC_ID.scheme` of an artefact reference: `<id>::<sha256>`.
pub const ARTEFACT_SCHEME: &str = "ferrotask-artefact";

/// The `DV_IDENTIFIER.type` of a decision module named in a `FEEDER_AUDIT`.
pub const MODULE_IDENTIFIER_TYPE: &str = "cds-module";

/// The `OBJECT_REF.type` of a decision module named in `guideline_id`: the
/// CDS 3.0.0 draft's module class.
pub const MODULE_TYPE: &str = "DECISION_MODULE";

/// A FLAT document (ITS-REST 1.1.0 Simplified Formats): each simplified
/// path to its value.
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT document is a JSON object of path to value, the Simplified Formats seam"
)]
pub type FlatDocument = serde_json::Map<String, serde_json::Value>;

/// The RM attribute that carries the commit key.
const WORKFLOW_ID: &str = "workflow_id";

/// What produced a commit's content.
#[derive(Clone, PartialEq, Eq)]
pub enum Origin {
    /// A task's own work: a system task's output or a termination record.
    /// The entries carry the key alone.
    Task,
    /// A decision module's output, by its id and content hash.
    Module {
        /// The module's id.
        id: String,
        /// The SHA-256 of its content.
        hash: [u8; 32],
    },
}

impl fmt::Debug for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Task => f.write_str("Task"),
            Self::Module { id, hash } => write!(f, "Module({id}::{})", hex::encode(hash)),
        }
    }
}

/// One violation of the RM instance check, by path and kind, with no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The RM path of the offending node, or the template's AQL path for a
    /// template violation.
    pub path: String,
    /// What is violated.
    pub kind: ValidationKind,
}

/// Why a composition is refused before the CDR sees it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ComposeError {
    /// The template constrains `ENTRY.workflow_id`, which FerroTASK sets on
    /// every entry it commits (Q13).
    #[error("the template constrains workflow_id at {path}")]
    WorkflowIdConstrained {
        /// The AQL path of the entry whose `workflow_id` is constrained.
        path: String,
    },
    /// The Web Template could not be built from the operational template.
    #[error("no Web Template can be built from the operational template")]
    Template,
    /// The FLAT document does not build a composition of the template.
    #[error("the FLAT document does not build a composition{}", at(.path.as_deref()))]
    Flat {
        /// The FLAT path refused, when the refusal names one.
        path: Option<String>,
    },
    /// The composition holds no `ENTRY`, so no entry carries the key.
    #[error("the composition holds no entry to carry the commit key")]
    NoEntry,
    /// The composition holds a `GENERIC_ENTRY`, which has no `workflow_id`.
    #[error("the composition holds a GENERIC_ENTRY, which cannot carry the commit key")]
    GenericEntry,
    /// The composition fails the RM instance check.
    #[error("the composition fails the RM instance check at {}", .violations.first().map_or("", |v| v.path.as_str()))]
    Invalid {
        /// Every violation, in the order found.
        violations: Vec<Violation>,
    },
}

/// Renders ` at <path>` when there is a path.
fn at(path: Option<&str>) -> String {
    path.map_or_default(|path| format!(" at {path}"))
}

/// A template FerroTASK commits through: its Web Template, checked to leave
/// `ENTRY.workflow_id` to FerroTASK.
#[derive(Clone)]
pub struct CommitTemplate(Box<WebTemplate>);

impl fmt::Debug for CommitTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CommitTemplate")
            .field(&self.0.template_id)
            .finish()
    }
}

impl CommitTemplate {
    /// Takes the Web Template `web`.
    ///
    /// # Errors
    ///
    /// Returns [`ComposeError::WorkflowIdConstrained`] when the template
    /// constrains or removes `ENTRY.workflow_id` on any entry.
    pub fn new(web: WebTemplate) -> Result<Self, ComposeError> {
        if let Some(path) = constrained_workflow_id(&web.tree) {
            return Err(ComposeError::WorkflowIdConstrained { path });
        }
        Ok(Self(Box::new(web)))
    }

    /// Builds the template from the ADL 1.4 OPT `xml`.
    ///
    /// # Errors
    ///
    /// Returns [`ComposeError::Template`] when the OPT does not read or
    /// builds no Web Template, and what [`CommitTemplate::new`] returns.
    pub fn from_opt14(xml: &str) -> Result<Self, ComposeError> {
        let opt = openehr_its::opt14::from_xml(xml).map_err(|_unread| ComposeError::Template)?;
        let web = build_web_template(&opt).map_err(|_unbuilt| ComposeError::Template)?;
        Self::new(web)
    }

    /// Returns the template id.
    #[must_use]
    pub fn template_id(&self) -> &str {
        &self.0.template_id
    }

    /// Returns the FLAT path and RM type of the node at the composition
    /// path `path`, the `OUTPUT_TARGET.path` of a decision module's output
    /// (CDS 3.0.0 draft master09); `None` when no node has that path.
    ///
    /// The FLAT path joins the node ids from the root, each at its first
    /// occurrence (ITS-REST 1.1.0 Simplified Formats, "FLAT format").
    #[must_use]
    pub fn target(&self, path: &str) -> Option<Target> {
        let mut ids = Vec::new();
        find(&self.0.tree, path, &mut ids).map(|rm_type| Target {
            flat: ids.join("/"),
            rm_type,
        })
    }

    /// Returns the FLAT fields of the composition's `category` when the
    /// template admits exactly one code, which a composition built for a
    /// decision module's output then carries.
    #[must_use]
    pub fn category(&self) -> FlatDocument {
        let mut fields = FlatDocument::new();
        let root = &self.0.tree;
        let Some(category) = root.children.iter().find(|node| node.id == "category") else {
            return fields;
        };
        let coded: Vec<_> = category
            .inputs
            .iter()
            .flat_map(|input| input.list.iter())
            .collect();
        if let [only] = coded.as_slice() {
            let at = format!("{}/category", root.id);
            fields.insert(format!("{at}|code"), only.value.clone().into());
            fields.insert(format!("{at}|terminology"), "openehr".into());
            if let Some(label) = &only.label {
                fields.insert(format!("{at}|value"), label.clone().into());
            }
        }
        fields
    }

    /// Builds the composition of `flat` through the template, stamps every
    /// entry with `key` and `origin`, and checks it as an RM instance.
    ///
    /// `now` is the default of `ctx/time` (ITS-REST 1.1.0 Simplified
    /// Formats, "Context").
    ///
    /// # Errors
    ///
    /// Returns [`ComposeError`] for a FLAT document that builds no
    /// composition, a composition with no entry or with a `GENERIC_ENTRY`,
    /// and a composition the RM instance check refuses, with every
    /// violation's path.
    pub fn compose(
        &self,
        flat: &FlatDocument,
        key: &CommitKey,
        origin: &Origin,
        now: Timestamp,
    ) -> Result<Composition, ComposeError> {
        let composition =
            submitted_rm_from_flat(flat, &self.0, &now.to_string()).map_err(|refused| {
                ComposeError::Flat {
                    path: flat_path(&refused),
                }
            })?;
        self.checked(composition, key, origin)
    }

    /// Stamps every entry of the canonical `composition` with `key` and
    /// `origin`, and checks it as an RM instance of the template.
    ///
    /// # Errors
    ///
    /// Returns [`ComposeError`] for a composition with no entry or with a
    /// `GENERIC_ENTRY`, and one the RM instance check refuses, with every
    /// violation's path.
    pub fn checked(
        &self,
        mut composition: Composition,
        key: &CommitKey,
        origin: &Origin,
    ) -> Result<Composition, ComposeError> {
        let entries = stamp(&mut composition, key, origin)?;
        let violations: Vec<Violation> = validate_composition_typed(&composition, &self.0)
            .into_iter()
            .map(|message| Violation {
                path: message.path,
                kind: message.kind,
            })
            .collect();
        if !violations.is_empty() {
            return Err(ComposeError::Invalid { violations });
        }
        if entries == 0 {
            return Err(ComposeError::NoEntry);
        }
        Ok(composition)
    }
}

/// A template node a decision module's output is written to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Its FLAT path.
    pub flat: String,
    /// Its RM type.
    pub rm_type: String,
}

/// Finds the node at the AQL path `path` under `node`, pushing each node
/// id on the way, and returns its RM type.
fn find(node: &WebTemplateNode, path: &str, ids: &mut Vec<String>) -> Option<String> {
    ids.push(node.id.clone());
    if node.aql_path == path {
        return Some(node.rm_type.clone());
    }
    for child in &node.children {
        if path.starts_with(child.aql_path.as_str())
            && let Some(found) = find(child, path, ids)
        {
            return Some(found);
        }
    }
    ids.pop();
    None
}

/// Why the entries of a committed composition cannot be named.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the composition's version uid is no OBJECT_VERSION_ID")]
pub struct VersionError;

/// Returns a `LOCATABLE_REF` to each entry of `composition`, committed as
/// `version`, in document order.
///
/// Each names namespace `local`, the entry's RM class as its type and its
/// archetype path within the composition, the form
/// `TASK_TRANSITION_EVENT.entries` records them in.
///
/// # Errors
///
/// Returns [`VersionError`] when `version` is no `OBJECT_VERSION_ID`.
pub fn entries(
    composition: &Composition,
    version: &VersionUid,
) -> Result<Vec<LocatableRef>, VersionError> {
    let id = ObjectVersionId::try_from(version.as_str()).map_err(|_unread| VersionError)?;
    let mut found = Vec::new();
    if let Some(content) = &composition.content {
        entry_paths(content, "/content", &mut found);
    }
    Ok(found
        .into_iter()
        .map(|(class, path)| LocatableRef {
            namespace: LOCAL.to_owned(),
            r#type: class.to_owned(),
            id: UidBasedId::ObjectVersionId(id.clone()),
            path: Some(path),
        })
        .collect())
}

/// Returns the RM class of each entry of `composition`, in document order.
#[must_use]
pub fn entry_classes(composition: &Composition) -> Vec<&'static str> {
    let mut found = Vec::new();
    if let Some(content) = &composition.content {
        entry_paths(content, "/content", &mut found);
    }
    found.into_iter().map(|(class, _)| class).collect()
}

/// The `OBJECT_REF.namespace` of an entry in the CDR's own EHR.
const LOCAL: &str = "local";

/// Collects the RM class and path of each entry under `items`, at `at`.
fn entry_paths(
    items: &NonEmptyVec<ContentItem>,
    at: &str,
    found: &mut Vec<(&'static str, String)>,
) {
    for item in items {
        let (class, node) = match item {
            ContentItem::Section(section) => {
                let path = format!("{at}[{}]", section.archetype_node_id);
                if let Some(items) = &section.items {
                    entry_paths(items, &format!("{path}/items"), found);
                }
                continue;
            }
            ContentItem::GenericEntry(entry) => ("GENERIC_ENTRY", &entry.archetype_node_id),
            ContentItem::Observation(entry) => ("OBSERVATION", &entry.archetype_node_id),
            ContentItem::Evaluation(entry) => ("EVALUATION", &entry.archetype_node_id),
            ContentItem::Instruction(entry) => ("INSTRUCTION", &entry.archetype_node_id),
            ContentItem::Action(entry) => ("ACTION", &entry.archetype_node_id),
            ContentItem::AdminEntry(entry) => ("ADMIN_ENTRY", &entry.archetype_node_id),
        };
        found.push((class, format!("{at}[{node}]")));
    }
}

/// Returns the AQL path of the first entry node that constrains or removes
/// `workflow_id`.
fn constrained_workflow_id(node: &WebTemplateNode) -> Option<String> {
    let constrains = node
        .prohibited_attributes
        .iter()
        .any(|attribute| attribute == WORKFLOW_ID)
        || node.children.iter().any(|child| child.id == WORKFLOW_ID);
    if constrains {
        return Some(node.aql_path.clone());
    }
    node.children
        .iter()
        .chain(&node.alternatives)
        .find_map(constrained_workflow_id)
}

/// Returns the FLAT path a refusal names, when it names one.
fn flat_path(refused: &FlatError) -> Option<String> {
    match refused {
        FlatError::UnevaluablePattern { path, .. }
        | FlatError::UnevaluableSlot { path, .. }
        | FlatError::MalformedPath { path, .. }
        | FlatError::ValueWithoutInput { path, .. }
        | FlatError::UnknownSuffix { path, .. }
        | FlatError::CodeNotInValueSet { path, .. }
        | FlatError::NoSimplifiedForm { path, .. }
        | FlatError::InvalidValue { path, .. }
        | FlatError::RawWithoutType { path, .. }
        | FlatError::InvalidRaw { path, .. }
        | FlatError::RawDecode { path, .. }
        | FlatError::UnknownPath(path)
        | FlatError::OtherSuffixConflict(path)
        | FlatError::OtherOnClosedValueSet(path)
        | FlatError::UnknownContext(path) => Some(path.clone()),
        FlatError::MissingRequiredSuffix { key, .. } => Some(key.clone()),
        _ => None,
    }
}

/// Stamps every entry of `composition` with `key` and `origin`, and returns
/// how many entries it stamped.
fn stamp(
    composition: &mut Composition,
    key: &CommitKey,
    origin: &Origin,
) -> Result<usize, ComposeError> {
    let mut entries = 0_usize;
    if let Some(content) = composition.content.as_mut() {
        stamp_items(content, key, origin, &mut entries)?;
    }
    Ok(entries)
}

/// Stamps the entries of `items`, descending into sections.
fn stamp_items(
    items: &mut NonEmptyVec<ContentItem>,
    key: &CommitKey,
    origin: &Origin,
    entries: &mut usize,
) -> Result<(), ComposeError> {
    for item in items.iter_mut() {
        let workflow_id = Some(Box::new(key.workflow_id()));
        match item {
            ContentItem::Section(section) => {
                if let Some(items) = section.items.as_mut() {
                    stamp_items(items, key, origin, entries)?;
                }
                continue;
            }
            ContentItem::GenericEntry(_) => return Err(ComposeError::GenericEntry),
            ContentItem::Observation(entry) => {
                entry.workflow_id = workflow_id;
                entry.guideline_id = guideline_id(origin);
            }
            ContentItem::Evaluation(entry) => {
                entry.workflow_id = workflow_id;
                entry.guideline_id = guideline_id(origin);
            }
            ContentItem::Instruction(entry) => {
                entry.workflow_id = workflow_id;
                entry.guideline_id = guideline_id(origin);
            }
            ContentItem::Action(entry) => {
                entry.workflow_id = workflow_id;
                entry.guideline_id = guideline_id(origin);
            }
            ContentItem::AdminEntry(entry) => {
                entry.workflow_id = workflow_id;
                if let Some(audit) = feeder_audit(origin) {
                    entry.feeder_audit = Some(Box::new(audit));
                }
            }
        }
        *entries += 1;
    }
    Ok(())
}

/// Returns the artefact reference `<id>::<sha256>` of a module.
#[must_use]
pub fn artefact_reference(id: &str, hash: &[u8; 32]) -> String {
    format!("{id}::{}", hex::encode(hash))
}

/// Returns the `guideline_id` of a care entry produced by `origin`.
fn guideline_id(origin: &Origin) -> Option<Box<ObjectRef>> {
    match origin {
        Origin::Task => None,
        Origin::Module { id, hash } => Some(Box::new(ObjectRef::ObjectRef(ObjectRefData {
            namespace: NAMESPACE.to_owned(),
            r#type: MODULE_TYPE.to_owned(),
            id: ObjectId::GenericId(GenericId {
                value: artefact_reference(id, hash),
                scheme: ARTEFACT_SCHEME.to_owned(),
            }),
        }))),
    }
}

/// Returns the `feeder_audit` of an `ADMIN_ENTRY` produced by `origin`,
/// which has no `guideline_id` in RM 1.1.0 (`docs/architecture.md` section
/// 9.4).
fn feeder_audit(origin: &Origin) -> Option<FeederAudit> {
    match origin {
        Origin::Task => None,
        Origin::Module { id, hash } => Some(FeederAudit {
            originating_system_item_ids: Some(vec![DvIdentifier {
                issuer: Some(SYSTEM_ID.to_owned()),
                assigner: None,
                id: artefact_reference(id, hash),
                r#type: Some(MODULE_IDENTIFIER_TYPE.to_owned()),
            }]),
            feeder_system_item_ids: None,
            original_content: None,
            originating_system_audit: Box::new(FeederAuditDetails {
                system_id: SYSTEM_ID.to_owned(),
                location: None,
                subject: None,
                provider: None,
                time: None,
                version_id: None,
                other_details: None,
            }),
            feeder_system_audit: None,
        }),
    }
}
