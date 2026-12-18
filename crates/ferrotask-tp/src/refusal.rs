// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A definition rule a definition breaks, named as the draft's Conformance
//! chapter names it, with the JSON pointer of the member at fault.

use std::error::Error;
use std::fmt;

use openehr_adl::instance::InstanceFinding;

use crate::id::IdError;
use crate::signature::SignatureFault;
use ferrotask_operator_api::definition_class::DefinitionClass;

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
    /// D6: the decision call checks of "Decision calls" hold.
    D6,
    /// D7: a definition naming a template conforms to it.
    D7,
    /// D8: a loaded definition never changes but by `set_lifecycle_state`.
    D8,
    /// D9: a `published` definition carries its authentication, and none
    /// loads in `rejected`.
    D9,
    /// D10: no move derived from patient data sets `confirmation = none`.
    D10,
}

impl Rule {
    /// Returns the rule as the draft names it, such as `D4`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::D1 => "D1",
            Self::D2 => "D2",
            Self::D3 => "D3",
            Self::D4 => "D4",
            Self::D5 => "D5",
            Self::D6 => "D6",
            Self::D7 => "D7",
            Self::D8 => "D8",
            Self::D9 => "D9",
            Self::D10 => "D10",
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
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
    /// An expression whose own `type` does not conform to the type its
    /// holding attribute states (D4, `CONTEXT_EXPRESSION.type`).
    #[error("the expression yields `{found}`, its holder takes `{holder}`")]
    HolderType {
        /// The expression's own `type`.
        found: String,
        /// The type the holding attribute states.
        holder: String,
    },
    /// An expression with no `type` where its holder leaves the type open
    /// (D4, `CONTEXT_EXPRESSION.type`).
    #[error("the expression names no type and its holder states none")]
    UntypedExpression,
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
    /// A decision call or library expression that does not match the
    /// module it names (D6, "Decision calls", "Load-time checks").
    #[error("{0}")]
    DecisionCall(DecisionCallFault),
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
    /// A definition's authentication or lifecycle state rule D9 refuses.
    #[error("{0}")]
    Authentication(AuthenticationFault),
    /// `confirmation = none` on a move derived from patient data, which
    /// always waits for a person (D10; PROC 2.0.0 draft, "Engine moves,
    /// confirmation and the never-list").
    #[error("confirmation none on a move derived from patient data")]
    UnconfirmedPatientMove,
}

impl Fault {
    /// Returns the rule the fault breaks.
    #[must_use]
    pub fn rule(&self) -> Rule {
        match self {
            Self::Invariant { .. } | Self::Enumeration { .. } => Rule::D1,
            Self::Identifier(_) | Self::IdentifierClass { .. } => Rule::D2,
            Self::ModuleIdentifier(_) | Self::ModifiedReference { .. } => Rule::D3,
            Self::Expression(_) | Self::HolderType { .. } | Self::UntypedExpression => Rule::D4,
            Self::NotLoaded { .. } | Self::WrongClass { .. } | Self::TaskKind { .. } => Rule::D5,
            Self::DecisionCall(_) => Rule::D6,
            Self::TemplateNotLoaded { .. } | Self::Template(_) => Rule::D7,
            Self::Changed { .. } | Self::LifecycleMove { .. } => Rule::D8,
            Self::Authentication(_) => Rule::D9,
            Self::UnconfirmedPatientMove => Rule::D10,
        }
    }
}

/// What rule D9 refuses (PROC 2.0.0 draft, "Approval and publication").
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AuthenticationFault {
    /// A definition in `rejected`, which no loader loads.
    #[error("a definition in rejected is not loaded")]
    Rejected,
    /// A `published` definition without `authentication`, a signature or
    /// an approval (`PROC_DEFINITION.Inv_published_authenticated`).
    #[error("a published definition carries no authentication with a signature and an approval")]
    Missing,
    /// `authentication.digest` is not the digest of the canonical form, or
    /// names an algorithm the CDS draft does not admit.
    #[error("the authentication's digest is not the digest of the definition's canonical form")]
    Digest,
    /// No signature of a `published` definition verifies under a key the
    /// deployment trusts, and this one fails the check named (CDS 3.0.0
    /// draft, master12, Digests and signatures).
    #[error("the signature does not verify: {0}")]
    Signature(SignatureFault),
}

/// A load-time check of the PROC 2.0.0 draft's "Decision calls" that a call
/// or a library expression fails, one variant per check after the first,
/// which D3 and D5 decide.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecisionCallFault {
    /// An `input_map` member names an input the signature lacks (check 2).
    #[error("the module's signature has no input `{0}`")]
    UnknownInput(String),
    /// An `input_map` expression's type does not conform to the input's
    /// type (check 2).
    #[error("the expression's type `{found}` does not conform to the input's `{declared}`")]
    InputType {
        /// The expression's declared type.
        found: String,
        /// The input's type.
        declared: String,
    },
    /// A signature input with `min >= 1` that no `input_map` member and no
    /// `data_requirement` binds (check 3).
    #[error("the required input `{0}` is bound neither by the call nor by a data requirement")]
    Unbound(String),
    /// An `output_map` member names an output the signature lacks
    /// (check 4).
    #[error("the module's signature has no output `{0}`")]
    UnknownOutput(String),
    /// An `output_map` variable's type does not conform to the output's
    /// type (check 4).
    #[error("the variable's type `{found}` does not conform to the output's `{declared}`")]
    OutputType {
        /// The variable's type.
        found: String,
        /// The output's type.
        declared: String,
    },
    /// `result_variable` names no `LOCAL_VARIABLE` of type `HIER_OBJECT_ID`
    /// (check 5).
    #[error("`{0}` is no local variable of type HIER_OBJECT_ID")]
    ResultVariable(String),
    /// A `library_ref` library has no public definition `expression_name`
    /// (check 6).
    #[error("the library has no public definition `{0}`")]
    UnknownDefinition(String),
    /// The library definition's type does not conform to the expression's
    /// type (check 6).
    #[error("the definition's type `{found}` does not conform to the expression's `{declared}`")]
    DefinitionType {
        /// The definition's type.
        found: String,
        /// The expression's type.
        declared: String,
    },
    /// A `library_ref` library's signature has a required input no
    /// `data_requirement` fills (check 7).
    #[error("the library's required input `{0}` is filled by no data requirement")]
    LibraryInput(String),
}

/// One refusal: the rule, what breaks it and where.
#[derive(Debug, thiserror::Error)]
#[error("{code} at {path:?}: {fault}", code = self.code())]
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

    /// Returns the code the refusal is reported with: the CDS load code of a
    /// signature check of rule D9 (PROC 2.0.0 draft, "Approval and
    /// publication"), else the rule.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self.signature() {
            Some(fault) => fault.code(),
            None => self.rule().as_str(),
        }
    }

    /// Returns the signature check a D9 refusal fails, when it is one.
    #[must_use]
    pub fn signature(&self) -> Option<SignatureFault> {
        match self.fault {
            Fault::Authentication(AuthenticationFault::Signature(fault)) => Some(fault),
            _ => None,
        }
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
