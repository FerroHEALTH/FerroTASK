// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The terminology port's adapter over FerroBRIDGE's `ferrobridge-term`
//! client, the production answer to every `is_a` call
//! (`docs/architecture.md` sections 5.4 and 24.4).
//!
//! Each method answers what the operation's `out` parameters state. A value
//! set the server does not know is the one negative answer `$expand` gives;
//! every refused or failed call is a [`TerminologyError`] carrying the
//! upstream status and body, never a negative answer. A translation keeps
//! only the equivalent matches in the target system.

use std::future::Future;

use axum::http::StatusCode;
use ferrobridge_term::client::Client;
use ferrobridge_term::error::{Error, UpstreamError};
use ferrobridge_term::outcome::{ExpandOutcome, SubsumesOutcome};
use ferrobridge_term::request::{Expansion, Subsumption as SubsumptionRequest, Translation};
use ferrotask_engine::terminology::{Subsumption, TerminologyPort};

/// A terminology call that did not reach an answer the operation states.
///
/// The display names the failure class only; the status, the body and the
/// `OperationOutcome` are read through the accessors and are never logged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TerminologyError {
    /// The client refused the request or the server refused or failed it.
    #[error("the terminology server call failed ({})", .0.kind())]
    Call(#[source] Error),
    /// The server answered in a form this build of the client does not read.
    #[error("the terminology server answered {operation} in a form FerroTASK does not read")]
    Unread {
        /// The operation, as `Resource/$code`.
        operation: &'static str,
    },
}

impl TerminologyError {
    /// Returns the status the server answered with, when it answered.
    #[must_use]
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Self::Call(source) => source.upstream_status(),
            Self::Unread { .. } => None,
        }
    }

    /// Returns the server's answer, its body and `OperationOutcome`, when it
    /// answered.
    #[must_use]
    pub fn upstream(&self) -> Option<&UpstreamError> {
        match self {
            Self::Call(
                Error::Refused { upstream, .. }
                | Error::ServerFailure { upstream, .. }
                | Error::Unauthorized { upstream, .. }
                | Error::Renewal { upstream, .. },
            ) => Some(upstream),
            Self::Call(_) | Self::Unread { .. } => None,
        }
    }
}

impl From<Error> for TerminologyError {
    fn from(source: Error) -> Self {
        Self::Call(source)
    }
}

/// The engine's terminology port over one configured terminology server.
#[derive(Debug, Clone)]
pub struct ServerTerminology {
    client: Client,
}

impl ServerTerminology {
    /// Creates the adapter over `client`.
    #[must_use]
    pub fn new(client: Client) -> Self {
        Self { client }
    }
}

impl TerminologyPort for ServerTerminology {
    type Error = TerminologyError;

    fn subsumes(
        &self,
        system: &str,
        code_a: &str,
        code_b: &str,
    ) -> impl Future<Output = Result<Subsumption, Self::Error>> + Send {
        let request = SubsumptionRequest::new(system, code_a, code_b);
        async move {
            Ok(match self.client.subsumes(&request).await? {
                SubsumesOutcome::Equivalent => Subsumption::Equivalent,
                SubsumesOutcome::Subsumes => Subsumption::Subsumes,
                SubsumesOutcome::SubsumedBy => Subsumption::SubsumedBy,
                SubsumesOutcome::NotSubsumed => Subsumption::NotSubsumed,
            })
        }
    }

    fn validate_code(
        &self,
        value_set: &str,
        system: &str,
        code: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        let (value_set, system, code) = (value_set.to_owned(), system.to_owned(), code.to_owned());
        async move {
            Ok(self
                .client
                .validate_code(&value_set, &system, &code)
                .await?
                .is_valid())
        }
    }

    fn value_set_known(
        &self,
        value_set: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        let expansion = Expansion::new(value_set).with_page(0, 0);
        async move {
            Ok(match self.client.expand(&expansion).await? {
                ExpandOutcome::Expanded(_) => true,
                ExpandOutcome::NotFound { .. } => false,
                _ => {
                    return Err(TerminologyError::Unread {
                        operation: ferrobridge_term::EXPAND,
                    });
                }
            })
        }
    }

    fn translate(
        &self,
        system: &str,
        code: &str,
        target_system: &str,
    ) -> impl Future<Output = Result<Vec<String>, Self::Error>> + Send {
        let translation = Translation::new(system, code).with_target_system(target_system);
        let target = target_system.to_owned();
        async move {
            let outcome = self.client.translate(&translation).await?;
            Ok(outcome
                .accepted()
                .filter_map(|found| found.concept.as_ref())
                .filter(|concept| concept.system.as_deref() == Some(target.as_str()))
                .filter_map(|concept| concept.code.clone())
                .collect())
        }
    }
}
