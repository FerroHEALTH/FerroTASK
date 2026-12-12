// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The RFC 9457 problem details every refusal of the REST API answers
//! with (<https://www.rfc-editor.org/rfc/rfc9457>).
//!
//! FerroTASK's problem types are defined once, in [`types`], under
//! [`BASE`] (RFC 9457 §4). A detail is a fixed sentence or the text of a
//! typed refusal of the engine, the store or a loader, which names rules,
//! states and paths and never a clinical value, an identifier or a token
//! (§5). A CDR failure is named by its upstream status, its refusal class
//! and the request id sent, never its body (`docs/architecture.md` section
//! 9.1). No specification governs the types: our own design.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use axum::response::{IntoResponse, Response};
use ferrohealth_server::problem::{Problem, ProblemType, ProblemTypes};
use ferrotask_cdr::error::CdrError;
use http::{HeaderValue, StatusCode, header};

/// The base URI of every FerroTASK problem type.
pub const BASE: &str = "https://ferrotask.eu/problems/";

/// A FerroTASK problem type, each defined once in [`types`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// `400`: the body, a header or a path parameter is not what the
    /// route reads.
    InvalidRequest,
    /// `403`: the caller's role does not permit the operation.
    Forbidden,
    /// `404`: what the request names does not exist, or the caller may not
    /// read it.
    NotFound,
    /// `409`: the operation is refused in the state of what it names.
    Refused,
    /// `409`: other content is loaded under the definition's identifier.
    IdentifierTaken,
    /// `409`: the artefact may not be deployed.
    NotDeployable,
    /// `410`: the decision record was lost in a point-in-time restore.
    LostInRestore,
    /// `412`: the row version `If-Match` names is not the current one.
    Stale,
    /// `422`: the definition breaks a definition rule.
    DefinitionRefused,
    /// `422`: the request is read, and the operation refuses what it
    /// carries.
    Unprocessable,
    /// `428`: the operation needs `If-Match`.
    PreconditionRequired,
    /// `502`: the CDR refused or failed a call the operation needs.
    CdrFailed,
    /// `503`: the store could not be read or written.
    StoreUnavailable,
}

impl Kind {
    /// Every kind, in the order the document lists them.
    pub const ALL: [Self; 12] = [
        Self::InvalidRequest,
        Self::Forbidden,
        Self::NotFound,
        Self::Refused,
        Self::IdentifierTaken,
        Self::NotDeployable,
        Self::LostInRestore,
        Self::Stale,
        Self::DefinitionRefused,
        Self::Unprocessable,
        Self::PreconditionRequired,
        Self::CdrFailed,
        Self::StoreUnavailable,
    ];

    /// The slug under [`BASE`], the title and the status.
    #[must_use]
    pub const fn definition(self) -> (&'static str, &'static str, StatusCode) {
        match self {
            Self::InvalidRequest => (
                "invalid-request",
                "The request is not what this route reads",
                StatusCode::BAD_REQUEST,
            ),
            Self::Forbidden => (
                "forbidden",
                "The caller's role does not permit the operation",
                StatusCode::FORBIDDEN,
            ),
            Self::NotFound => (
                "not-found",
                "What the request names does not exist or may not be read",
                StatusCode::NOT_FOUND,
            ),
            Self::Refused => (
                "refused",
                "The operation is refused in the current state",
                StatusCode::CONFLICT,
            ),
            Self::IdentifierTaken => (
                "identifier-taken",
                "Other content is loaded under this identifier",
                StatusCode::CONFLICT,
            ),
            Self::NotDeployable => (
                "not-deployable",
                "The artefact may not be deployed",
                StatusCode::CONFLICT,
            ),
            Self::LostInRestore => (
                "lost-in-restore",
                "The record was lost in a point-in-time restore",
                StatusCode::GONE,
            ),
            Self::Stale => (
                "stale",
                "The row version If-Match names is not the current one",
                StatusCode::PRECONDITION_FAILED,
            ),
            Self::DefinitionRefused => (
                "definition-refused",
                "The definition breaks one or more definition rules",
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            Self::Unprocessable => (
                "unprocessable",
                "The operation refuses what the request carries",
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            Self::PreconditionRequired => (
                "precondition-required",
                "The operation needs If-Match with the row version read",
                StatusCode::PRECONDITION_REQUIRED,
            ),
            Self::CdrFailed => (
                "cdr-failed",
                "The CDR refused or failed a call the operation needs",
                StatusCode::BAD_GATEWAY,
            ),
            Self::StoreUnavailable => (
                "store-unavailable",
                "The execution store could not be read or written",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        }
    }

    /// The problem type of this kind, as [`types`] defines it.
    ///
    /// # Panics
    ///
    /// Never: the registry defines every kind, which a unit test holds.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "registry() defines every Kind::ALL entry, which every_kind_is_defined_once checks"
    )]
    pub fn problem_type(self) -> &'static ProblemType {
        let (types, by_kind) = &*REGISTRY;
        by_kind
            .get(&self)
            .and_then(|slug| types.get(slug))
            .expect("every kind should be defined in the registry")
    }

    /// A problem of this kind with `detail`.
    #[must_use]
    pub fn problem(self, detail: impl Into<String>) -> Problem {
        Problem::of(self.problem_type()).with_detail(detail)
    }
}

/// The registry and the slug of each kind.
static REGISTRY: LazyLock<(ProblemTypes, BTreeMap<Kind, &str>)> = LazyLock::new(registry);

#[expect(
    clippy::expect_used,
    reason = "BASE and every definition are constants that every_kind_is_defined_once builds"
)]
fn registry() -> (ProblemTypes, BTreeMap<Kind, &'static str>) {
    let mut types = ProblemTypes::new(BASE).expect("the problem base should be a legal base");
    let mut by_kind = BTreeMap::new();
    for kind in Kind::ALL {
        let (slug, title, status) = kind.definition();
        types
            .define(slug, title, status)
            .expect("every problem type should be defined once with a legal slug");
        by_kind.insert(kind, slug);
    }
    (types, by_kind)
}

/// FerroTASK's problem types, in slug order.
#[must_use]
pub fn types() -> &'static ProblemTypes {
    &REGISTRY.0
}

/// A refusal of a REST API route, answered as its problem.
#[derive(Debug)]
pub struct ApiError(Box<Problem>);

impl ApiError {
    /// A refusal of `kind` with `detail`.
    #[must_use]
    pub fn new(kind: Kind, detail: impl Into<String>) -> Self {
        Self(Box::new(kind.problem(detail)))
    }

    /// A refusal of `kind` with `detail` and the extension member `name`.
    #[must_use]
    pub fn with(
        kind: Kind,
        detail: impl Into<String>,
        name: &str,
        value: impl serde::Serialize,
    ) -> Self {
        let problem = kind.problem(detail);
        let extended = problem.clone().with_extension(name, value);
        Self(Box::new(extended.unwrap_or(problem)))
    }

    /// The store could not be read or written; the cause is logged, never
    /// answered.
    #[must_use]
    pub fn store(error: &(dyn std::error::Error + 'static)) -> Self {
        tracing::error!(error = %error, "a REST API call could not reach the execution store");
        Self::new(
            Kind::StoreUnavailable,
            "the execution store could not be read or written",
        )
    }

    /// A CDR call failed: its upstream status, refusal class and request id.
    #[must_use]
    pub fn cdr(error: &CdrError) -> Self {
        let mut problem = Kind::CdrFailed.problem("the CDR refused or failed a call");
        if let Some(status) = error.status() {
            problem = problem
                .clone()
                .with_extension("upstream_status", status.as_u16())
                .unwrap_or(problem);
        }
        if let Some(class) = error.class() {
            problem = problem
                .clone()
                .with_extension("refusal_class", format!("{class:?}"))
                .unwrap_or(problem);
        }
        if let Some(id) = error.request_id() {
            problem = problem
                .clone()
                .with_extension("cdr_request_id", id.as_str())
                .unwrap_or(problem);
        }
        Self(Box::new(problem))
    }

    /// The problem the refusal answers with.
    #[must_use]
    pub fn problem(&self) -> &Problem {
        &self.0
    }
}

impl From<Problem> for ApiError {
    fn from(problem: Problem) -> Self {
        Self(Box::new(problem))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (*self.0).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{BASE, Kind, types};

    #[test]
    fn every_kind_is_defined_once() {
        let mut slugs = BTreeSet::new();
        for kind in Kind::ALL {
            let defined = kind.problem_type();
            let (slug, title, status) = kind.definition();
            assert_eq!(format!("{BASE}{slug}"), defined.uri());
            assert_eq!(Some(title), defined.title());
            assert_eq!(status, defined.status());
            assert!(slugs.insert(slug), "{slug} is defined twice");
        }
        assert_eq!(Kind::ALL.len(), types().iter().count());
    }
}
