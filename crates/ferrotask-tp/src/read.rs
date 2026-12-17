// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Reads a definition from canonical JSON onto the `openehr-proc` model.
//!
//! PROC 2.0.0 draft, "Serialisation": definitions are openEHR canonical JSON
//! over the draft's classes, and "a reader refuses a member the class model
//! does not define". The generated codec refuses an unknown member, a
//! missing required member and a `_type` the slot does not admit; this
//! module adds the JSON pointer of the member at fault.

use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use crate::depth::{MAX_DEPTH, Shape, scan};
use crate::terminology_code::{CodeFault, check};

/// A definition the reader refuses, with the JSON pointer of the member at
/// fault.
#[derive(Debug, thiserror::Error)]
#[error("{kind} at {pointer:?}")]
pub struct ReadError {
    pointer: String,
    #[source]
    kind: ReadErrorKind,
}

impl ReadError {
    /// Returns the JSON pointer (RFC 6901) of the member at fault, empty for
    /// the document itself.
    #[must_use]
    pub fn pointer(&self) -> &str {
        &self.pointer
    }

    /// Returns what the reader refuses.
    #[must_use]
    pub fn kind(&self) -> &ReadErrorKind {
        &self.kind
    }
}

/// What the reader refuses in a definition.
#[derive(Debug, thiserror::Error)]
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
    /// A member is `null`, which the strict form refuses: an optional
    /// attribute with no value is omitted (PROC 2.0.0 draft,
    /// "Serialisation").
    #[error("a member is null")]
    Null,
    /// A member is `[]`, which the strict form refuses: an empty list is
    /// omitted (PROC 2.0.0 draft, "Serialisation").
    #[error("a member is an empty list")]
    EmptyList,
    /// A `Terminology_code` breaks a rule of its one form: a terminology
    /// name with white space or a version part, or a `uri` that is no RFC
    /// 3986 URI (PROC 2.0.0 draft, "Serialisation"; CDS 3.0.0 draft,
    /// master12, "Terminology codes").
    #[error("a Terminology_code is not in its one form")]
    TerminologyCode(#[source] CodeFault),
}

/// Reads one `WORK_PLAN` or `TASK_DEFINITION` from canonical JSON.
///
/// # Errors
///
/// [`ReadErrorKind::TooDeep`] when the document nests deeper than
/// [`MAX_DEPTH`] levels, [`ReadErrorKind::Null`] and
/// [`ReadErrorKind::EmptyList`] for a `null` or a `[]`, [`ReadErrorKind::NotJson`] when the bytes are not
/// JSON, and [`ReadErrorKind::Model`] when the `openehr-proc` model refuses
/// a member, [`ReadErrorKind::TerminologyCode`] for a
/// `Terminology_code` that breaks its one form, each with the JSON pointer of the member at fault.
pub fn read(json: &[u8]) -> Result<ProcDefinition, ReadError> {
    if let Some((pointer, shape)) = scan(json) {
        let kind = match shape {
            Shape::TooDeep => ReadErrorKind::TooDeep,
            Shape::Null => ReadErrorKind::Null,
            Shape::EmptyList => ReadErrorKind::EmptyList,
        };
        return Err(ReadError { pointer, kind });
    }
    let mut deserializer = serde_json::Deserializer::from_slice(json);
    let definition: ProcDefinition =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
            let pointer = pointer(error.path());
            let inner = error.into_inner();
            let kind = if inner.is_syntax() || inner.is_eof() || inner.is_io() {
                ReadErrorKind::NotJson(inner)
            } else {
                ReadErrorKind::Model(inner)
            };
            ReadError { pointer, kind }
        })?;
    deserializer.end().map_err(|error| ReadError {
        pointer: String::new(),
        kind: ReadErrorKind::NotJson(error),
    })?;
    codes(&definition)?;
    Ok(definition)
}

/// Checks the `Terminology_code` members of a read definition, its
/// `original_language` and the `language` of each description item and
/// translation, each at the pointer its serialised form gives it.
fn codes(definition: &ProcDefinition) -> Result<(), ReadError> {
    let (original, description, translations) = match definition {
        ProcDefinition::WorkPlan(plan) => (
            &plan.original_language,
            plan.description.as_deref(),
            plan.translations.as_ref(),
        ),
        ProcDefinition::TaskDefinition(task) => (
            &task.original_language,
            task.description.as_deref(),
            task.translations.as_ref(),
        ),
    };
    let details = description.and_then(|description| description.details.as_ref());
    // NOTE: PROC 2.0.0 draft, Serialisation: `details` and `translations` are JSON arrays in key order, so the index is the place in the map.
    let at = std::iter::once((String::from("/original_language"), original))
        .chain(details.into_iter().flat_map(|details| {
            details.values().enumerate().map(|(index, item)| {
                (
                    format!("/description/details/{index}/language"),
                    &item.language,
                )
            })
        }))
        .chain(translations.into_iter().flat_map(|translations| {
            translations
                .values()
                .enumerate()
                .map(|(index, item)| (format!("/translations/{index}/language"), &item.language))
        }));
    for (pointer, code) in at {
        check(code).map_err(|fault| ReadError {
            pointer,
            kind: ReadErrorKind::TerminologyCode(fault),
        })?;
    }
    Ok(())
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
