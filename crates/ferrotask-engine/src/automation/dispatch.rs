// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The check before every dispatch the engine makes by itself
//! (`docs/architecture.md` sections 7.6 and 10.3).
//!
//! The engine reads the operation from the current `systems` snapshot. A
//! dispatch whose arguments rest on patient data is a `PROPOSAL` of kind
//! `dispatch` unless its task sets `confirmation = none` (PROC 2.0.0 draft,
//! `DISPATCH_TASK`, rule E30). Otherwise the engine sends a call to a
//! built-in system or a `logistics` operation, and refuses every other
//! dispatch with a coded reason the task execution's `dispatch_refusal`
//! shows (the governance profile's codes).

use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::automation::load::{CDR_AQL, Operation};
use crate::moves::confirmation::Effect;

/// One `SYSTEM_CALL` of a `SYSTEM_REQUEST_TASK` the engine is about to make.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    /// `SYSTEM_CALL.service`.
    pub service: &'a str,
    /// The operation the approval confirmed for the call, if any.
    pub approved: Option<&'a Operation>,
    /// The operation the current `systems` snapshot declares, if any.
    pub current: Option<&'a Operation>,
    /// What the confirmation rule gives the dispatch, by what it reads and
    /// its task's `confirmation`.
    pub effect: Effect,
}

/// Why the engine sends nothing for a dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DispatchRefusal {
    /// The current `systems` snapshot declares no such operation.
    #[error("the systems setting no longer declares the operation")]
    Undeclared,
    /// The approval confirmed no such operation.
    #[error("the approval confirmed no such operation")]
    Unapproved,
    /// The operation's class differs from the approved one.
    #[error("the operation's class differs from the approved one")]
    ClassChanged,
    /// The operation's signature differs from the approved one.
    #[error("the operation's signature differs from the approved one")]
    SignatureChanged,
    /// The operation's class is called only by a person.
    #[error("the operation's class needs a person")]
    NeedsPerson,
    /// The call's `input_map` does not evaluate.
    #[error("the call's arguments do not evaluate")]
    ArgumentsUnevaluable,
}

impl DispatchRefusal {
    /// Returns the refusal's code in the terminology `openehr_proc`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Undeclared => "operation_undeclared",
            Self::Unapproved => "operation_unapproved",
            Self::ClassChanged => "operation_class_changed",
            Self::SignatureChanged => "operation_signature_changed",
            Self::NeedsPerson => "needs_person",
            Self::ArgumentsUnevaluable => "arguments_unevaluable",
        }
    }

    /// Returns the coded reason `TASK_EXECUTION.dispatch_refusal` holds.
    #[must_use]
    pub fn coded(self) -> DvCodedText {
        DvCodedText {
            value: self.to_string(),
            hyperlink: None,
            formatting: None,
            mappings: None,
            language: None,
            encoding: None,
            defining_code: CodePhrase {
                terminology_id: TerminologyId::new("openehr_proc", ""),
                code_string: self.code().to_owned(),
                preferred_term: None,
            },
        }
    }
}

/// What the engine does with a dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchVerdict {
    /// The engine sends the call under its service identity.
    Send,
    /// The dispatch becomes a `PROPOSAL` of kind `dispatch` with its
    /// arguments frozen.
    Propose,
    /// The engine sends nothing and the task stays `available` with the
    /// refusal.
    Refuse(DispatchRefusal),
}

/// Decides one system call the engine makes by itself.
#[must_use]
pub fn system_call(call: &Call<'_>) -> DispatchVerdict {
    if call.service == CDR_AQL {
        return DispatchVerdict::Send;
    }
    let Some(current) = call.current else {
        return DispatchVerdict::Refuse(DispatchRefusal::Undeclared);
    };
    let Some(approved) = call.approved else {
        return DispatchVerdict::Refuse(DispatchRefusal::Unapproved);
    };
    if current.class != approved.class {
        return DispatchVerdict::Refuse(DispatchRefusal::ClassChanged);
    }
    if current.signature != approved.signature {
        return DispatchVerdict::Refuse(DispatchRefusal::SignatureChanged);
    }
    match call.effect {
        Effect::Propose => DispatchVerdict::Propose,
        Effect::AtOnce if current.class == ActionClass::Logistics => DispatchVerdict::Send,
        Effect::AtOnce => DispatchVerdict::Refuse(DispatchRefusal::NeedsPerson),
    }
}
