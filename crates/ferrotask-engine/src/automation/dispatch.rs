// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The check before every dispatch (`docs/architecture.md` sections 7.6 and
//! 10.3).
//!
//! The engine reads the operation from the current `systems` snapshot. A
//! missing operation or endpoint, or a class or signature that differs from
//! what the approval confirmed, holds the task. An unattended call of any
//! class other than `logistics`, or on a trigger that reads patient data,
//! becomes a proposal, so a deny-listed class is never called unattended
//! (section 10.4 item 8). A built-in internal read runs on any trigger.

use crate::automation::class::ActionClass;
use crate::automation::load::{CDR_AQL, GDL2_EVALUATE, Handling, Operation, dispatch_handling};
use crate::automation::trigger::{Firing, Trigger};

/// One `SYSTEM_REQUEST` or `EVENT_ACTION.system_call` about to be made.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    /// `SYSTEM_CALL.system_id`.
    pub system_id: &'a str,
    /// The operation the approval confirmed for the call, if any.
    pub approved: Option<&'a Operation>,
    /// The operation the current `systems` snapshot declares, if any.
    pub current: Option<&'a Operation>,
    /// Who fires it.
    pub firing: Firing,
    /// What fires it.
    pub trigger: Trigger,
}

/// Why a dispatch is refused and its task held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Held {
    /// The current `systems` snapshot declares no such operation.
    #[error("the systems setting no longer declares the operation")]
    Missing,
    /// The approval confirmed no such operation.
    #[error("the approval confirmed no such operation")]
    Unapproved,
    /// The operation's class differs from the approved one.
    #[error("the operation's class is {current}, not the approved {approved}")]
    ClassChanged {
        /// The approved class.
        approved: ActionClass,
        /// The current class.
        current: ActionClass,
    },
    /// The operation's signature differs from the approved one.
    #[error("the operation's signature differs from the approved one")]
    SignatureChanged,
}

/// What the engine does with a dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchVerdict {
    /// The engine makes the call unattended, under its service identity.
    Unattended,
    /// The call runs inside the performer's request, under their identity.
    AsPerformer,
    /// The performer confirms the call before it runs.
    ConfirmFirst,
    /// The dispatch becomes a proposal a performer carries out under their
    /// own identity.
    Propose,
    /// The dispatch is refused and the task held.
    Hold(Held),
}

/// Decides one system call at dispatch.
#[must_use]
pub fn system_call(call: &Call<'_>) -> DispatchVerdict {
    if call.system_id == CDR_AQL || call.system_id == GDL2_EVALUATE {
        return match call.firing {
            Firing::Human => DispatchVerdict::AsPerformer,
            Firing::NonHuman => DispatchVerdict::Unattended,
        };
    }
    let Some(current) = call.current else {
        return DispatchVerdict::Hold(Held::Missing);
    };
    let Some(approved) = call.approved else {
        return DispatchVerdict::Hold(Held::Unapproved);
    };
    if current.class != approved.class {
        return DispatchVerdict::Hold(Held::ClassChanged {
            approved: approved.class,
            current: current.class,
        });
    }
    if current.signature != approved.signature {
        return DispatchVerdict::Hold(Held::SignatureChanged);
    }
    match dispatch_handling(current.class, call.firing, call.trigger) {
        Handling::Logistics => DispatchVerdict::Unattended,
        Handling::ConfirmFirst => DispatchVerdict::ConfirmFirst,
        Handling::Attended => DispatchVerdict::AsPerformer,
        Handling::Proposal | Handling::Manual | Handling::Bookkeeping | Handling::Grantable(_) => {
            DispatchVerdict::Propose
        }
    }
}

/// Decides a performer's dispatch of an `EXTERNAL_REQUEST`: made in their
/// request when the current `systems` snapshot still configures the
/// organisation's endpoint, held otherwise.
#[must_use]
pub fn external_request(endpoint_configured: bool) -> DispatchVerdict {
    if endpoint_configured {
        DispatchVerdict::AsPerformer
    } else {
        DispatchVerdict::Hold(Held::Missing)
    }
}
