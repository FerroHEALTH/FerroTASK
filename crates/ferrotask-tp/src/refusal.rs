// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A definition rule a definition breaks, named as the draft's Conformance
//! chapter names it, with the JSON pointer of the member at fault.

use std::error::Error;
use std::fmt;

use openehr_adl::instance::InstanceFinding;

use crate::id::{DefinitionClass, IdError};

/// A definition rule of the PROC 2.0.0 draft's Conformance chapter
/// ("Definition rules (D, L)").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    /// D1: every invariant of every class of the definition package, and
    /// the class model itself.
    D1,
    /// D2: every `DEFINITION_ID` value matches the grammar.
    D2,
    /// D3: every reference names a complete identifier, and a `published`
    /// definition names none with a version modifier.
    D3,
    /// D4: every expression is in the profile and type-checks.
    D4,
    /// D5: every dependency and module resolves to a loaded artefact of the
    /// right class.
    D5,
    /// D7: a definition naming a template conforms to it.
    D7,
    /// D8: a loaded definition never changes but by `set_lifecycle_state`.
    D8,
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::D1 => "D1",
            Self::D2 => "D2",
            Self::D3 => "D3",
            Self::D4 => "D4",
            Self::D5 => "D5",
            Self::D7 => "D7",
            Self::D8 => "D8",
        })
    }
}

/// What a definition breaks.
#[derive(Debug, thiserror::Error)]
pub enum Fault {
    /// An invariant of a definition class (D1).
    #[error("{class}.{invariant} does not hold")]
    Invariant {
        /// The class that states it.
        class: &'static str,
        /// The invariant's name.
        invariant: &'static str,
    },
    /// An enumeration value outside its set, which the class model does not
    /// define (D1).
    #[error("`{value}` is no value of {enumeration}")]
    Enumeration {
        /// The enumeration.
        enumeration: &'static str,
        /// The value as written.
        value: String,
    },
    /// A `DEFINITION_ID` its grammar refuses (D2).
    #[error("the definition identifier does not match its grammar")]
    Identifier(#[source] IdError),
    /// The definition's own identifier names another class (D2).
    #[error("the definition identifier names {found}, the definition is a {expected}")]
    IdentifierClass {
        /// The class of the definition.
        expected: DefinitionClass,
        /// The class its identifier names.
        found: DefinitionClass,
    },
    /// A `MODULE_ID` its grammar refuses (D3).
    #[error("the module identifier is not complete")]
    ModuleIdentifier(#[source] IdError),
    /// A `published` definition references an identifier with a version
    /// modifier (D3, `PROC_DEFINITION.Inv_released_dependencies`).
    #[error("a published definition references `{reference}`, which carries a version modifier")]
    ModifiedReference {
        /// The identifier referenced.
        reference: String,
    },
    /// An expression outside the profile or that does not type-check (D4).
    #[error("the expression is refused")]
    Expression(#[source] Box<dyn Error + Send + Sync>),
    /// A dependency or module that is not loaded (D5).
    #[error("`{reference}` is not loaded")]
    NotLoaded {
        /// The identifier referenced.
        reference: String,
    },
    /// A dependency or module of another class than the reference needs
    /// (D5).
    #[error("`{reference}` is no {expected}")]
    WrongClass {
        /// The identifier referenced.
        reference: String,
        /// The class the reference needs.
        expected: &'static str,
    },
    /// A task whose class differs from its task definition's `task_kind`
    /// (D5, the refinement rule of `TASK_DEFINITION`).
    #[error("the task is a {found}, its definition is for {expected}")]
    TaskKind {
        /// The definition's `task_kind`.
        expected: String,
        /// The task's class.
        found: &'static str,
    },
    /// The template `archetype_details` names is not loaded (D7).
    #[error("the template `{template_id}` is not loaded")]
    TemplateNotLoaded {
        /// The template's identifier.
        template_id: String,
    },
    /// A member breaks a constraint of the definition's template (D7).
    #[error("the definition breaks its template at {}: {}", .0.constraint_path, .0.message)]
    Template(InstanceFinding),
    /// Other content under an identifier already loaded (D8).
    #[error("`{id}` is loaded with other content")]
    Changed {
        /// The identifier.
        id: String,
    },
    /// A lifecycle move `set_lifecycle_state` does not make (D8).
    #[error("the lifecycle move from {from} to {to} changes the identifier the state needs")]
    LifecycleMove {
        /// The state the definition is in.
        from: String,
        /// The state asked for.
        to: String,
    },
}

impl Fault {
    /// Returns the rule the fault breaks.
    #[must_use]
    pub fn rule(&self) -> Rule {
        match self {
            Self::Invariant { .. } | Self::Enumeration { .. } => Rule::D1,
            Self::Identifier(_) | Self::IdentifierClass { .. } => Rule::D2,
            Self::ModuleIdentifier(_) | Self::ModifiedReference { .. } => Rule::D3,
            Self::Expression(_) => Rule::D4,
            Self::NotLoaded { .. } | Self::WrongClass { .. } | Self::TaskKind { .. } => Rule::D5,
            Self::TemplateNotLoaded { .. } | Self::Template(_) => Rule::D7,
            Self::Changed { .. } | Self::LifecycleMove { .. } => Rule::D8,
        }
    }
}

/// One refusal: the rule, what breaks it and where.
#[derive(Debug, thiserror::Error)]
#[error("{rule} at {path:?}: {fault}", rule = fault.rule())]
pub struct Refusal {
    /// The JSON pointer (RFC 6901) of the member at fault, empty for the
    /// definition itself.
    pub path: String,
    /// What breaks the rule.
    #[source]
    pub fault: Fault,
}

impl Refusal {
    /// Returns the rule the refusal names.
    #[must_use]
    pub fn rule(&self) -> Rule {
        self.fault.rule()
    }

    /// Returns the invariant's name when the refusal is one, such as
    /// `Inv_ids_unique`.
    #[must_use]
    pub fn invariant(&self) -> Option<&'static str> {
        match self.fault {
            Fault::Invariant { invariant, .. } => Some(invariant),
            _ => None,
        }
    }
}
