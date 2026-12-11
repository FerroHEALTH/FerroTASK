// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The automation policy of owner decision 9 (`docs/architecture.md`
//! section 10), the one module every artefact path calls.
//!
//! An action is classified by three facts the engine checks without knowing
//! any clinical meaning: the [`class::ActionClass`] the uploader declares
//! and the approver confirms, the [`class::RmClass`] it commits, and its
//! [`trigger::Trigger`]. [`load`] classifies an artefact at load into
//! bookkeeping (A0), logistics (A1), proposals (A2a) and the A2b actions a
//! grant can cover, and refuses what the never-list of section 10.4 forbids.
//! [`approval`] records the approver's confirmed classes and enables an A2b
//! grant only on its checks. The upload [`manifest`] carries each output's declared
//! class. [`run`] decides an A2b action at run time from the grant, the
//! switch, the CDR's declaration and the presence of every bound input, and
//! decides a cancellation; [`commit`] re-checks every entry at the commit
//! point; [`dispatch`] checks every call against the current `systems`
//! snapshot; [`unattended`] judges whether an output of a CDS 3.0.0
//! module may act without a person by the draft's automation refusals;
//! and a [`proposal::Proposal`] is what a person confirms. The
//! policy fails closed: an unattended action is allowed only when
//! every check passes, and everything else is a proposal or a refusal.

pub mod approval;
pub mod class;
pub mod commit;
pub mod dispatch;
pub mod load;
pub mod manifest;
pub mod proposal;
pub mod run;
pub mod trigger;
pub mod unattended;
