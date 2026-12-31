// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The typed failures of a CDR call (`docs/architecture.md` section 9.1).
//!
//! A failure carries the operation, the upstream status, the typed refusal
//! class and the request id FerroTASK sent, never the CDR's error body: the
//! adapter reads a body only to choose the class, then discards it, since a
//! body can name an EHR id or quote a clinical value. An operator follows
//! the request id in the CDR's own logs. The engine's message for a failed
//! send is not kept either, because it names the URL, and an ITS-REST path
//! carries the EHR id. Our own design.

use std::fmt;

use http::StatusCode;

/// The request id FerroTASK sends as `X-Request-Id` on every call.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(String);

impl RequestId {
    /// Returns a new random request id.
    #[must_use]
    pub fn random() -> Self {
        Self(uuid::Uuid::now_v7().to_string())
    }

    /// Returns the id.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The port operation a failure belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Operation {
    /// `GET /ehr?subject_id&subject_namespace`.
    ResolveEhr,
    /// `GET /ehr/{ehr_id}`.
    ReadEhr,
    /// `PUT /definition/query/{qualified_query_name}/{version}`, and the
    /// read back of a stored version on a `409`.
    RegisterQuery,
    /// `POST /query/{qualified_query_name}/{version}`.
    StoredQuery,
    /// `GET /ehr/{ehr_id}/composition/{version_uid}`.
    ReadComposition,
    /// `GET /ehr/{ehr_id}/versioned_composition/{id}/version/{version_uid}`.
    ReadVersion,
    /// `GET /definition/template/adl1.4/{template_id}` or
    /// `GET /definition/template/adl2/{template_id}`.
    FetchTemplate,
    /// `POST /ehr/{ehr_id}/contribution`.
    Commit,
    /// The reference CDR's existence check,
    /// `GET {rest_root}/extensions/v1/admin/ehr-existence`.
    EhrExistence,
    /// The CDR's SMART discovery document,
    /// `GET {rest_root}/.well-known/smart-configuration`.
    Discovery,
    /// The reference CDR's change feed read,
    /// `GET {rest_root}/extensions/v1/admin/outbox/{reader}`.
    FeedRead,
    /// The reference CDR's change feed acknowledgement,
    /// `POST {rest_root}/extensions/v1/admin/outbox/{reader}/ack`.
    FeedAcknowledge,
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ResolveEhr => "the EHR resolution",
            Self::ReadEhr => "the EHR read",
            Self::RegisterQuery => "the stored query registration",
            Self::StoredQuery => "the stored query",
            Self::ReadComposition => "the composition read",
            Self::ReadVersion => "the composition version read",
            Self::FetchTemplate => "the template fetch",
            Self::Commit => "the contribution commit",
            Self::EhrExistence => "the EHR existence check",
            Self::Discovery => "the discovery document read",
            Self::FeedRead => "the change feed read",
            Self::FeedAcknowledge => "the change feed acknowledgement",
        })
    }
}

/// The class of a refusal, chosen from the status and the operation, and
/// for a `400` from whether the body lists validation errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Refusal {
    /// `400`: the request is malformed.
    Malformed,
    /// `400` on a commit whose body lists validation errors: the content
    /// does not validate against its template.
    Invalid,
    /// `401`: the credential was refused, also after one renewal.
    Unauthorized,
    /// `401` with the RFC 9470 §3 challenge `insufficient_user_authentication`:
    /// the identity's authentication is below the CDR's assurance minimum,
    /// which a new token of the same identity does not change; FerroTASK
    /// reports it as `cdr_assurance_refused` (`docs/architecture.md`
    /// section 11.3).
    AssuranceRefused,
    /// `403`: the identity may not make the call.
    Forbidden,
    /// `404` where it is not the EHR's absence: an unknown template, an
    /// unknown stored query, or an unknown EHR for a commit.
    NotFound,
    /// `406`: the CDR cannot serve the representation asked for.
    NotAcceptable,
    /// `408`: the CDR aborted the query at its execution time limit.
    QueryTimeout,
    /// `409`: the commit conflicts with the CDR's state, such as a
    /// preceding version that is no longer the latest, or a stored query
    /// version already holds another text.
    Conflict,
    /// A status the operation does not document.
    Undocumented,
}

impl Refusal {
    /// Returns the class's name, as a commit point keeps it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::Invalid => "invalid",
            Self::Unauthorized => "unauthorized",
            Self::AssuranceRefused => "cdr_assurance_refused",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not found",
            Self::NotAcceptable => "not acceptable",
            Self::QueryTimeout => "query timeout",
            Self::Conflict => "conflict",
            Self::Undocumented => "undocumented status",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A CDR call that did not reach an answer the operation states.
///
/// No variant carries a body, a URL, a subject identifier or a value.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CdrError {
    /// The `cdr` runtime setting names no base URL, so nothing reaches a
    /// CDR.
    #[error("no CDR base URL is set")]
    Unset,
    /// The base URL cannot carry an ITS-REST path.
    #[error("the CDR base URL cannot carry an ITS-REST path")]
    BaseUrl,
    /// The CDR answered with a refusal.
    #[error("the CDR refused {operation} with {status} ({class}, request {request_id})")]
    Refused {
        /// The operation.
        operation: Operation,
        /// The status the CDR answered.
        status: StatusCode,
        /// The refusal class.
        class: Refusal,
        /// The request id sent.
        request_id: RequestId,
    },
    /// The CDR answered `5xx` on every attempt.
    #[error("the CDR failed {operation} with {status} (request {request_id})")]
    Failed {
        /// The operation.
        operation: Operation,
        /// The status of the last attempt.
        status: StatusCode,
        /// The request id sent.
        request_id: RequestId,
    },
    /// No attempt completed inside the timeout.
    #[error("the CDR did not answer {operation} in time (request {request_id})")]
    Timeout {
        /// The operation.
        operation: Operation,
        /// The request id sent.
        request_id: RequestId,
    },
    /// No attempt reached the CDR, or its answer could not be read.
    #[error("the CDR could not be reached for {operation} (request {request_id})")]
    Unreachable {
        /// The operation.
        operation: Operation,
        /// The request id sent.
        request_id: RequestId,
    },
    /// No credential could be obtained for the identity the adapter acts
    /// for, so nothing was sent.
    #[error("no CDR credential could be obtained for {operation}")]
    Credentials {
        /// The operation.
        operation: Operation,
        /// What the credential source reported.
        #[source]
        source: openehr_its::rest::client::CredentialsError,
    },
    /// The CDR answered a documented success in a shape FerroTASK does not
    /// read.
    #[error(
        "the CDR answered {operation} with {status} in a shape FerroTASK does not read (request {request_id})"
    )]
    Unread {
        /// The operation.
        operation: Operation,
        /// The status the CDR answered.
        status: StatusCode,
        /// The request id sent.
        request_id: RequestId,
    },
    /// The access record of the call could not be stored, so the call was
    /// not made, or its answer is withheld (Regulation (EU) 2025/327 Annex
    /// II 3.2; `docs/architecture.md` section 11.5).
    #[error("the access record of {operation} could not be stored")]
    Unrecorded {
        /// The operation.
        operation: Operation,
        /// Why the record could not be stored, naming no value.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The request could not be built from what the caller passed: an id
    /// that is not of its form, or a query name that is not qualified.
    #[error("{operation} could not be built: {reason}")]
    Request {
        /// The operation.
        operation: Operation,
        /// What is wrong, naming no value.
        reason: &'static str,
    },
}

impl CdrError {
    /// Returns the status the CDR answered with, when it answered.
    #[must_use]
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Self::Refused { status, .. }
            | Self::Failed { status, .. }
            | Self::Unread { status, .. } => Some(*status),
            Self::Unset
            | Self::BaseUrl
            | Self::Timeout { .. }
            | Self::Unreachable { .. }
            | Self::Credentials { .. }
            | Self::Unrecorded { .. }
            | Self::Request { .. } => None,
        }
    }

    /// Returns the refusal class, for a refusal.
    #[must_use]
    pub fn class(&self) -> Option<Refusal> {
        match self {
            Self::Refused { class, .. } => Some(*class),
            _ => None,
        }
    }

    /// Returns whether the CDR refused the identity's authentication as below
    /// its assurance minimum (RFC 9470 §3).
    #[must_use]
    pub fn assurance_refused(&self) -> bool {
        self.class() == Some(Refusal::AssuranceRefused)
    }

    /// Returns the request id sent, when a request was sent.
    #[must_use]
    pub fn request_id(&self) -> Option<&RequestId> {
        match self {
            Self::Refused { request_id, .. }
            | Self::Failed { request_id, .. }
            | Self::Timeout { request_id, .. }
            | Self::Unreachable { request_id, .. }
            | Self::Unread { request_id, .. } => Some(request_id),
            Self::Unset
            | Self::BaseUrl
            | Self::Credentials { .. }
            | Self::Unrecorded { .. }
            | Self::Request { .. } => None,
        }
    }
}
