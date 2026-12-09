// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[auth]` section: the role claim that names the administrator.
//!
//! It is bootstrap because without it no operator can sign in to make the
//! first settings change (`docs/architecture.md` section 25.11). The issuer and
//! audience join with the resource server. No specification governs this:
//! our own design.

use serde::{Deserialize, Serialize};

/// The `[auth]` section as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthSection {
    /// The role claim that names an administrator.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub administrator_claim: Option<String>,
}
