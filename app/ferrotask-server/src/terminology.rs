// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The adapter of `ferrotask-cds`'s `TerminologyServer` port over
//! FerroBRIDGE's `ferrobridge-term` client.
//!
//! It answers every terminology function of a CDS 3.0.0 evaluation (draft
//! master07, `docs/architecture.md` section 24.4).
//!
//! `in_value_set` is `ValueSet/$validate-code` with the value set's URL and
//! version, `systemVersion` and the code; `subsumes`, `subsumed_by` and
//! `equivalent` are `CodeSystem/$subsumes` with `version`, each read by its
//! row of master07. A `$validate-code` `result` of `false` is "not a member"
//! only when the server checked the code: an error issue that says the
//! check could not run is a [`TerminologyError::Unchecked`]. Every refused
//! or failed call is a [`TerminologyError`] carrying the upstream status and
//! body, never a negative answer (master07, "Failure").

use std::future::Future;

use axum::http::StatusCode;
use ferrobridge_term::client::Client;
use ferrobridge_term::error::{Error, Outcome, UpstreamError};
use ferrobridge_term::outcome::{SubsumesOutcome, ValidateOutcome, ValidationDetails};
use ferrobridge_term::request::{Coded, Subsumption as SubsumptionRequest, Validation};
use ferrotask_cds::evaluate::terminology::{Answer, Function, Question, TerminologyServer};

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
    /// A CDS question lacked the value set or second code its function
    /// takes, so no call is made.
    #[error("the terminology question lacks the value set or code its function takes")]
    Unasked,
    /// The server answered `result` `false` with an issue saying it could not
    /// check the code: an unknown code system or value set, a value set it
    /// cannot expand, or another error it names.
    #[error("the terminology server could not check the code ({operation})")]
    Unchecked {
        /// The operation, as `Resource/$code`.
        operation: &'static str,
        /// The `issues` the server returned, absent when the answer named
        /// only unknown code systems.
        outcome: Option<Box<Outcome>>,
    },
}

impl TerminologyError {
    /// Returns the status the server answered with, when it answered.
    #[must_use]
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Self::Call(source) => source.upstream_status(),
            Self::Unread { .. } | Self::Unchecked { .. } | Self::Unasked => None,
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
            Self::Call(_) | Self::Unread { .. } | Self::Unchecked { .. } | Self::Unasked => None,
        }
    }

    /// Returns the `OperationOutcome` of an answer that could not check the
    /// code.
    #[must_use]
    pub fn unchecked_outcome(&self) -> Option<&Outcome> {
        match self {
            Self::Unchecked { outcome, .. } => outcome.as_deref(),
            Self::Call(_) | Self::Unread { .. } | Self::Unasked => None,
        }
    }
}

/// The `tx-issue-type` codes that report the code itself as outside the
/// value set: not in it, unknown in its system, or not selectable
/// (<https://build.fhir.org/ig/FHIR/fhir-tools-ig/CodeSystem-tx-issue-type.html>).
const NOT_A_MEMBER: [&str; 3] = ["not-in-vs", "invalid-code", "code-rule"];

/// Reads a `$validate-code` answer as membership, or as an answer that
/// could not check the code.
///
/// A `false` `result` is "not a member" only when the answer carries no
/// `fatal` issue, no `error` issue that names anything but the code's own
/// membership, and no unknown code system (`docs/architecture.md` section
/// 5.4).
fn membership(outcome: ValidateOutcome) -> Result<bool, TerminologyError> {
    match outcome {
        ValidateOutcome::Valid { .. } => Ok(true),
        ValidateOutcome::Invalid {
            outcome, details, ..
        } => {
            let ValidationDetails {
                caused_by_unknown_systems,
                unknown_systems,
                ..
            } = *details;
            let blocking = outcome.as_ref().is_some_and(|outcome| {
                outcome
                    .issues
                    .iter()
                    .any(|issue| match issue.severity.as_str() {
                        "fatal" => true,
                        "error" => !issue
                            .tx_issue_type
                            .as_ref()
                            .is_some_and(|tx| NOT_A_MEMBER.contains(&tx.code.as_str())),
                        _ => false,
                    })
            });
            if blocking || !caused_by_unknown_systems.is_empty() || !unknown_systems.is_empty() {
                Err(TerminologyError::Unchecked {
                    operation: ferrobridge_term::VALIDATE_CODE,
                    outcome: outcome.map(Box::new),
                })
            } else {
                Ok(false)
            }
        }
        _ => Err(TerminologyError::Unread {
            operation: ferrobridge_term::VALIDATE_CODE,
        }),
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

/// A CDS evaluation's terminology question the server did not answer.
///
/// It displays the failure with the status the server answered, which the
/// result's `terminology_failure` message records (CDS 3.0.0 draft
/// master07, "Failure").
#[derive(Debug, thiserror::Error)]
#[error("{source}{}", .source.status().map(|status| format!(", status {}", status.as_u16())).unwrap_or_default())]
pub struct AskError {
    /// The failed call.
    #[source]
    pub source: TerminologyError,
}

impl From<TerminologyError> for AskError {
    fn from(source: TerminologyError) -> Self {
        Self { source }
    }
}

impl From<Error> for AskError {
    fn from(source: Error) -> Self {
        Self {
            source: TerminologyError::Call(source),
        }
    }
}

/// Returns the version an answer was given at: the version the module pins.
///
/// R4's `$subsumes` reports no version, and `$validate-code` reports the
/// code system's and never the value set's, while a server asked at a
/// version it does not hold fails (master07, "Failure").
fn answered_version(pinned: Option<&String>) -> String {
    // NOTE: CDS 3.0.0 draft master10 TERMINOLOGY_ANSWER.version: the pinned version is the one that answered, and an unpinned module records none.
    pinned.cloned().unwrap_or_default()
}

impl TerminologyServer for ServerTerminology {
    type Error = AskError;

    fn ask(&self, question: &Question) -> impl Future<Output = Result<Answer, AskError>> + Send {
        let question = question.clone();
        async move {
            let a = &question.code_a;
            match (question.function, &question.value_set, &question.code_b) {
                (Function::InValueSet, Some(set), _) => {
                    let mut validation = Validation::new(
                        set.url.clone(),
                        Coded::Code {
                            system: a.system.clone(),
                            code: a.code.clone(),
                            version: a.version.clone(),
                            display: None,
                        },
                    );
                    validation.value_set_version.clone_from(&set.version);
                    let holds = membership(self.client.validate(&validation).await?)?;
                    Ok(Answer {
                        holds,
                        version: answered_version(set.version.as_ref()),
                    })
                }
                (function, _, Some(b)) if function != Function::InValueSet => {
                    let mut request = SubsumptionRequest::new(&a.system, &a.code, &b.code);
                    if let Some(version) = &a.version {
                        request = request.with_version(version);
                    }
                    let outcome = self.client.subsumes(&request).await?;
                    let holds = match function {
                        Function::Subsumes => matches!(
                            outcome,
                            SubsumesOutcome::Equivalent | SubsumesOutcome::Subsumes
                        ),
                        Function::SubsumedBy => matches!(
                            outcome,
                            SubsumesOutcome::Equivalent | SubsumesOutcome::SubsumedBy
                        ),
                        Function::Equivalent | Function::InValueSet => {
                            outcome == SubsumesOutcome::Equivalent
                        }
                    };
                    Ok(Answer {
                        holds,
                        version: answered_version(a.version.as_ref()),
                    })
                }
                _ => Err(AskError::from(TerminologyError::Unasked)),
            }
        }
    }
}
