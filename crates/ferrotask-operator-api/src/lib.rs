// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator documents and the runtime settings schemas of FerroTASK, as
//! serde types the server and the operator console compile against
//! (`docs/architecture.md` sections 12, 15 and 25.11).
//!
//! [`settings`] types every runtime settings group with its safe default.
//! [`execution`] holds what the operator API answers about a running work
//! plan execution, and [`history`] what it answers about its events. Each
//! operator document carries only the attributes section 12 lists: no
//! subject, EHR id, encounter, owner, performer, entry, decision result,
//! context value or error body (GDPR Art 5(1)(c) and 25(2)), so no document
//! resolves an instance to a patient. The crate links no runtime, database
//! or HTTP crate.

pub mod execution;
pub mod halt;
pub mod history;
pub mod paths;
pub mod settings;
