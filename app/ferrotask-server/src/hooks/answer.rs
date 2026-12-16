// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The status table of a CDS Hooks call (`docs/architecture.md` section
//! 11.2).
//!
//! CDS Hooks 2.0.1 says "If your CDS Service has no decision support for the
//! user, your service should return a 200 HTTP response with an empty array
//! of cards" and that a service "MAY return other HTTP statuses,
//! specifically 4xx and 5xx HTTP error codes" (CDS Service Response, HTTP
//! Status Codes). FerroTASK answers `200` only for an evaluation that
//! completed; every [`Failure`] answers its status with an RFC 9457 problem
//! and no card list, and is logged with its typed reason: `503` with
//! `Retry-After` for an outage, `503` with none for a halt, `401` for a
//! client JWT check, `403` for a user who cannot act or a CDR that refuses
//! the exchanged token, and `500` otherwise. `412` never applies, since
//! FerroTASK asks for no prefetch and reads no FHIR server. The table is
//! FerroTASK's own design.

use axum::response::{IntoResponse, Response};
use ferrohealth_server::problem::Problem;
use ferrotask_cdr::error::{CdrError, Refusal};
use http::header::RETRY_AFTER;
use http::{HeaderValue, StatusCode};

use crate::smart::cds::CdsCheck;
use crate::smart::user::UserRefusal;

/// The seconds a `503` for an outage asks the client to wait.
pub const RETRY_AFTER_SECONDS: u32 = 5;

/// Why a CDS Hooks call gave no cards. No variant carries a token, a user
/// id, a patient id or a clinical value.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Failure {
    /// The client's JWT fails a check, or cannot be checked.
    #[error("the CDS client JWT is not admitted")]
    Trust(#[source] Box<CdsCheck>),
    /// The call's user cannot be acted for.
    #[error("the user cannot be acted for")]
    User(#[source] Box<UserRefusal>),
    /// No service has the id the path names.
    #[error("no CDS Service has the id")]
    UnknownService,
    /// The body is no hook call for the service.
    #[error("the request is no hook call for the service: {0}")]
    Malformed(String),
    /// The client is over its concurrency limit (section 25.6).
    #[error("the CDS client is over its concurrency limit")]
    Busy,
    /// The service's artefact, or every artefact, is halted (section 25.10).
    #[error("the artefact is halted")]
    Halted,
    /// A setting the call needs is not set.
    #[error("the {0} setting the call needs is not set")]
    Unconfigured(&'static str),
    /// The store did not answer.
    #[error("the execution store did not answer")]
    Store(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The CDR failed a call.
    #[error("the CDR failed the call")]
    Cdr(#[source] Box<CdrError>),
    /// The terminology server failed a question.
    #[error("the terminology server failed a question")]
    Terminology {
        /// Whether the server was unreachable or failed on its side.
        outage: bool,
    },
    /// The evaluation service refused the request or failed in itself.
    #[error("the evaluation failed: {0}")]
    Engine(String),
}

impl Failure {
    /// The refusal of a body that does not read as `what`. It names the
    /// category and the place of `error`, never its text, which quotes the
    /// value it could not read.
    pub(crate) fn unread(what: &str, error: &serde_json::Error) -> Self {
        let category = match error.classify() {
            serde_json::error::Category::Io => "input",
            serde_json::error::Category::Syntax => "syntax",
            serde_json::error::Category::Data => "data",
            serde_json::error::Category::Eof => "end of input",
        };
        Self::Malformed(format!(
            "the body does not read as a {what}: a {category} error at line {} column {}",
            error.line(),
            error.column()
        ))
    }

    /// Returns the status the call answers with.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        match self {
            Self::Trust(check) => check.status(),
            Self::User(refusal) => refusal.status(),
            Self::UnknownService => StatusCode::NOT_FOUND,
            Self::Malformed(_) => StatusCode::BAD_REQUEST,
            Self::Busy | Self::Halted | Self::Unconfigured(_) | Self::Store(_) => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            Self::Cdr(error) => cdr_status(error),
            Self::Terminology { outage: true } => StatusCode::SERVICE_UNAVAILABLE,
            Self::Terminology { outage: false } | Self::Engine(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }

    /// Returns whether the answer carries `Retry-After`: an outage a retry
    /// may outlast, never a halt, which waits on an operator.
    #[must_use]
    pub fn retry(&self) -> bool {
        match self {
            Self::Trust(check) => matches!(
                &**check,
                CdsCheck::Refused(refusal) if refusal.status() == StatusCode::SERVICE_UNAVAILABLE
            ),
            Self::User(refusal) => refusal.retry(),
            Self::Busy | Self::Store(_) | Self::Terminology { outage: true } => true,
            Self::Cdr(error) => cdr_status(error) == StatusCode::SERVICE_UNAVAILABLE,
            _ => false,
        }
    }
}

/// The status a CDR failure answers with: `403` for a refusal of the
/// exchanged token (`401`, a step-up challenge among them, or `403`),
/// `503` for an outage, and `500` for any other.
fn cdr_status(error: &CdrError) -> StatusCode {
    match error {
        CdrError::Refused {
            class: Refusal::Unauthorized | Refusal::AssuranceRefused | Refusal::Forbidden,
            ..
        } => StatusCode::FORBIDDEN,
        CdrError::Failed { .. }
        | CdrError::Timeout { .. }
        | CdrError::Unreachable { .. }
        | CdrError::Credentials { .. }
        | CdrError::Unrecorded { .. }
        | CdrError::Refused {
            class: Refusal::QueryTimeout,
            ..
        } => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = self.status();
        let request_id = match &self {
            Self::Cdr(error) => error.request_id().map(|id| id.as_str().to_owned()),
            _ => None,
        };
        tracing::warn!(
            status = status.as_u16(),
            reason = %self,
            cause = std::error::Error::source(&self).map(ToString::to_string),
            cdr_request_id = request_id,
            "a CDS Hooks call is refused"
        );
        let mut response = Problem::new(status)
            .with_detail(self.to_string())
            .into_response();
        if self.retry() {
            response
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(RETRY_AFTER_SECONDS));
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_cdr::error::{CdrError, Operation, Refusal, RequestId};
    use http::StatusCode;

    use super::Failure;

    fn refused(status: StatusCode, class: Refusal) -> Failure {
        Failure::Cdr(Box::new(CdrError::Refused {
            operation: Operation::StoredQuery,
            status,
            class,
            request_id: RequestId::random(),
        }))
    }

    #[test]
    fn each_failure_answers_its_status_of_the_table() {
        let cases = [
            (Failure::UnknownService, StatusCode::NOT_FOUND, false),
            (Failure::Busy, StatusCode::SERVICE_UNAVAILABLE, true),
            (Failure::Halted, StatusCode::SERVICE_UNAVAILABLE, false),
            (
                refused(StatusCode::UNAUTHORIZED, Refusal::AssuranceRefused),
                StatusCode::FORBIDDEN,
                false,
            ),
            (
                refused(StatusCode::FORBIDDEN, Refusal::Forbidden),
                StatusCode::FORBIDDEN,
                false,
            ),
            (
                refused(StatusCode::UNAUTHORIZED, Refusal::Unauthorized),
                StatusCode::FORBIDDEN,
                false,
            ),
            (
                Failure::Cdr(Box::new(CdrError::Unreachable {
                    operation: Operation::StoredQuery,
                    request_id: RequestId::random(),
                })),
                StatusCode::SERVICE_UNAVAILABLE,
                true,
            ),
            (
                Failure::Terminology { outage: true },
                StatusCode::SERVICE_UNAVAILABLE,
                true,
            ),
            (
                Failure::Terminology { outage: false },
                StatusCode::INTERNAL_SERVER_ERROR,
                false,
            ),
            (
                refused(StatusCode::BAD_REQUEST, Refusal::Malformed),
                StatusCode::INTERNAL_SERVER_ERROR,
                false,
            ),
        ];
        for (failure, status, retry) in cases {
            assert_eq!(status, failure.status(), "{failure:?}");
            assert_eq!(retry, failure.retry(), "{failure:?}");
        }
    }

    #[test]
    fn an_unread_body_is_refused_without_its_values() {
        let body = br#"{"feedback":[{"card":"0194c0de-0000-7000-8000-000000000001","outcome":"invented-outcome"}]}"#;
        let error = serde_json::from_slice::<ferrotask_cds_hooks::feedback::FeedbackRequest>(body)
            .unwrap_err();
        assert!(
            error.to_string().contains("invented"),
            "the serde text quotes the value"
        );
        let refused = Failure::unread("Feedback request", &error);
        assert_eq!(StatusCode::BAD_REQUEST, refused.status());
        let shown = format!("{refused} {refused:?}");
        assert!(!shown.contains("invented"), "{shown}");
        assert!(shown.contains("a data error at line 1"), "{shown}");
    }
}
