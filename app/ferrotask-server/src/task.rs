// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A running execution's tasks to their commits (`docs/architecture.md`
//! sections 8.2 and 9.4).
//!
//! [`transition`] is the task operation `transition` of the PROC 2.0.0
//! draft ("Task operations"): a performer's verb, with the entries the
//! performer committed. A task that commits to an EHR may have its
//! performer's FLAT document committed here, inside the performer's own
//! request and through the CDR port acting for that performer: the
//! composition is built through the task's template, every entry carries
//! the commit key of its task execution in `ENTRY.workflow_id`, the CDR is
//! asked for the key before the write, and the move is recorded only after
//! the CDR holds the composition. A performer's commit is never stored as
//! a commit point. Every entry the move records is placed in the task's
//! patient's EHR (`TASK_EXECUTION.Inv_entries_per_patient`) and recorded in
//! `TASK_EXECUTION.entries` and `TASK_TRANSITION_EVENT.entries`.
//!
//! A system task's output is an engine commit of a running execution:
//! [`output_point`] builds its commit point under the commit key of its
//! task execution, the callback that finishes the task writes it, and the
//! commit lane commits it under the service identity. No
//! specification governs the key or the two kinds of commit: our own design.

use ferrotask_cdr::commit::compose::{
    self, CommitTemplate, ComposeError, FlatDocument, Origin, VersionError,
};
use ferrotask_cdr::commit::key::{CommitKey, KeyError};
use ferrotask_cdr::commit::point::{self, Attempt, AttemptError, Reads};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::cdr::{CdrPort, EhrId, EngineAudit};
use ferrotask_engine::execution::Act;
use ferrotask_engine::lifecycle::Commits;
use ferrotask_engine::patient::{self, PatientRefusal};
use ferrotask_engine::perform::{self, Rights};
use ferrotask_store::executor::task::{TransitionRead, Transitioning};
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::store::Store;
use ferrotask_store::transition::{Applied, Recording};
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::composition::composition::Composition;
use uuid::Uuid;

use crate::commit::{CommitError, Composed, Intent};

/// The commit point name of the entries a task's performer commits.
pub const ENTRIES: &str = "entries";

/// The commit point name of a system task's output.
pub const OUTPUT: &str = "output";

/// A `transition` or an engine commit that was not made.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TaskError {
    /// The store refused the move or could not read or write it.
    #[error(transparent)]
    Executor(#[from] ExecutorError),
    /// The item execution changed since the caller read it.
    #[error("the task execution changed under the transition")]
    Conflict {
        /// The row version the caller expected.
        expected: i64,
    },
    /// The task's item is not in the definition given.
    #[error("the task's item is not in its definition")]
    NotInDefinition,
    /// The task does not commit to an EHR, so it takes no composition.
    #[error("a task that does not commit to an EHR takes no composition")]
    NoCommit,
    /// The composition is built through another template than the task's.
    #[error("the composition is not built through the task's template")]
    Template,
    /// The entries do not belong to the task's patient's EHR, or the task
    /// has none.
    #[error(transparent)]
    Patient(#[from] PatientRefusal),
    /// The composition is refused before the CDR sees it.
    #[error(transparent)]
    Compose(#[from] ComposeError),
    /// The performer's commit did not reach an outcome.
    #[error(transparent)]
    Attempt(#[from] AttemptError),
    /// The CDR could not be asked where an entry is held.
    #[error("the CDR could not place the entries")]
    Cdr(#[source] CdrError),
    /// The committed version names no entry.
    #[error(transparent)]
    Version(#[from] VersionError),
    /// The task's commit key cannot be formed.
    #[error("the task's commit key cannot be formed")]
    Key(#[source] KeyError),
    /// The engine commit's intent could not be written.
    #[error(transparent)]
    Intent(#[from] CommitError),
    /// The act's instant is no RFC 3339 instant.
    #[error("the act's instant is no instant")]
    Instant(#[source] jiff::Error),
}

/// Returns the commit key of the commit point `point` of `task`, a task
/// execution of the work plan execution `execution`.
///
/// The key names the task by its item id as the task path and its
/// execution number as the iteration, which the recovery after a restore
/// reads back ([`ferrotask_store::done`]).
///
/// # Errors
///
/// Returns [`TaskError::Key`] for an item id or point the key cannot carry,
/// or an execution number below zero.
pub fn key(execution: Uuid, task: &TaskExecution, point: &str) -> Result<CommitKey, TaskError> {
    let iteration = u32::try_from(task.execution_number)
        .map_err(|_negative| TaskError::Key(KeyError::Value))?;
    CommitKey::new(execution, task.item_id.as_str(), point, iteration).map_err(TaskError::Key)
}

/// A performer's composition, committed with the move (PROC 2.0.0 draft,
/// rule R11).
#[derive(Clone)]
pub struct PerformerCommit<'a> {
    /// The task's template.
    pub template: &'a CommitTemplate,
    /// The content.
    pub content: Performed,
    /// The committer the contribution's audit names: the performer.
    pub committer: &'a PartyProxy,
    /// The audit description.
    pub description: Option<&'a str>,
}

/// The composition a performer posts: a FLAT document of the task's
/// template, or a canonical `COMPOSITION`.
#[derive(Clone)]
pub enum Performed {
    /// A document in the Simplified Format `openehr-template-id` names.
    Flat(FlatDocument),
    /// A `COMPOSITION` in canonical JSON, which the commit takes.
    Canonical(Box<Composition>),
}

impl std::fmt::Debug for Performed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Flat(_) => "Flat",
            Self::Canonical(_) => "Canonical",
        })
    }
}

impl std::fmt::Debug for PerformerCommit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PerformerCommit")
            .field("template", &self.template.template_id())
            .finish_non_exhaustive()
    }
}

/// A caller's `transition` of one task execution.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    /// The task execution.
    pub task: Uuid,
    /// The task as the caller's request read it, with its execution and its
    /// patient's EHR, which the commit and the placement start from.
    pub read: &'a TransitionRead,
    /// The row version the caller read it at (`If-Match`).
    pub expected: i64,
    /// The verb.
    pub verb: &'a TaskTransition,
    /// The definition the execution runs.
    pub definition: &'a WorkPlan,
    /// The task definitions its tasks refine.
    pub task_definitions: &'a [TaskDefinition],
    /// A FLAT document to commit for the performer, if any.
    pub commit: Option<PerformerCommit<'a>>,
    /// Entries the performer committed beforehand, if any.
    pub entries: Vec<LocatableRef>,
    /// The caller's rights on the task.
    pub rights: Rights,
    /// The caller's comment.
    pub comment: Option<String>,
    /// Who moves it, when and with what coded reason.
    pub act: Act<'a>,
}

/// Applies a caller's `transition`, committing the performer's FLAT
/// document first when the request carries one, through `cdr`, the port
/// acting for that performer.
///
/// The engine's moves after it reach through `service`, the port acting
/// for FerroTASK's service identity, which resolves a reached focus and a
/// parallel repeat's instances (section 9.4).
///
/// The CDR is asked for the commit key before the write, so a retried
/// request adopts the composition an earlier one committed and no key
/// produces two compositions. The move is recorded only after the CDR
/// holds the composition, and every entry it records is placed in the
/// task's patient's EHR first.
///
/// # Errors
///
/// Returns [`TaskError::Conflict`] when the task changed since `expected`,
/// [`TaskError::NoCommit`] or [`TaskError::Template`] for a composition the
/// task does not take, [`TaskError::Patient`] for entries outside the
/// task's patient's EHR, [`TaskError::Compose`] or [`TaskError::Attempt`]
/// for a commit that did not reach the CDR's record, and
/// [`TaskError::Executor`] for a move the draft or the store refuses.
pub async fn transition<P, S>(
    store: &Store,
    cdr: &P,
    service: &S,
    request: Request<'_>,
    recording: Recording<'_>,
) -> Result<Applied, TaskError>
where
    P: CdrPort<Error = CdrError> + Sync,
    S: CdrPort + Sync,
{
    let read = &request.read.task;
    if read.row_version != request.expected {
        return Err(TaskError::Conflict {
            expected: request.expected,
        });
    }
    let work = perform::work_of(
        request.definition,
        request.task_definitions,
        &read.task.item_id,
    )
    .ok_or(TaskError::NotInDefinition)?;
    // NOTE: PROC 2.0.0 draft, REST binding, UPDATE_TASK_TRANSITION.composition: a finish that names an entry of a version that is not complete is refused before anything is committed.
    let mut entries = place(cdr, read.home.as_ref(), request.entries, request.verb).await?;
    if let Some(commit) = request.commit {
        if work.task.commits == Commits::NotToEhr {
            return Err(TaskError::NoCommit);
        }
        if work
            .template
            .as_ref()
            .map(|template| template.value.as_str())
            != Some(commit.template.template_id())
        {
            return Err(TaskError::Template);
        }
        let home = read.home.as_ref().ok_or(PatientRefusal::NoPatient)?;
        let ehr = EhrId::new(home.value());
        let key = key(read.execution_id, &read.task, ENTRIES)?;
        let now = instant(request.act.at)?;
        let composition = match commit.content {
            Performed::Flat(flat) => commit.template.compose(&flat, &key, &Origin::Task, now)?,
            Performed::Canonical(composition) => {
                commit.template.checked(*composition, &key, &Origin::Task)?
            }
        };
        let outcome = point::attempt(
            cdr,
            Attempt {
                ehr: &ehr,
                key: &key,
                reads: Reads::Latest,
                composition: serde_json::value::to_raw_value(&composition)
                    .map_err(CommitError::Json)?,
                committer: commit.committer,
                description: commit.description,
            },
        )
        .await?;
        let written = compose::entries(&composition, outcome.version())?;
        entries.extend(place(cdr, read.home.as_ref(), written, request.verb).await?);
    }
    let applied = executor::task::transition_from(
        store.pool(),
        service,
        request.read,
        Transitioning {
            task: request.task,
            expected: request.expected,
            verb: request.verb,
            definition: request.definition,
            task_definitions: request.task_definitions,
            entries,
            rights: request.rights,
            comment: request.comment,
            act: request.act,
        },
        recording,
    )
    .await
    .map_err(|error| match error {
        ExecutorError::Conflict { expected } => TaskError::Conflict { expected },
        error => TaskError::Executor(error),
    })?;
    Ok(applied)
}

/// Places `entries` in the task's patient's EHR `home`; a `finish` takes
/// only entries of complete composition versions.
async fn place<P>(
    cdr: &P,
    home: Option<&HierObjectId>,
    entries: Vec<LocatableRef>,
    verb: &TaskTransition,
) -> Result<Vec<LocatableRef>, TaskError>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    if entries.is_empty() {
        return Ok(entries);
    }
    let placement = patient::place(cdr, home, entries)
        .await
        .map_err(TaskError::Cdr)?;
    let unfinished = *verb == TaskTransition::Finish && placement.unfinished();
    let entries = placement.into_entries()?;
    if unfinished {
        return Err(PatientRefusal::EntryUnfinished.into());
    }
    Ok(entries)
}

/// The instant of an act.
fn instant(at: &Iso8601DateTime) -> Result<Timestamp, TaskError> {
    at.value.parse().map_err(TaskError::Instant)
}

/// A system task's output, an engine commit of a running execution.
#[derive(Clone, Copy)]
pub struct Output<'a> {
    /// The work plan execution.
    pub execution: Uuid,
    /// The content hash of the definition version it runs, whose halt
    /// holds the point (section 25.10).
    pub artefact_hash: &'a [u8; 32],
    /// The task execution that produced it.
    pub task: &'a TaskExecution,
    /// The EHR the task's entries belong to
    /// ([`ferrotask_store::executor::task::TaskRead::home`]).
    pub home: Option<&'a HierObjectId>,
    /// The EHR the output goes to.
    pub ehr: &'a EhrId,
    /// The task's template.
    pub template: &'a CommitTemplate,
    /// The output, as a FLAT document of the template.
    pub flat: &'a FlatDocument,
    /// What the commit's audit description names.
    pub audit: &'a EngineAudit,
}

impl std::fmt::Debug for Output<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Output")
            .field("execution", &self.execution)
            .field("item_id", &self.task.item_id)
            .finish_non_exhaustive()
    }
}

/// Checks a system task's output and builds its commit point.
///
/// The point is keyed by the commit key of its task execution, for a
/// caller to write in its own transaction: [`crate::callback`] writes it
/// with the callback that finishes the task.
///
/// # Errors
///
/// Returns [`TaskError::Patient`] for an output to an EHR other than the
/// task's patient's, [`TaskError::Key`] for a task the key cannot name and
/// [`TaskError::Intent`] for a composition refused before the CDR sees it.
pub fn output_point(output: &Output<'_>, now: Timestamp) -> Result<Composed, TaskError> {
    patient::commit(output.home, output.ehr)?;
    let key = key(output.execution, output.task, OUTPUT)?;
    Ok(Composed::of(
        &Intent {
            execution: output.execution,
            artefact_hash: output.artefact_hash,
            key: &key,
            origin: &Origin::Task,
            ehr: output.ehr,
            template: output.template,
            flat: output.flat,
            audit: output.audit,
        },
        now,
    )?)
}
