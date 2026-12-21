// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A definition's page props: its heading with the next step its state
//! allows, and the tab asked for, Overview, Approvals, Automation or
//! History (`docs/architecture.md` section 12, "Definitions").
//!
//! An artefact is a definition, never a patient's record, so the page
//! shows no execution and no patient data.

use std::collections::BTreeSet;

use ferrotask_operator_api::artefact::{
    ApprovalRecord, ApprovalState, Described, Handled, LoadReport, MoveKind,
};
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use serde::{Deserialize, Serialize};

use crate::ferrotask::Tag;
use crate::ferrotask::definitions::DefinitionFilter;
use crate::views::definitions::{Definition, Kind};
use crate::views::part::Part;

/// A tab of a definition's page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageTab {
    /// What it is, what it is for and its next step.
    #[default]
    Overview,
    /// Its approval, retirement, grant and withdrawal records.
    Approvals,
    /// Its load report and the grants in force.
    Automation,
    /// Its other versions and the records of this one.
    History,
}

/// The one move a version's state allows next.
// NOTE: `docs/architecture.md` section 12, "Definitions" and "Versions": the console authors development and release candidate versions, and a trusted signer publishes outside FerroTASK.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NextStep {
    /// A development version becomes a release candidate as a new load
    /// under its next `rc` modifier.
    ReleaseCandidate,
    /// A release candidate's digest goes to a trusted signer, and the
    /// signed version is loaded.
    Sign,
    /// A published version waits for an approval by a person who is no
    /// author.
    Approve,
    /// An approved published version is ready to deploy.
    Deploy,
    /// A deprecated version keeps its deployments and takes no new one.
    Deprecated,
    /// A rejected version takes no move.
    Rejected,
    /// A retired version starts no instance and takes no move.
    Retired,
}

impl NextStep {
    /// The step for a version in `lifecycle` with `approval`, a version
    /// with no lifecycle state read as in development.
    #[must_use]
    pub const fn of(lifecycle: Option<LifecycleState>, approval: ApprovalState) -> Self {
        match (approval, lifecycle) {
            (ApprovalState::Retired, _) => Self::Retired,
            (_, Some(LifecycleState::Rejected)) => Self::Rejected,
            (_, Some(LifecycleState::Deprecated)) => Self::Deprecated,
            (ApprovalState::Approved, Some(LifecycleState::Published)) => Self::Deploy,
            (_, Some(LifecycleState::Published)) => Self::Approve,
            (_, Some(LifecycleState::ReleaseCandidate)) => Self::Sign,
            (_, Some(LifecycleState::Development) | None) => Self::ReleaseCandidate,
        }
    }
}

/// A definition's heading: its listing, its name and description, and its
/// next step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Heading {
    /// The artefact as a list row shows it.
    pub definition: Definition,
    /// Its name, the concept part of its identifier when it states none.
    pub name: String,
    /// The purpose its description states, in its original language.
    pub purpose: Option<String>,
    /// The misuse its description warns of.
    pub misuse: Option<String>,
    /// The one move its state allows next.
    pub next: NextStep,
}

/// The members of a definition the heading reads; every other member is
/// left to the pages that draw it.
#[derive(Debug, Default, Deserialize)]
struct Summary {
    #[serde(default)]
    name: Option<Text>,
    #[serde(default)]
    original_language: Option<Code>,
    #[serde(default)]
    description: Option<Description>,
}

/// A `DV_TEXT`.
#[derive(Debug, Deserialize)]
struct Text {
    value: String,
}

/// A `Terminology_code`.
#[derive(Debug, Deserialize)]
struct Code {
    code_string: String,
}

/// A `RESOURCE_DESCRIPTION`.
#[derive(Debug, Deserialize)]
struct Description {
    #[serde(default)]
    details: Vec<Detail>,
}

/// A `RESOURCE_DESCRIPTION_ITEM`.
#[derive(Debug, Deserialize)]
struct Detail {
    #[serde(default)]
    language: Option<Code>,
    #[serde(default)]
    purpose: Option<String>,
    #[serde(default)]
    misuse: Option<String>,
}

impl Heading {
    /// The heading of `described`.
    #[must_use]
    pub fn of(described: &Described) -> Self {
        // NOTE: PROC 2.0.0 draft, "Definition operations": the server loaded the definition, so a member that does not read is one this heading leaves out.
        let summary: Summary = serde_json::from_str(described.definition.get()).unwrap_or_default();
        let definition = Definition::from(described.artefact.clone());
        let name = summary.name.map_or_else(
            || {
                identity(&definition.id, &definition.version)
                    .map_or_else(|| definition.id.clone(), |(_, concept)| concept)
            },
            |name| name.value,
        );
        let language = summary.original_language.map(|code| code.code_string);
        let details = summary.description.map(|description| description.details);
        let detail = details.and_then(|details| {
            let mut details = details.into_iter();
            let first = details.next()?;
            let in_original = |detail: &Detail| {
                detail.language.as_ref().map(|code| &code.code_string) == language.as_ref()
            };
            if in_original(&first) {
                Some(first)
            } else {
                Some(details.find(in_original).unwrap_or(first))
            }
        });
        let next = NextStep::of(definition.lifecycle, definition.approval);
        let (purpose, misuse) =
            detail.map_or((None, None), |detail| (detail.purpose, detail.misuse));
        Self {
            definition,
            name,
            purpose,
            misuse,
            next,
        }
    }

    /// The listing of every loaded version of this definition: its kind
    /// and class under its namespace and concept.
    #[must_use]
    pub fn versions(&self) -> Option<DefinitionFilter> {
        let (namespace, concept) = identity(&self.definition.id, &self.definition.version)?;
        let (kind, class) = match self.definition.kind? {
            Kind::Module => (
                ferrotask_operator_api::settings::schema::ArtefactKind::Cds,
                None,
            ),
            Kind::WorkPlan => (
                ferrotask_operator_api::settings::schema::ArtefactKind::Tp,
                Some(DefinitionClass::WorkPlan),
            ),
            Kind::TaskDefinition => (
                ferrotask_operator_api::settings::schema::ArtefactKind::Tp,
                Some(DefinitionClass::TaskDefinition),
            ),
        };
        Some(DefinitionFilter {
            kind: Some(kind),
            class,
            namespace: Some(namespace),
            concept: Some(concept),
            ..DefinitionFilter::default()
        })
    }
}

/// The namespace and concept of the identifier `id` loaded with the
/// version label `version`, `None` when `id` does not end in that version.
// NOTE: PROC 2.0.0 draft, "Definition identifiers", and CDS 3.0.0 draft, "Module identifiers": `namespace "::" [class "."] concept ".v" version`.
fn identity(id: &str, version: &str) -> Option<(String, String)> {
    let (namespace, rest) = id.split_once("::")?;
    let rest = DefinitionClass::split(rest).map_or(rest, |(_, after)| after);
    let concept = rest.strip_suffix(version)?.strip_suffix(".v")?;
    Some((namespace.to_owned(), concept.to_owned()))
}

/// What an approval record is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecordKind {
    /// An approval for use.
    Approval,
    /// A retirement.
    Retirement,
    /// An A2b grant.
    Grant,
    /// The withdrawal of a grant.
    Withdrawal,
}

/// One approval record as the Approvals and History tabs show it, without
/// its reason, which the audit trail keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    /// The row's id.
    pub uid: String,
    /// What the record is.
    pub kind: RecordKind,
    /// Whether it is in force: the latest approval, or a grant no
    /// withdrawal withdraws.
    pub in_force: bool,
    /// The subject of the person who recorded it.
    pub approver: String,
    /// The role they acted in, for an approval or retirement.
    pub role: Option<String>,
    /// What it covers: each output's action class, a grant's outputs and
    /// tasks, or the grant a withdrawal withdraws.
    pub covers: Vec<String>,
    /// When, RFC 3339.
    pub at: String,
}

/// The records of `read`, newest first as the server lists them.
#[must_use]
pub fn records(read: Vec<ApprovalRecord>) -> Vec<Record> {
    let withdrawn: BTreeSet<String> = read
        .iter()
        .filter_map(|record| match record {
            ApprovalRecord::Withdrawal(withdrawal) => withdrawal.withdraws.clone(),
            ApprovalRecord::Approval(_) | ApprovalRecord::Grant(_) => None,
        })
        .collect();
    let mut latest = true;
    read.into_iter()
        .map(|record| match record {
            ApprovalRecord::Approval(approval) => {
                let retired = approval.state == "retired";
                let in_force = latest && approval.state == "approved";
                latest = false;
                Record {
                    uid: approval.uid,
                    kind: if retired {
                        RecordKind::Retirement
                    } else {
                        RecordKind::Approval
                    },
                    in_force,
                    approver: approval.approver,
                    role: Some(approval.role),
                    covers: approval
                        .action_classes
                        .into_iter()
                        .map(|(output, class)| format!("{output}: {class}"))
                        .collect(),
                    at: approval.at,
                }
            }
            ApprovalRecord::Grant(grant) => Record {
                in_force: !withdrawn.contains(&grant.uid),
                uid: grant.uid,
                kind: RecordKind::Grant,
                approver: grant.approver,
                role: None,
                covers: grant.outputs.into_iter().chain(grant.tasks).collect(),
                at: grant.at,
            },
            ApprovalRecord::Withdrawal(withdrawal) => Record {
                uid: withdrawal.uid,
                kind: RecordKind::Withdrawal,
                in_force: false,
                approver: withdrawal.approver,
                role: None,
                covers: withdrawal.withdraws.into_iter().collect(),
                at: withdrawal.at,
            },
        })
        .collect()
}

/// One engine move of a work plan or task definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveRow {
    /// The name of the plan item that holds it, `None` when no element on
    /// its path has one.
    pub item: Option<String>,
    /// The `id` of the plan item a `priority` move belongs to, which a grant
    /// names; `None` for any other move.
    pub item_id: Option<String>,
    /// The JSON pointer of the element that holds it.
    pub path: String,
    /// What the move is.
    pub kind: MoveKind,
    /// The `CONFIRMATION_POLICY` value in force, absent where none is
    /// stated.
    pub confirmation: Option<String>,
    /// Whether a person confirms it.
    pub person_confirms: bool,
    /// Whether a grant lifts the person's confirmation.
    pub authorisation_lifts: bool,
}

/// The Automation tab: the load report with each move named by its item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    /// The engine moves, in document order.
    pub moves: Vec<MoveRow>,
    /// The outputs with their handling.
    pub outputs: Vec<Handled>,
    /// The dispatches with their handling.
    pub dispatches: Vec<Handled>,
    /// The A2b actions a grant may cover.
    pub grantable: Vec<String>,
    /// Each refused element and why.
    pub refusals: Vec<String>,
}

impl Automation {
    /// The tab of `report` on the definition `described`.
    #[must_use]
    #[expect(
        clippy::disallowed_types,
        reason = "the wire seam: a JSON pointer of the load report is resolved in the definition's JSON"
    )]
    pub fn of(report: LoadReport, described: &Described) -> Self {
        // NOTE: PROC 2.0.0 draft, "Definition operations": the server loaded the definition, so an item it cannot name is drawn by its path.
        let definition: Option<serde_json::Value> =
            serde_json::from_str(described.definition.get()).ok();
        Self {
            moves: report
                .moves
                .into_iter()
                .map(|step| MoveRow {
                    item: definition
                        .as_ref()
                        .and_then(|definition| item_at(definition, &step.path)),
                    item_id: definition
                        .as_ref()
                        .filter(|_| step.kind == MoveKind::Priority)
                        .and_then(|definition| priority_item(definition, &step.path)),
                    path: step.path,
                    kind: step.kind,
                    confirmation: step.confirmation,
                    person_confirms: step.person_confirms,
                    authorisation_lifts: step.authorisation_lifts,
                })
                .collect(),
            outputs: report.outputs,
            dispatches: report.dispatches,
            grantable: report.a2b,
            refusals: report.refusals,
        }
    }
}

/// The outputs and operations of `report` an approval confirms: each with
/// a declared action class.
#[must_use]
pub fn confirms(report: LoadReport) -> Vec<Handled> {
    report
        .outputs
        .into_iter()
        .chain(report.dispatches)
        .filter(|handled| handled.class.is_some())
        .collect()
}

/// The `id` of the plan item whose `priority` `pointer` names.
#[expect(
    clippy::disallowed_types,
    reason = "the wire seam: a JSON pointer of the load report is resolved in the definition's JSON"
)]
fn priority_item(definition: &serde_json::Value, pointer: &str) -> Option<String> {
    definition
        .pointer(pointer.strip_suffix("/priority")?)?
        .get("id")?
        .as_str()
        .map(str::to_owned)
}

/// The `name` of the nearest element of `definition` on `pointer`'s path
/// that has one.
#[expect(
    clippy::disallowed_types,
    reason = "the wire seam: a JSON pointer of the load report is resolved in the definition's JSON"
)]
fn item_at(definition: &serde_json::Value, pointer: &str) -> Option<String> {
    let mut path = pointer;
    loop {
        let name = definition
            .pointer(path)
            .and_then(|element| element.pointer("/name/value"))
            .and_then(serde_json::Value::as_str);
        if let Some(name) = name {
            return Some(name.to_owned());
        }
        path = path.rsplit_once('/')?.0;
    }
}

/// The body of a definition's page, by its tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "tab")]
pub enum Body {
    /// The Overview tab.
    #[serde(rename_all = "camelCase")]
    Overview {
        /// The work plans that use a task definition or decision module,
        /// `None` for a work plan.
        used_by: Option<Part<Vec<Definition>>>,
    },
    /// The Approvals tab.
    Approvals {
        /// The records, newest first.
        records: Part<Vec<Record>>,
    },
    /// The Automation tab.
    Automation {
        /// The load report.
        report: Part<Automation>,
        /// The grants in force.
        grants: Part<Vec<Record>>,
    },
    /// The History tab.
    History {
        /// Every loaded version, latest first.
        versions: Part<Vec<Definition>>,
        /// The records of this version, newest first.
        records: Part<Vec<Record>>,
    },
}

/// A definition's page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    /// The tab asked for.
    pub tab: PageTab,
    /// The heading.
    pub definition: Part<Heading>,
    /// The tag a lifecycle move names, `None` when the heading did not
    /// read or its answer carried none.
    pub tag: Option<Tag>,
    /// Whether the signed-in operator is among the authors, whom the
    /// approve dialog warns that the server refuses them (section 10.2).
    pub authored: bool,
    /// The outputs and operations an approval confirms with their declared
    /// class, read when the next step is the approval.
    pub confirms: Option<Part<Vec<Handled>>>,
    /// The tab's body, `None` when the heading did not read.
    pub body: Option<Body>,
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::artefact::{ApprovalState, Described};
    use ferrotask_operator_api::lifecycle::LifecycleState;

    use super::{Heading, NextStep, identity, item_at};

    #[test]
    fn each_state_has_its_one_next_step() {
        use ApprovalState::{Approved, Draft, Retired};
        use LifecycleState::{Deprecated, Development, Published, Rejected, ReleaseCandidate};
        for (lifecycle, approval, step) in [
            (None, Draft, NextStep::ReleaseCandidate),
            (Some(Development), Draft, NextStep::ReleaseCandidate),
            (Some(ReleaseCandidate), Draft, NextStep::Sign),
            (Some(Published), Draft, NextStep::Approve),
            (Some(Published), Approved, NextStep::Deploy),
            (Some(Deprecated), Approved, NextStep::Deprecated),
            (Some(Rejected), Draft, NextStep::Rejected),
            (Some(Published), Retired, NextStep::Retired),
        ] {
            assert_eq!(
                step,
                NextStep::of(lifecycle, approval),
                "{lifecycle:?} {approval:?}"
            );
        }
    }

    #[test]
    fn the_concept_is_read_between_the_namespace_and_the_version() {
        assert_eq!(
            Some((String::from("org.example"), String::from("round"))),
            identity(
                "org.example::openEHR-PROC-WORK_PLAN.round.v1.0.0-rc.1",
                "1.0.0-rc.1"
            )
        );
        assert_eq!(
            Some((String::from("org.example"), String::from("qsofa"))),
            identity("org.example::qsofa.v2.0.0", "2.0.0")
        );
        assert_eq!(None, identity("org.example::qsofa.v2.0.0", "2.0.1"));
    }

    #[test]
    fn the_heading_names_the_definition_and_its_purpose_in_its_original_language() {
        let described: Described = serde_json::from_str(
            r#"{"content_hash":"ab","kind":"tp","declared_id":"org.example::openEHR-PROC-WORK_PLAN.round.v1.0.0",
            "version_label":"1.0.0","authors":["Sam Example"],"approval_state":"draft","uploaded_at":"2026-12-01T10:00:00Z",
            "definition":{"name":{"value":"Ward round"},"original_language":{"code_string":"nl"},
            "description":{"details":[{"language":{"code_string":"en"},"purpose":"Example"},
            {"language":{"code_string":"nl"},"purpose":"Voorbeeld","misuse":"Geen"}]}}}"#,
        )
        .expect("the answer reads");
        let heading = Heading::of(&described);
        assert_eq!("Ward round", heading.name);
        assert_eq!(Some("Voorbeeld"), heading.purpose.as_deref());
        assert_eq!(Some("Geen"), heading.misuse.as_deref());
        assert_eq!(NextStep::ReleaseCandidate, heading.next);
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the test builds the definition's JSON the seam reads"
    )]
    fn a_move_is_named_by_the_nearest_item_on_its_path() {
        let definition: serde_json::Value = serde_json::from_str(
            r#"{"name":{"value":"Round"},"plans":[{"definition":{"items":[
            {"name":{"value":"Triage"},"priority":{"value":1}},{"wait":true}]}}]}"#,
        )
        .expect("the definition reads");
        assert_eq!(
            Some("Triage"),
            item_at(&definition, "/plans/0/definition/items/0/priority").as_deref()
        );
        assert_eq!(
            Some("Round"),
            item_at(&definition, "/plans/0/definition/items/1").as_deref()
        );
        assert_eq!(None, item_at(&serde_json::Value::Null, "/plans/0"));
    }

    #[test]
    fn a_module_with_no_name_is_named_by_its_concept() {
        let described: Described = serde_json::from_str(
            r#"{"content_hash":"ab","kind":"cds","declared_id":"org.example::qsofa.v2.0.0",
            "version_label":"2.0.0","authors":[],"approval_state":"approved","lifecycle_state":"published",
            "uploaded_at":"2026-12-01T10:00:00Z","definition":{"id":"org.example::qsofa.v2.0.0"}}"#,
        )
        .expect("the answer reads");
        let heading = Heading::of(&described);
        assert_eq!("qsofa", heading.name);
        assert_eq!(None, heading.purpose);
        assert_eq!(NextStep::Deploy, heading.next);
    }
}
