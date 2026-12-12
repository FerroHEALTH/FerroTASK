// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What FerroTASK honours for a caller beyond a `user/` grant
//! (`docs/architecture.md` section 11.5).
//!
//! A `patient/` grant counts only for a token of the issuer whose tokens
//! the REST API exchanges at the CDR (`[credentials.onward]`): its `ehrId`
//! names an EHR of the CDR FerroTASK reads, and the launch context of any
//! other issuer means nothing here (SMART on openEHR, `master07 §Context
//! Selection`). A bare `system/` wildcard on execution and task records
//! counts only for a client the `systems` runtime setting names, read at
//! each request. No specification governs either rule: our own design.

use std::sync::Arc;

use ferrohealth_smart::resource::{Caller, Honoured};

use crate::settings::snapshot::SettingsCache;

/// The rules a caller's grant is honoured by.
#[derive(Clone)]
pub struct Honours {
    /// The issuer whose `ehrId` names an EHR of the CDR.
    bound: Option<String>,
    /// Where the `systems` setting is read.
    cache: Option<Arc<SettingsCache>>,
}

impl std::fmt::Debug for Honours {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Honours")
            .field("bound", &self.bound)
            .finish_non_exhaustive()
    }
}

impl Honours {
    /// The rules for a deployment whose CDR's issuer is `bound`, its systems
    /// read from `cache`.
    #[must_use]
    pub const fn new(bound: Option<String>, cache: Option<Arc<SettingsCache>>) -> Self {
        Self { bound, cache }
    }

    /// The rules that honour nothing beyond a `user/` grant.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            bound: None,
            cache: None,
        }
    }

    /// What is honoured for `caller`.
    #[must_use]
    pub fn of(&self, caller: &Caller) -> Honoured {
        let patient = self
            .bound
            .as_deref()
            .is_some_and(|bound| caller.issuer() == Some(bound));
        let backend = match (caller.client_id(), &self.cache) {
            (Some(client), Some(cache)) => cache.current().is_ok_and(|snapshot| {
                let systems = &snapshot.groups().systems;
                systems
                    .services
                    .iter()
                    .any(|system| system.client_id == client)
                    || systems
                        .organisations
                        .iter()
                        .any(|organisation| organisation.client_id == client)
            }),
            _ => false,
        };
        Honoured { backend, patient }
    }
}
