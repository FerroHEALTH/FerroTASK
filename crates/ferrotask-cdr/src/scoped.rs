// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The service identity's tokens for its background reads, one per scope a
//! call needs (`docs/architecture.md` section 9.5).
//!
//! The scheduler, the callback service and the acts of the engine read under
//! the service identity, and what they read follows from the artefact at
//! hand. Each call therefore asks for the scope of that call alone: the
//! stored query it registers or runs, the operational template it fetches,
//! and read on the templates the running artefacts are compiled against
//! ([`ReadTemplates`]), since a query returns a composition only where a
//! `composition-<template>` read scope covers it (FerroEHR book,
//! `explanation/smart-scopes.md`). Which scope opens an EHR by its subject
//! or its id is that table's too: `composition-*`, read. No specification
//! governs one token per scope: our own design.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Mutex, PoisonError};

use ferrohealth_smart::client::{ClientCredentials, TokenError};
use ferrohealth_smart::scope::ScopeSet;
use ferrotask_engine::cdr::{Query, StoredQuery, TemplateId, read_scopes};
use openehr_its::rest::client::CredentialsError;

use crate::credentials::ServiceToken;

/// The tokens held side by side; past it the held ones are dropped and
/// fetched again as calls need them.
const HELD: usize = 256;

/// The templates whose compositions the service identity's calls read.
#[async_trait::async_trait]
pub trait ReadTemplates: Send + Sync {
    /// Returns their template ids, as they are now.
    ///
    /// # Errors
    ///
    /// Returns the source's error when they cannot be read.
    async fn templates(&self)
    -> Result<BTreeSet<String>, Box<dyn std::error::Error + Send + Sync>>;
}

/// What one call of the port needs a scope for.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Needs<'a> {
    /// An EHR, by its subject or its id.
    Ehr,
    /// A stored query registered, and read back where it is stored already.
    Registering(&'a StoredQuery),
    /// A stored query run.
    Running(&'a Query),
    /// A composition read by its version, which names no template.
    Composition,
    /// An operational template fetched.
    Template(&'a TemplateId),
    /// A contribution, which the commit lane alone makes, under a scope of
    /// its own.
    Commit,
}

/// The service identity's tokens, one per scope, each fetched at the first
/// call that needs it and renewed as [`ServiceToken`] says.
pub(crate) struct ScopedTokens {
    grant: ClientCredentials,
    templates: Box<dyn ReadTemplates>,
    held: Mutex<BTreeMap<String, ServiceToken>>,
}

impl fmt::Debug for ScopedTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedTokens").finish_non_exhaustive()
    }
}

/// A commit asked of an adapter that takes a token per read.
#[derive(Debug, thiserror::Error)]
#[error("a commit runs under the commit lane's own scope")]
struct NoCommit;

/// The scope of a call that forms no scope token (RFC 6749 §3.3).
#[derive(Debug, thiserror::Error)]
#[error("the scope a call needs is no SMART scope")]
struct Unscoped(#[source] ferrohealth_smart::scope::ScopeError);

impl ScopedTokens {
    /// The tokens of `grant`, with read on what `templates` names.
    pub(crate) fn new(grant: ClientCredentials, templates: impl ReadTemplates + 'static) -> Self {
        Self {
            grant,
            templates: Box::new(templates),
            held: Mutex::new(BTreeMap::new()),
        }
    }

    /// Returns the token for a call that needs `needs`.
    ///
    /// # Errors
    ///
    /// Returns [`CredentialsError`] when the templates cannot be read, the
    /// scope forms none or the token client does not build.
    pub(crate) async fn token(&self, needs: Needs<'_>) -> Result<ServiceToken, CredentialsError> {
        let scope = match needs {
            Needs::Ehr => "system/composition-*.r".to_owned(),
            Needs::Registering(query) => query.query().system_scope("cr"),
            Needs::Running(query) => self.reading(Some(query.system_scope("s"))).await?,
            Needs::Composition => self.reading(None).await?,
            Needs::Template(TemplateId::Adl14(id) | TemplateId::Adl2(id)) => {
                format!("system/template-{id}.r")
            }
            Needs::Commit => return Err(CredentialsError::new(NoCommit)),
        };
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(token) = held.get(&scope) {
            return Ok(token.clone());
        }
        let mut grant = self.grant.clone();
        grant.scope =
            Some(ScopeSet::parse(&scope).map_err(|error| CredentialsError::new(Unscoped(error)))?);
        let token =
            ServiceToken::new(grant).map_err(|error: TokenError| CredentialsError::new(error))?;
        if held.len() >= HELD {
            held.clear();
        }
        held.insert(scope, token.clone());
        Ok(token)
    }

    /// Returns `query`, when given, with read on each of the templates.
    async fn reading(&self, query: Option<String>) -> Result<String, CredentialsError> {
        let templates = self
            .templates
            .templates()
            .await
            .map_err(CredentialsError::new)?;
        Ok(read_scopes(query, &templates))
    }
}
