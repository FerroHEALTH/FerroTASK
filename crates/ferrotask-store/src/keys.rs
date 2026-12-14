// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The keys an operation reads and seals an execution's records with
//! (`docs/architecture.md` section 8.5).
//!
//! An individual execution's records are sealed under its one subject key.
//! In a group execution each record that names a patient is sealed under
//! that patient's own key, which the [`Keyring`] opens or makes: the key of
//! the EHR the record names, or, for a focus that resolved to no EHR, the
//! key of the `PARTY_REF` itself, linked to the EHR's once it resolves. A
//! read opens every key its rows name in one statement. No specification
//! governs the store: our own design.

use std::collections::{BTreeMap, BTreeSet};

use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::ExecutionError;
use crate::execution::head::names_a_patient;
use crate::seal::SubjectKey;
use crate::subject::Keyring;
use crate::transition::Recording;

/// The keys a read opens sealed records with: the execution's own subject
/// key, and the keyring that opens a group execution's patient keys.
#[derive(Debug, Clone, Copy, Default)]
pub struct Keys<'a> {
    subject: Option<&'a SubjectKey>,
    ring: Option<&'a Keyring>,
}

impl<'a> From<Option<&'a SubjectKey>> for Keys<'a> {
    fn from(subject: Option<&'a SubjectKey>) -> Self {
        Self {
            subject,
            ring: None,
        }
    }
}

impl<'a> Keys<'a> {
    /// The keys of `subject` and `ring`.
    #[must_use]
    pub fn new(subject: Option<&'a SubjectKey>, ring: Option<&'a Keyring>) -> Self {
        Self { subject, ring }
    }

    /// The execution's own subject key.
    #[must_use]
    pub fn subject(&self) -> Option<&'a SubjectKey> {
        self.subject
    }

    /// Opens every key of `key_ids` other than the subject's through the
    /// keyring, in one statement; none without a keyring.
    ///
    /// # Errors
    ///
    /// Returns [`ExecutionError::Subject`] when a key does not open.
    pub(crate) async fn open(
        &self,
        conn: &mut PgConnection,
        key_ids: impl Iterator<Item = Uuid>,
    ) -> Result<Opened<'a>, ExecutionError> {
        let own = self.subject.map(SubjectKey::key_id);
        let wanted: BTreeSet<Uuid> = key_ids.filter(|id| Some(*id) != own).collect();
        let others = match self.ring {
            Some(ring) if !wanted.is_empty() => {
                let wanted: Vec<Uuid> = wanted.into_iter().collect();
                ring.open(conn, &wanted).await?
            }
            _ => BTreeMap::new(),
        };
        Ok(Opened {
            subject: self.subject,
            others,
        })
    }
}

/// The keys a read opened, by key id.
pub(crate) struct Opened<'a> {
    subject: Option<&'a SubjectKey>,
    others: BTreeMap<Uuid, SubjectKey>,
}

impl Opened<'_> {
    /// The key `key_id` names, the subject's when none is named.
    pub(crate) fn get(&self, key_id: Option<Uuid>) -> Option<&SubjectKey> {
        match key_id {
            Some(id) => self
                .others
                .get(&id)
                .or_else(|| self.subject.filter(|key| key.key_id() == id)),
            None => self.subject,
        }
    }
}

/// A key a record is sealed under: the operation's own, or one the
/// keyring opened for the record's patient.
pub(crate) enum Sealing<'a> {
    Own(Option<&'a SubjectKey>),
    Patient(SubjectKey),
}

impl Sealing<'_> {
    pub(crate) fn key(&self) -> Option<&SubjectKey> {
        match self {
            Self::Own(key) => *key,
            Self::Patient(key) => Some(key),
        }
    }
}

/// The key `record` is sealed under: the operation's subject key, or, in a
/// group execution, the key of the patient it names.
///
/// # Errors
///
/// Returns [`ExecutionError::Subject`] when the patient's key is not made
/// or linked.
pub(crate) async fn sealing<'a>(
    conn: &mut PgConnection,
    record: &ItemExecution,
    recording: Recording<'a>,
) -> Result<Sealing<'a>, ExecutionError> {
    let (Some(ring), None, true) = (
        recording.keyring,
        recording.subject,
        names_a_patient(record),
    ) else {
        return Ok(Sealing::Own(recording.subject));
    };
    let (ehr, focus) = match record {
        ItemExecution::GroupExecution(group) => (group.ehr_id.as_ref(), group.focus.as_deref()),
        ItemExecution::TaskExecution(task) => (task.ehr_id.as_ref(), task.focus.as_deref()),
    };
    let party = match focus {
        Some(ObjectRef::PartyRef(party)) => Some((
            party.namespace.clone(),
            ferrotask_engine::focus::id_value(&party.id),
        )),
        _ => None,
    };
    match (ehr, party) {
        (Some(ehr), party) => {
            let key = ring.ehr(ehr.value()).await?;
            if let Some((namespace, id)) = party {
                ring.link(conn, (&namespace, &id), &key).await?;
            }
            Ok(Sealing::Patient(key))
        }
        (None, Some((namespace, id))) => Ok(Sealing::Patient(ring.party(&namespace, &id).await?)),
        (None, None) => Ok(Sealing::Own(None)),
    }
}
