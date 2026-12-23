// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The SMART discovery document, `/.well-known/smart-configuration`.
//!
//! It stands below the public base URL (SMART App Launch 2.2.0, Conformance,
//! §Using Well-Known), and an app such as the console reads it before a
//! launch.
//!
//! FerroTASK is a resource server, so every endpoint the document names is
//! one of the authorization server `[auth]` trusts, taken from that server's
//! own metadata. FerroTASK adds the capabilities of its two scope families
//! and what `[auth] capabilities` and `[auth] scopes_supported` list.
//! [`described`] chooses the issuer by the family's one rule, and its
//! metadata is read when it is first needed, so start never waits on it
//! (`docs/architecture.md` section 11.5).

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use ferrohealth_smart::config::Resolved;
use ferrohealth_smart::resource::LazyResourceServer;
use ferrohealth_smart::resource::configuration::{SMART_CONFIGURATION, SmartOptions};
use ferrohealth_smart::resource::described::{
    Candidate, DescribeError, Described, Metadata, describe,
};

use crate::api::error::{ApiError, proc};
use crate::smart::table::FAMILIES;

/// The detail of a document whose authorization server cannot be read.
pub const UNREAD: &str = "the metadata of the authorization server could not be read";

/// Returns the issuer of `resolved` the document describes, or `None` when
/// none has metadata to describe, because each one's key set is a file.
///
/// # Errors
///
/// Returns the [`DescribeError`] of a `described_issuer` whose metadata is
/// not available, and of several issuers with none named.
pub fn described(resolved: &Resolved) -> Result<Option<Described<()>>, DescribeError> {
    let candidates = resolved.issuers.iter().map(|settings| {
        let metadata = if settings.jwks_file.is_none() {
            Metadata::Available
        } else {
            Metadata::Absent
        };
        Candidate::new(settings.issuer.clone(), settings.kind, metadata, ())
    });
    match describe(candidates, resolved.described_issuer.as_ref()) {
        Ok(described) => Ok(Some(described)),
        Err(DescribeError::NoneEligible) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The document's issuer and what FerroTASK adds to its metadata.
#[derive(Debug, Clone)]
pub struct Discovery {
    /// The authorization server the document describes.
    server: Arc<LazyResourceServer>,
    /// What FerroTASK adds.
    options: Arc<SmartOptions>,
}

impl Discovery {
    /// Returns the document over `server`, with what `resolved` lists.
    #[must_use]
    pub fn new(server: Arc<LazyResourceServer>, resolved: &Resolved) -> Self {
        Self {
            server,
            options: Arc::new(resolved.smart_options().with_openehr_families(&FAMILIES)),
        }
    }

    /// Returns the document's route, which takes no token.
    pub fn routes(self) -> Router {
        Router::new()
            .route(SMART_CONFIGURATION, get(document))
            .with_state(self)
    }
}

/// `GET /.well-known/smart-configuration`: the document, and `503` while the
/// authorization server's metadata cannot be read.
async fn document(State(discovery): State<Discovery>) -> Response {
    match discovery.server.server().await {
        Ok(server) => Json(server.smart_configuration(&discovery.options)).into_response(),
        Err(error) => {
            tracing::warn!(%error, "the SMART configuration is not answered");
            ApiError::new(proc::UNAVAILABLE, UNREAD).into_response()
        }
    }
}
