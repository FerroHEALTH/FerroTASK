// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR adapter: the engine's [`CdrPort`](ferrotask_engine::cdr::CdrPort)
//! over the generated ITS-REST 1.1.0 client of `openehr-its`
//! (`docs/architecture.md` section 9.1).
//!
//! [`adapter`] is the port's production implementation, [`capability`] the
//! CDR's declaration that it binds a system caller by every restriction
//! (section 11.3), [`commit`] the commit points with their key and
//! reconciliation (section 9.4), [`credentials`] the
//! service identity's client credentials token (section 9.5), [`existence`]
//! the reference CDR's EHR existence check the privacy role reconciles
//! erasures with (section 8.5), [`feed`] the reference CDR's change feed,
//! an extension of that CDR (section 9.3), [`onward`] a person's identity
//! on every call through the token exchange (sections 9.5 and 11.3),
//! [`scoped`] the service identity's tokens for its background reads, one
//! per scope, and [`error`] the typed failure every call returns, which carries the upstream status,
//! the refusal class and the request id and never the CDR's error body.
//!
//! openEHR is a registered trademark of the openEHR Foundation.

pub mod adapter;
pub mod capability;
pub mod commit;
pub mod credentials;
pub mod error;
pub mod existence;
pub mod feed;
pub mod onward;
pub mod scoped;
