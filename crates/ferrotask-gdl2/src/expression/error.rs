// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The located refusal of an expression.

/// An expression the grammar refuses, with the byte offset where it fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{kind} at byte {offset}")]
pub struct ExpressionError {
    offset: usize,
    kind: ExpressionErrorKind,
}

impl ExpressionError {
    pub(crate) fn new(offset: usize, kind: ExpressionErrorKind) -> Self {
        Self { offset, kind }
    }

    /// The byte offset in the expression where the refusal applies.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// What the grammar refuses.
    #[must_use]
    pub fn kind(&self) -> &ExpressionErrorKind {
        &self.kind
    }
}

/// What the grammar refuses in an expression.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExpressionErrorKind {
    /// A character no token starts with.
    #[error("unexpected character {0:?}")]
    UnexpectedCharacter(char),
    /// The expression ends where a token is due.
    #[error("unexpected end of the expression")]
    UnexpectedEnd,
    /// A token the grammar does not admit at this place.
    #[error("unexpected token")]
    UnexpectedToken,
    /// Text after a complete expression.
    #[error("text after the end of the expression")]
    TrailingText,
    /// A `|label|` with no closing bar.
    #[error("a label with no closing bar")]
    UnclosedLabel,
    /// A `'text'` with no closing quote.
    #[error("a text constant with no closing quote")]
    UnclosedText,
    /// A `$` that names neither a gt-code nor `currentDateTime`.
    #[error("a variable that names no gt-code")]
    InvalidVariable,
    /// An attribute after a dot that is no lower-case name.
    #[error("an attribute that is no name")]
    InvalidAttribute,
    /// An archetype path that does not close or has an empty segment.
    #[error("an archetype path that does not read")]
    InvalidPath,
    /// An archetype path where the grammar takes none.
    #[error("an archetype path outside a data binding's predicates")]
    PathOutsidePredicate,
    /// A number that does not read.
    #[error("a number that does not read")]
    InvalidNumber,
    /// An integer outside the 32-bit range of `INTEGER_CONSTANT.value`.
    #[error("an integer outside the Integer range")]
    IntegerOutOfRange,
    /// A date-time constant that does not read as ISO 8601.
    #[error("a date-time constant that does not read")]
    InvalidDateTime,
    /// A name that is no function of `FUNCTION_KIND`, no operator and no keyword.
    #[error("an unknown name {0:?}")]
    UnknownName(String),
    /// A statement where an assertion is due, or the reverse.
    #[error("a statement of a kind this place does not take")]
    WrongStatement,
    /// `fired` whose operand is no variable.
    #[error("fired takes one gt-code variable")]
    InvalidFired,
    /// `use_template` whose target is no gt-code variable.
    #[error("use_template takes one gt-code variable")]
    InvalidUseTemplate,
    /// An assignment whose target is no variable.
    #[error("an assignment whose target is no variable")]
    InvalidAssignmentTarget,
    /// A function given more than its one argument.
    #[error("a function takes one argument")]
    TooManyArguments,
    /// `null` outside an operand of `==` or `!=`.
    #[error("null outside an operand of == or !=")]
    NullOutsideEquality,
}
