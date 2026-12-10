// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The refusal of a GDL2 document, located by JSON pointer.

use crate::expression::error::ExpressionError;

/// A GDL2 document the reader refuses, with the JSON pointer of the member
/// at fault.
#[derive(Debug, thiserror::Error)]
#[error("{kind} at {pointer:?}")]
pub struct ReadError {
    pointer: String,
    kind: ReadErrorKind,
}

impl ReadError {
    pub(crate) fn new(pointer: String, kind: ReadErrorKind) -> Self {
        Self { pointer, kind }
    }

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

/// What the reader refuses in a GDL2 document.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadErrorKind {
    /// The document is not JSON.
    #[error("the document is not JSON")]
    NotJson(#[source] serde_json::Error),
    /// A member the patched GDL2 model does not define.
    #[error("a member the GDL2 model does not define")]
    UnknownMember,
    /// A member the model requires is absent.
    #[error("a required member is absent")]
    MissingMember,
    /// A value that should be an object is not.
    #[error("not an object")]
    NotAnObject,
    /// A value that should be an array is not.
    #[error("not an array")]
    NotAnArray,
    /// A value that should be a string is not.
    #[error("not a string")]
    NotAString,
    /// A value that should be an integer in the 32-bit range is not.
    #[error("not an Integer")]
    NotAnInteger,
    /// An `id` that differs from the key that holds its entry.
    #[error("an id unequal to its key")]
    IdUnequalToKey,
    /// A code phrase that is not `terminology::code`.
    #[error("not a code phrase")]
    NotACodePhrase,
    /// An expression the grammar refuses.
    #[error("an expression the grammar refuses: {0}")]
    Expression(#[source] ExpressionError),
}
