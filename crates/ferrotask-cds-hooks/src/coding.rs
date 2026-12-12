// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS Hooks 2.0.1 `Coding` data type (Data Types, Coding).

use serde::{Deserialize, Serialize};

/// A code in a code system, with an optional display text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coding {
    /// The code.
    pub code: String,
    /// The code system the code is a code of.
    pub system: String,
    /// The human-readable label, required for an override reason a CDS
    /// Service provides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}
