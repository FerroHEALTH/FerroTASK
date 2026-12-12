// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Discovery response (CDS Hooks 2.0.1, Discovery): the services a CDS
//! server hosts, each with its hook and id.
//!
//! FerroTASK asks for no `prefetch`: a decision module reads the openEHR CDR
//! itself by archetype and template paths, which no prefetch template can
//! name (CDS 3.0.0 draft master06; `docs/architecture.md` section 11.2), so
//! the type carries no such member.

use serde::{Deserialize, Serialize};

/// The Discovery response: every service, an empty list when none is
/// hosted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Services {
    /// The CDS Services.
    pub services: Vec<Service>,
}

/// One CDS Service of the Discovery response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Service {
    /// The hook the service is invoked on.
    pub hook: String,
    /// The human-friendly name of the service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The description of the service.
    pub description: String,
    /// The `{id}` of `{baseUrl}/cds-services/{id}`.
    pub id: String,
    /// A human-friendly description of the preconditions of its use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_requirements: Option<String>,
}
