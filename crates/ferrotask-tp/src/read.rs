// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Reads a work plan definition from openEHR canonical JSON onto the
//! `openehr-proc` model.
//!
//! No specification defines a serialisation of TP definitions (TP §4.5), so
//! FerroTASK reads them as openEHR canonical JSON applied to the TP classes:
//! the `_type` discriminator and attribute names of ITS-JSON, the class and
//! attribute names of the patched TP text (`docs/architecture.md` section
//! 4.3). No specification governs that form: our own design.

use openehr_proc::v1_7::task_planning::definition::work_plan::WorkPlan;

use crate::depth::{MAX_DEPTH, too_deep};

/// A work plan definition the reader refuses, with the JSON pointer of the
/// member at fault.
#[derive(Debug, thiserror::Error)]
#[error("{kind} at {pointer:?}")]
pub struct ReadError {
    pointer: String,
    #[source]
    kind: ReadErrorKind,
}

impl ReadError {
    /// The JSON pointer (RFC 6901) of the member at fault; empty for the
    /// document itself.
    #[must_use]
    pub fn pointer(&self) -> &str {
        &self.pointer
    }

    /// What the reader refuses.
    #[must_use]
    pub fn kind(&self) -> &ReadErrorKind {
        &self.kind
    }
}

/// What the reader refuses in a work plan definition.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadErrorKind {
    /// The document is not JSON.
    #[error("the document is not JSON")]
    NotJson(#[source] serde_json::Error),
    /// The `openehr-proc` model refuses the member: one it does not define,
    /// a required one that is absent, a value of the wrong shape or a
    /// `_type` the slot does not admit.
    #[error("the Task Planning model refuses the member")]
    Model(#[source] serde_json::Error),
    /// The document nests deeper than [`MAX_DEPTH`] levels; the pointer
    /// names the first container past the bound.
    #[error("the document nests deeper than {MAX_DEPTH} levels")]
    TooDeep,
    /// The thread the typed read runs on could not be started.
    #[error("the reading thread could not be started")]
    Thread(#[source] std::io::Error),
}

/// The stack of the thread the typed read runs on.
///
/// It is 64 MiB, about three times what a debug build needs to read a document [`MAX_DEPTH`] levels deep of
/// nested hand-offs, the most stack-hungry shape (FerroHEALTH/FerroEHR#7425).
pub const READ_STACK_BYTES: usize = 64 * 1024 * 1024;

/// Reads one `WORK_PLAN` definition from openEHR canonical JSON.
///
/// # Errors
///
/// [`ReadErrorKind::TooDeep`] when the document nests deeper than
/// [`MAX_DEPTH`] levels, [`ReadErrorKind::NotJson`] when the bytes are not
/// JSON, and [`ReadErrorKind::Model`] when the `openehr-proc` model refuses
/// a member, each with the JSON pointer of the member at fault;
/// [`ReadErrorKind::Thread`] when the reading thread does not start.
///
/// # Panics
///
/// Re-raises a panic of the typed read on the caller's thread.
pub fn read_work_plan(json: &[u8]) -> Result<WorkPlan, ReadError> {
    if let Some(pointer) = too_deep(json) {
        return Err(ReadError {
            pointer,
            kind: ReadErrorKind::TooDeep,
        });
    }
    std::thread::scope(|scope| {
        let reader = std::thread::Builder::new()
            .name("ferrotask-tp-read".to_owned())
            .stack_size(READ_STACK_BYTES)
            .spawn_scoped(scope, || typed(json))
            .map_err(|e| ReadError {
                pointer: String::new(),
                kind: ReadErrorKind::Thread(e),
            })?;
        reader
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The typed read onto the model, on the thread [`read_work_plan`] starts.
fn typed(json: &[u8]) -> Result<WorkPlan, ReadError> {
    let mut deserializer = serde_json::Deserializer::from_slice(json);
    let plan: WorkPlan = serde_path_to_error::deserialize(&mut deserializer).map_err(|e| {
        let pointer = pointer(e.path());
        let inner = e.into_inner();
        let kind = if inner.is_syntax() || inner.is_eof() || inner.is_io() {
            ReadErrorKind::NotJson(inner)
        } else {
            ReadErrorKind::Model(inner)
        };
        ReadError { pointer, kind }
    })?;
    deserializer.end().map_err(|e| ReadError {
        pointer: String::new(),
        kind: ReadErrorKind::NotJson(e),
    })?;
    Ok(plan)
}

/// The RFC 6901 JSON pointer of a deserialisation path.
fn pointer(path: &serde_path_to_error::Path) -> String {
    let mut out = String::new();
    for segment in path {
        match segment {
            serde_path_to_error::Segment::Seq { index } => {
                out.push('/');
                out.push_str(&index.to_string());
            }
            serde_path_to_error::Segment::Map { key } => {
                out.push('/');
                out.push_str(&key.replace('~', "~0").replace('/', "~1"));
            }
            serde_path_to_error::Segment::Enum { .. } | serde_path_to_error::Segment::Unknown => {}
        }
    }
    out
}
