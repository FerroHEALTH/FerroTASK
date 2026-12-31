// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The deterministic key of an engine commit, carried in `ENTRY.workflow_id`
//! (`docs/architecture.md` section 9.4).
//!
//! ITS-REST 1.1.0 defines no idempotency key, so the key travels in the
//! record itself: every entry of the committed composition carries it, and
//! the CDR is asked by AQL whether a composition with the key exists before
//! every write. The PROC 2.0.0 draft ("Relationship to the openEHR RM") has
//! `ENTRY.workflow_id` name the task execution that produced the entry; the
//! key names that execution by its work plan execution, its task path and
//! its iteration, and adds the commit point's name. An unattended score
//! belongs to no execution: its key names the digest of its cause in that
//! place ([`CommitKey::of_cause`]). Our own design.

use std::fmt;

use openehr_base::v1_3::base_types::identification::generic_id::GenericId;
use openehr_base::v1_3::base_types::identification::object_id::ObjectId;
use openehr_base::v1_3::base_types::identification::object_ref::{ObjectRef, ObjectRefData};
use uuid::Uuid;

/// The `OBJECT_REF.namespace` of every key.
pub const NAMESPACE: &str = "ferrotask";

/// The `OBJECT_REF.type` of every key: the draft's task execution.
pub const TYPE: &str = "TASK_EXECUTION";

/// The `GENERIC_ID.scheme` of every key.
pub const SCHEME: &str = "ferrotask-commit-key";

/// The separator between the fields of a key's value.
const SEPARATOR: &str = "::";

/// Why a key cannot be formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyError {
    /// The task path is empty or holds the separator `::`.
    #[error("the task path is empty or holds \"::\"")]
    Path,
    /// The commit point name is empty or holds the separator `::`.
    #[error("the commit point name is empty or holds \"::\"")]
    Point,
    /// A key's value is not `<execution>::<path>::<point>::<iteration>`.
    #[error("the key value is not <execution>::<path>::<point>::<iteration>")]
    Value,
}

/// The key of one engine commit: the work plan execution, the task path,
/// the commit point's name and the iteration.
///
/// The key of an unattended score names its cause in place of the execution
/// and its output in place of the path.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommitKey {
    owner: Uuid,
    path: String,
    point: String,
    iteration: u32,
}

impl fmt::Debug for CommitKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value())
    }
}

impl CommitKey {
    /// Takes the key of the commit point `point` of the task at `path` in
    /// the work plan execution `execution`, at its `iteration`.
    ///
    /// # Errors
    ///
    /// Returns [`KeyError`] when the path or the name is empty or holds
    /// `::`, which would make two keys render alike.
    pub fn new(
        execution: Uuid,
        path: impl Into<String>,
        point: impl Into<String>,
        iteration: u32,
    ) -> Result<Self, KeyError> {
        let path = path.into();
        let point = point.into();
        if path.is_empty() || path.contains(SEPARATOR) {
            return Err(KeyError::Path);
        }
        if point.is_empty() || point.contains(SEPARATOR) {
            return Err(KeyError::Point);
        }
        Ok(Self {
            owner: execution,
            path,
            point,
            iteration,
        })
    }

    /// Takes the key of the commit point `point` of the output `output`,
    /// made for the cause whose keyed digest is `cause`: the same cause
    /// gives the same key.
    ///
    /// # Errors
    ///
    /// Returns [`KeyError`] as [`CommitKey::new`] does.
    pub fn of_cause(
        cause: &[u8; 32],
        output: impl Into<String>,
        point: impl Into<String>,
    ) -> Result<Self, KeyError> {
        let [first @ .., _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _] = *cause;
        // NOTE: RFC 9562 section 5.8: version 8 holds custom bits, so no execution has such an id.
        let owner = uuid::Builder::from_custom_bytes(first).into_uuid();
        Self::new(owner, output, point, 1)
    }

    /// Reads a key from its value, as [`CommitKey::value`] renders it.
    ///
    /// # Errors
    ///
    /// Returns [`KeyError::Value`] when `value` is not four fields of that
    /// form, and what [`CommitKey::new`] returns.
    pub fn parse(value: &str) -> Result<Self, KeyError> {
        let mut fields = value.split(SEPARATOR);
        let (Some(execution), Some(path), Some(point), Some(iteration), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(KeyError::Value);
        };
        let execution = Uuid::parse_str(execution).map_err(|_unread| KeyError::Value)?;
        let iteration = iteration.parse().map_err(|_unread| KeyError::Value)?;
        Self::new(execution, path, point, iteration)
    }

    /// Returns the work plan execution, or `None` for the key of a cause.
    #[must_use]
    pub fn execution(&self) -> Option<Uuid> {
        (self.owner.get_version() != Some(uuid::Version::Custom)).then_some(self.owner)
    }

    /// Returns the task path.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns the commit point's name.
    #[must_use]
    pub fn point(&self) -> &str {
        &self.point
    }

    /// Returns the iteration.
    #[must_use]
    pub fn iteration(&self) -> u32 {
        self.iteration
    }

    /// Returns the key's value, `<execution>::<path>::<point>::<iteration>`,
    /// the `GENERIC_ID.value` the CDR is asked for.
    #[must_use]
    pub fn value(&self) -> String {
        format!(
            "{}{SEPARATOR}{}{SEPARATOR}{}{SEPARATOR}{}",
            self.owner, self.path, self.point, self.iteration
        )
    }

    /// Returns the `ENTRY.workflow_id` that carries the key.
    #[must_use]
    pub fn workflow_id(&self) -> ObjectRef {
        ObjectRef::ObjectRef(ObjectRefData {
            namespace: NAMESPACE.to_owned(),
            r#type: TYPE.to_owned(),
            id: ObjectId::GenericId(GenericId {
                value: self.value(),
                scheme: SCHEME.to_owned(),
            }),
        })
    }
}
