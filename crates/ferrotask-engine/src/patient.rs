// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The EHR a task's entries belong to (PROC 2.0.0 draft, "Group subjects",
//! item "Commits per patient", `TASK_EXECUTION.Inv_entries_per_patient`).
//!
//! [`home`] finds the one EHR every entry a task execution commits, or a
//! dispatch target reports for it, belongs to: the execution's `ehr_id`
//! for an individual subject, otherwise the `ehr_id` of the task execution
//! or of its nearest enclosing item execution that has one. [`commit`]
//! refuses a commit the engine makes to any other EHR. [`place`] asks the
//! CDR whether each entry is held in that EHR, and the [`Placement`] it
//! returns refuses the entries of a `transition` and answers
//! [`crate::dispatch::exchange::callback`] for a callback's entries, so a
//! commit or a callback for another EHR is refused before anything is
//! stored.

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::uid_based_id::UidBasedId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;

use crate::cdr::{CdrPort, EhrId, LifecycleCode, VersionAt, VersionContent, VersionUid};

/// Why an entry or a commit is refused for the task's patient.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PatientRefusal {
    /// The task execution has entries but no EHR to hold them: no patient
    /// focus on it or on an enclosing item execution.
    #[error("the task execution has no patient's EHR for its entries")]
    NoPatient,
    /// A commit goes to an EHR other than the task's patient's.
    #[error("the commit goes to an EHR other than the task's patient's")]
    OtherEhr,
    /// The entry at this index of the list is not held in the task's
    /// patient's EHR.
    #[error("entry {0} is not held in the task's patient's EHR")]
    EntryOutside(usize),
    /// An entry is in a composition version that is not complete.
    #[error("an entry is in a composition version that is not complete")]
    EntryUnfinished,
}

/// Returns the EHR every entry of `task` belongs to, or `None` when it has
/// none.
///
/// `groups` are the group executions of the work plan execution, which the
/// walk from `task.parent` to the nearest enclosing one with an `ehr_id`
/// reads; a parent it does not find ends the walk.
#[must_use]
pub fn home<'a>(
    execution: &'a WorkPlanExecution,
    task: &'a TaskExecution,
    groups: &'a [GroupExecution],
) -> Option<&'a HierObjectId> {
    // NOTE: PROC 2.0.0 draft, TASK_EXECUTION.Inv_entries_per_patient: the execution's `ehr_id`
    // for an individual subject, otherwise the task's or its nearest enclosing item's.
    if execution.subject_kind == SubjectKind::Individual {
        return execution.ehr_id.as_ref();
    }
    if let Some(ehr) = &task.ehr_id {
        return Some(ehr);
    }
    let mut parent = task.parent.as_ref();
    // Each group is visited at most once, so a parent cycle ends the walk.
    for _ in 0..groups.len() {
        let group = groups.iter().find(|group| Some(&group.uid) == parent)?;
        if let Some(ehr) = &group.ehr_id {
            return Some(ehr);
        }
        parent = group.parent.as_ref();
    }
    None
}

/// Checks a commit the engine makes for a task whose entries belong to
/// `home` and that goes to `target`.
///
/// # Errors
///
/// Returns [`PatientRefusal::NoPatient`] when the task has no EHR and
/// [`PatientRefusal::OtherEhr`] when `target` is another EHR.
pub fn commit(home: Option<&HierObjectId>, target: &EhrId) -> Result<(), PatientRefusal> {
    // NOTE: PROC 2.0.0 draft, "Group subjects": an engine refuses a commit for any other EHR.
    match home {
        None => Err(PatientRefusal::NoPatient),
        Some(home) if home.value() == target.as_str() => Ok(()),
        Some(_) => Err(PatientRefusal::OtherEhr),
    }
}

/// Where the CDR holds each of a list of entries, against a task's EHR.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    home: bool,
    entries: Vec<(LocatableRef, bool)>,
    unfinished: bool,
}

impl Placement {
    /// Returns whether an entry held in the task's EHR is in a composition
    /// version whose lifecycle state is not complete.
    #[must_use]
    pub fn unfinished(&self) -> bool {
        self.unfinished
    }

    /// Returns whether `entry` is one of the placed entries and is held in
    /// the task's EHR.
    #[must_use]
    pub fn holds(&self, entry: &LocatableRef) -> bool {
        self.entries
            .iter()
            .any(|(placed, held)| *held && placed == entry)
    }

    /// Returns the placed entries, every one held in the task's EHR.
    ///
    /// # Errors
    ///
    /// Returns [`PatientRefusal::NoPatient`] for entries of a task with no
    /// EHR, and [`PatientRefusal::EntryOutside`] for the first entry the
    /// EHR does not hold.
    pub fn into_entries(self) -> Result<Vec<LocatableRef>, PatientRefusal> {
        if !self.home && !self.entries.is_empty() {
            return Err(PatientRefusal::NoPatient);
        }
        if let Some(index) = self.entries.iter().position(|(_, held)| !held) {
            return Err(PatientRefusal::EntryOutside(index));
        }
        Ok(self.entries.into_iter().map(|(entry, _)| entry).collect())
    }
}

/// Asks `cdr` whether the EHR `home` holds each of `entries`.
///
/// An entry is held when the CDR reads its composition version in that
/// EHR; with no `home`, no entry is held and the CDR is not asked.
///
/// # Errors
///
/// Returns the port's error for a read that reached no answer.
pub async fn place<C: CdrPort>(
    cdr: &C,
    home: Option<&HierObjectId>,
    entries: Vec<LocatableRef>,
) -> Result<Placement, C::Error> {
    let Some(home) = home else {
        return Ok(Placement {
            home: false,
            unfinished: false,
            entries: entries.into_iter().map(|entry| (entry, false)).collect(),
        });
    };
    let ehr = EhrId::new(home.value());
    let mut placed = Vec::with_capacity(entries.len());
    let mut unfinished = false;
    for entry in entries {
        let named = match &entry.id {
            UidBasedId::ObjectVersionId(id) => Some(VersionUid::new(id.value())),
            // NOTE: ITS-REST 1.1.0 composition_get: a versioned object's id reads its latest version, whose uid the composition carries.
            UidBasedId::HierObjectId(id) => cdr
                .composition(&ehr, &VersionUid::new(id.value()))
                .await?
                .and_then(|read| {
                    let uid = read.composition().uid.as_ref()?;
                    Some(VersionUid::new(uid.value()))
                }),
        };
        let version = match named {
            Some(uid) => cdr.version(&ehr, &VersionAt::Uid(uid)).await?,
            None => None,
        }
        .filter(|version| !matches!(version.content, VersionContent::Nothing));
        unfinished |= version
            .as_ref()
            .is_some_and(|version| version.state != LifecycleCode::Complete);
        placed.push((entry, version.is_some()));
    }
    Ok(Placement {
        home: true,
        unfinished,
        entries: placed,
    })
}
