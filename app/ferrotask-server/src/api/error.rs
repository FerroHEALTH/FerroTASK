// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The RFC 9457 problem details every refusal of the REST API answers with
//! (<https://www.rfc-editor.org/rfc/rfc9457>), written through
//! `ferrohealth_server::problem` as FerroEHR writes its own.
//!
//! The PROC 2.0.0 and CDS 3.0.0 drafts' chapters "REST binding (ITS)" fix
//! the body (rule R15 and the CDS chapter's codes). Its `type` is one of
//! FerroTASK's problem types under [`BASE`], chosen by the status the
//! refusal answers with (RFC 9457 §4). The extension member `codes` names
//! each code of the `openehr_proc` or `openehr_cds` terminology the refusal
//! carries, `violations` each rule and JSON pointer it breaks, and a CDR
//! failure adds `upstream_status`, `refusal_class` and `cdr_request_id`,
//! never the CDR's body (`docs/architecture.md` section 9.1). A detail names
//! rules, states and paths and never a clinical value, an identifier or a
//! token (§5).

use std::borrow::Cow;
use std::sync::LazyLock;

use axum::response::{IntoResponse, Response};
use ferrohealth_server::problem::{Problem, ProblemError, ProblemType, ProblemTypes};
use ferrotask_cdr::error::CdrError;
use http::{HeaderValue, StatusCode, header};
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::Serialize;

/// The terminology a refusal code belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminology {
    /// `openehr_proc`, the PROC 2.0.0 draft's binding codes and definition
    /// rules.
    Proc,
    /// `openehr_cds`, the CDS 3.0.0 draft's codes.
    Cds,
}

impl Terminology {
    /// The terminology's id.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Proc => "openehr_proc",
            Self::Cds => "openehr_cds",
        }
    }
}

/// One refusal code: its terminology, its code string and the status it
/// answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    terminology: Terminology,
    string: Cow<'static, str>,
    status: StatusCode,
}

impl Code {
    /// A code of `terminology`.
    #[must_use]
    pub const fn of(terminology: Terminology, code: &'static str, status: StatusCode) -> Self {
        Self {
            terminology,
            string: Cow::Borrowed(code),
            status,
        }
    }

    /// The definition rule `rule` of the PROC draft's Conformance chapter,
    /// answered `422`.
    #[must_use]
    pub fn rule(rule: impl Into<String>) -> Self {
        Self::check(Terminology::Proc, rule)
    }

    /// The load check `code` of `terminology`, a definition rule of the PROC
    /// draft or an `L-` code of the CDS draft, answered `422`.
    #[must_use]
    pub fn check(terminology: Terminology, code: impl Into<String>) -> Self {
        Self {
            terminology,
            string: Cow::Owned(code.into()),
            status: StatusCode::UNPROCESSABLE_ENTITY,
        }
    }

    /// The code string.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.string
    }

    /// The terminology.
    #[must_use]
    pub const fn terminology(&self) -> Terminology {
        self.terminology
    }

    /// The status the code answers with.
    #[must_use]
    pub const fn status(&self) -> StatusCode {
        self.status
    }

    /// The code as a `DV_CODED_TEXT`, its `value` the code (CDS draft,
    /// "Reason codes"), as a `VALIDATION_REPORT` carries it.
    #[must_use]
    pub fn coded(&self) -> DvCodedText {
        DvCodedText {
            value: self.string.to_string(),
            hyperlink: None,
            formatting: None,
            mappings: None,
            language: None,
            encoding: None,
            defining_code: CodePhrase {
                terminology_id: TerminologyId {
                    value: self.terminology.id().to_owned(),
                },
                code_string: self.string.to_string(),
                preferred_term: None,
            },
        }
    }
}

/// The `openehr_proc` codes of the PROC 2.0.0 draft's chapter "REST
/// binding (ITS)", "Errors and refusal codes".
pub mod proc {
    use super::{Code, Terminology};
    use http::StatusCode;

    const fn proc(code: &'static str, status: StatusCode) -> Code {
        Code::of(Terminology::Proc, code, status)
    }

    /// The body, a header or a path parameter is not what the route reads.
    pub const REQUEST: Code = proc("P-REQUEST", StatusCode::BAD_REQUEST);
    /// The request changes a record and carries no `If-Match`.
    pub const IF_MATCH: Code = proc("P-IF-MATCH", StatusCode::BAD_REQUEST);
    /// The request carries no valid access token.
    pub const UNAUTHENTICATED: Code = proc("P-UNAUTHENTICATED", StatusCode::UNAUTHORIZED);
    /// The access token does not permit the request.
    pub const FORBIDDEN: Code = proc("P-FORBIDDEN", StatusCode::FORBIDDEN);
    /// The record does not exist or the caller may not read it.
    pub const NOT_FOUND: Code = proc("P-NOT-FOUND", StatusCode::NOT_FOUND);
    /// The entity tag `If-Match` names is not the current one.
    pub const STALE: Code = proc("P-STALE", StatusCode::PRECONDITION_FAILED);
    /// Other content is loaded under the definition's identifier.
    pub const IDENTIFIER: Code = proc("P-IDENTIFIER", StatusCode::CONFLICT);
    /// The definition is not loaded, or not in a state the operation
    /// admits.
    pub const DEFINITION: Code = proc("P-DEFINITION", StatusCode::CONFLICT);
    /// The definition may not be deployed.
    pub const NOT_DEPLOYABLE: Code = proc("P-NOT-DEPLOYABLE", StatusCode::CONFLICT);
    /// A published definition carries no approval of its digest (PROC
    /// 2.0.0 draft, "Approval and publication").
    pub const NOT_APPROVED: Code = proc("P-NOT-APPROVED", StatusCode::CONFLICT);
    /// The move is not in the table for the record's current state.
    pub const STATE: Code = proc("P-STATE", StatusCode::CONFLICT);
    /// A parameter is missing, unknown or ill-typed.
    pub const PARAMETER: Code = proc("P-PARAMETER", StatusCode::UNPROCESSABLE_ENTITY);
    /// The time zone is not an IANA zone name.
    pub const ZONE: Code = proc("P-ZONE", StatusCode::UNPROCESSABLE_ENTITY);
    /// A subject does not match `subject_kind`, or its EHR cannot be
    /// resolved.
    pub const SUBJECT: Code = proc("P-SUBJECT", StatusCode::UNPROCESSABLE_ENTITY);
    /// A composition or entries the task does not take.
    pub const COMMIT: Code = proc("P-COMMIT", StatusCode::UNPROCESSABLE_ENTITY);
    /// The automation policy refuses an approval's confirmation, a grant
    /// or a load check (`docs/architecture.md` section 10.2).
    pub const POLICY: Code = proc("P-POLICY", StatusCode::UNPROCESSABLE_ENTITY);
    /// Entries break `Inv_entries_per_patient`.
    pub const ENTRIES: Code = proc("P-ENTRIES", StatusCode::UNPROCESSABLE_ENTITY);
    /// No open dispatch has the callback's correlation id, or the caller is
    /// not its target.
    pub const CORRELATION: Code = proc("P-CORRELATION", StatusCode::NOT_FOUND);
    /// A performer cancels a required task.
    pub const REQUIRED: Code = proc("P-REQUIRED", StatusCode::CONFLICT);
    /// The task has an owner, or the caller does not own it.
    pub const OWNER: Code = proc("P-OWNER", StatusCode::CONFLICT);
    /// The proposal is not `pending`.
    pub const NOT_PENDING: Code = proc("P-NOT-PENDING", StatusCode::CONFLICT);
    /// The hold is not `open`.
    pub const NOT_OPEN: Code = proc("P-NOT-OPEN", StatusCode::CONFLICT);
    /// A discretionary item's `max_additions` is reached.
    pub const MAX: Code = proc("P-MAX", StatusCode::CONFLICT);
    /// The task is not `cancelled`, `abandoned` or `failed`, or its group is
    /// terminal.
    pub const RETRY: Code = proc("P-RETRY", StatusCode::CONFLICT);
    /// A replacement's definition is of another concept.
    pub const CONCEPT: Code = proc("P-CONCEPT", StatusCode::CONFLICT);
    /// The caller may not cause the move.
    pub const CAUSE: Code = proc("P-CAUSE", StatusCode::FORBIDDEN);
    /// The caller may not decide the proposal or acknowledge the hold.
    pub const DECIDER: Code = proc("P-DECIDER", StatusCode::FORBIDDEN);
    /// The notification is not admitted by its event's `from`.
    pub const FROM: Code = proc("P-FROM", StatusCode::FORBIDDEN);
    /// The caller lacks the right to correct records.
    pub const RIGHT: Code = proc("P-RIGHT", StatusCode::FORBIDDEN);
    /// The party does not match the task's `PERFORMER_SPEC`.
    pub const PERFORMER: Code = proc("P-PERFORMER", StatusCode::UNPROCESSABLE_ENTITY);
    /// A bulk member is not a coordination task.
    pub const COORDINATION: Code = proc("P-COORDINATION", StatusCode::UNPROCESSABLE_ENTITY);
    /// The discretionary item is not offered.
    pub const OFFERED: Code = proc("P-OFFERED", StatusCode::UNPROCESSABLE_ENTITY);
    /// The operation failed in the service.
    pub const FAILED: Code = proc("P-FAILED", StatusCode::INTERNAL_SERVER_ERROR);
    /// The CDR refused or failed a call the operation needs.
    pub const CDR: Code = proc("P-CDR", StatusCode::BAD_GATEWAY);
    /// The service could not read or write its store, or could not check
    /// the access token.
    pub const UNAVAILABLE: Code = proc("P-UNAVAILABLE", StatusCode::SERVICE_UNAVAILABLE);
    /// Every code of the terminology the binding answers with, in the
    /// draft's table order.
    pub const ALL: [Code; 36] = [
        REQUEST,
        IF_MATCH,
        UNAUTHENTICATED,
        FORBIDDEN,
        NOT_FOUND,
        STALE,
        IDENTIFIER,
        DEFINITION,
        NOT_DEPLOYABLE,
        STATE,
        PARAMETER,
        ZONE,
        SUBJECT,
        COMMIT,
        POLICY,
        ENTRIES,
        CORRELATION,
        REQUIRED,
        OWNER,
        NOT_PENDING,
        NOT_OPEN,
        MAX,
        RETRY,
        CONCEPT,
        CAUSE,
        DECIDER,
        FROM,
        RIGHT,
        PERFORMER,
        COORDINATION,
        OFFERED,
        FAILED,
        CDR,
        UNAVAILABLE,
        Code::of(Terminology::Proc, "D1", StatusCode::UNPROCESSABLE_ENTITY),
        Code::of(Terminology::Proc, "D8", StatusCode::UNPROCESSABLE_ENTITY),
    ];
}

/// The `openehr_cds` binding codes of the CDS 3.0.0 draft's chapter "REST
/// binding (ITS)", "Headers, Prefer and errors".
pub mod cds {
    use super::{Code, Terminology};
    use http::StatusCode;

    const fn cds(code: &'static str, status: StatusCode) -> Code {
        Code::of(Terminology::Cds, code, status)
    }

    /// The body, a header or a path parameter is not what the route reads.
    pub const REQUEST: Code = cds("B-REQUEST", StatusCode::BAD_REQUEST);
    /// The request changes a record and carries no `If-Match`.
    pub const IF_MATCH: Code = cds("B-IF-MATCH", StatusCode::BAD_REQUEST);
    /// The request carries no valid access token.
    pub const UNAUTHENTICATED: Code = cds("B-UNAUTHENTICATED", StatusCode::UNAUTHORIZED);
    /// The access token does not permit the request.
    pub const FORBIDDEN: Code = cds("B-FORBIDDEN", StatusCode::FORBIDDEN);
    /// The record does not exist or the caller may not read it.
    pub const NOT_FOUND: Code = cds("B-NOT-FOUND", StatusCode::NOT_FOUND);
    /// Other content is loaded under the module's identifier.
    pub const IDENTIFIER: Code = cds("B-IDENTIFIER", StatusCode::CONFLICT);
    /// The record's state refuses the change.
    pub const STATE: Code = cds("B-STATE", StatusCode::CONFLICT);
    /// The module may not be deployed: it has no approval in force, or a
    /// halt holds it (the FerroHEALTH governance profile, "Routes and
    /// codes").
    pub const NOT_DEPLOYABLE: Code = cds("B-NOT-DEPLOYABLE", StatusCode::CONFLICT);
    /// The decision record was lost in a point-in-time restore.
    pub const LOST_IN_RESTORE: Code = cds("B-LOST-IN-RESTORE", StatusCode::GONE);
    /// The entity tag `If-Match` names is not the current one.
    pub const STALE: Code = cds("B-STALE", StatusCode::PRECONDITION_FAILED);
    /// Feedback names a card the result did not emit.
    pub const CARD: Code = cds("B-CARD", StatusCode::UNPROCESSABLE_ENTITY);
    /// The CDR refused or failed a call the operation needs.
    pub const CDR: Code = cds("B-CDR", StatusCode::BAD_GATEWAY);
    /// The engine could not read or write its store, or could not check
    /// the access token.
    pub const UNAVAILABLE: Code = cds("B-UNAVAILABLE", StatusCode::SERVICE_UNAVAILABLE);
}

/// The base URI of every FerroTASK problem type.
pub const BASE: &str = "https://ferrotask.eu/problems/";

/// A FerroTASK problem type, one per status a refusal answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `400`: the request is not what the route reads.
    InvalidRequest,
    /// `401`: the request carries no valid access token.
    Unauthenticated,
    /// `403`: the caller may not perform the operation.
    Forbidden,
    /// `404`: the record does not exist or may not be read.
    NotFound,
    /// `409`: the operation is refused in the record's current state.
    Conflict,
    /// `410`: the record was lost in a point-in-time restore.
    LostInRestore,
    /// `412`: the entity tag `If-Match` names is not the current one.
    VersionConflict,
    /// `422`: the request is read, and the operation refuses what it
    /// carries.
    Unprocessable,
    /// `500`: the operation failed in the service.
    Failed,
    /// `502`: the CDR refused or failed a call the operation needs.
    CdrFailed,
    /// `503`: the service cannot answer now.
    Unavailable,
}

impl Kind {
    /// Every kind, in status order.
    pub const ALL: [Self; 11] = [
        Self::InvalidRequest,
        Self::Unauthenticated,
        Self::Forbidden,
        Self::NotFound,
        Self::Conflict,
        Self::LostInRestore,
        Self::VersionConflict,
        Self::Unprocessable,
        Self::Failed,
        Self::CdrFailed,
        Self::Unavailable,
    ];

    /// The kind a refusal of `status` takes, if FerroTASK defines one.
    #[must_use]
    pub fn of(status: StatusCode) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.status() == status)
    }

    /// The slug the type URI ends in under [`BASE`].
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid-request",
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not-found",
            Self::Conflict => "conflict",
            Self::LostInRestore => "lost-in-restore",
            Self::VersionConflict => "version-conflict",
            Self::Unprocessable => "unprocessable",
            Self::Failed => "failed",
            Self::CdrFailed => "cdr-failed",
            Self::Unavailable => "unavailable",
        }
    }

    /// The type's title, the same for every occurrence (RFC 9457 §3.1.3).
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::InvalidRequest => "The request is not what this route reads",
            Self::Unauthenticated => "The request needs a valid access token",
            Self::Forbidden => "The caller may not perform this operation",
            Self::NotFound => "The record does not exist or may not be read",
            Self::Conflict => "The operation is refused in the record's current state",
            Self::LostInRestore => "The record was lost in a point-in-time restore",
            Self::VersionConflict => "The entity tag If-Match names is not the current one",
            Self::Unprocessable => "The operation refuses what the request carries",
            Self::Failed => "The operation failed in the service",
            Self::CdrFailed => "The CDR refused or failed a call the operation needs",
            Self::Unavailable => "The service cannot answer now",
        }
    }

    /// The status the type answers with.
    #[must_use]
    pub const fn status(self) -> StatusCode {
        match self {
            Self::InvalidRequest => StatusCode::BAD_REQUEST,
            Self::Unauthenticated => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict => StatusCode::CONFLICT,
            Self::LostInRestore => StatusCode::GONE,
            Self::VersionConflict => StatusCode::PRECONDITION_FAILED,
            Self::Unprocessable => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Failed => StatusCode::INTERNAL_SERVER_ERROR,
            Self::CdrFailed => StatusCode::BAD_GATEWAY,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}

/// The registry of every [`Kind`], built once.
static TYPES: LazyLock<Result<ProblemTypes, ProblemError>> = LazyLock::new(|| {
    let mut types = ProblemTypes::new(BASE)?;
    for kind in Kind::ALL {
        types.define(kind.slug(), kind.title(), kind.status())?;
    }
    Ok(types)
});

/// FerroTASK's problem types.
///
/// # Errors
///
/// The [`ProblemError`] a definition met, which the tests rule out.
pub fn registry() -> Result<&'static ProblemTypes, &'static ProblemError> {
    TYPES.as_ref()
}

/// The problem type of a refusal of `status`: its [`Kind`]'s, or
/// `about:blank` of the status when no kind or no registry has it.
fn problem_type(status: StatusCode) -> ProblemType {
    let registered = Kind::of(status).and_then(|kind| match &*TYPES {
        Ok(types) => types.get(kind.slug()).cloned(),
        Err(error) => {
            tracing::error!(%error, "the problem type registry did not build");
            None
        }
    });
    registered.unwrap_or_else(|| ProblemType::about_blank(status))
}

/// One code of the extension member `codes`: its terminology and its code
/// string.
#[derive(Debug, Serialize)]
struct Coded<'a> {
    terminology: &'static str,
    code: &'a str,
}

/// What a failed CDR call names: its upstream status, its refusal class and
/// the request id sent.
#[derive(Debug, Default)]
struct Upstream {
    status: Option<u16>,
    class: Option<String>,
    request_id: Option<String>,
}

/// A refusal of a REST API route, answered as RFC 9457 problem details.
#[derive(Debug)]
pub struct ApiError(Box<Refusal>);

/// What a refusal answers with.
#[derive(Debug)]
struct Refusal {
    status: StatusCode,
    message: String,
    codes: Vec<Code>,
    violations: Vec<String>,
    upstream: Upstream,
    restore_point: Option<jiff::Timestamp>,
    tag: Option<HeaderValue>,
}

impl ApiError {
    fn of(refusal: Refusal) -> Self {
        Self(Box::new(refusal))
    }

    /// A refusal with `code` and `message`.
    #[must_use]
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self::of(Refusal {
            status: code.status(),
            message: message.into(),
            codes: vec![code],
            violations: Vec::new(),
            upstream: Upstream::default(),
            restore_point: None,
            tag: None,
        })
    }

    /// The refusal of an artefact by the load checks of `terminology` it
    /// fails, as [`ApiError::coded`] with every check in that terminology.
    #[must_use]
    pub fn checks(
        terminology: Terminology,
        message: impl Into<String>,
        broken: Vec<(String, String)>,
    ) -> Self {
        Self::coded(
            message,
            broken
                .into_iter()
                .map(|(check, line)| (Code::check(terminology, check), line))
                .collect(),
        )
    }

    /// The refusal of an artefact: every check it fails, coded once, and one
    /// `violations` line per failure, which names the check and the JSON
    /// pointer.
    #[must_use]
    pub fn coded(message: impl Into<String>, broken: Vec<(Code, String)>) -> Self {
        let mut codes: Vec<Code> = Vec::new();
        let mut violations = Vec::with_capacity(broken.len());
        for (code, line) in broken {
            violations.push(line);
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        Self::of(Refusal {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: message.into(),
            codes,
            violations,
            upstream: Upstream::default(),
            restore_point: None,
            tag: None,
        })
    }

    /// The refusal with `line` added to its `violations`.
    #[must_use]
    pub fn detail(mut self, line: impl Into<String>) -> Self {
        self.0.violations.push(line.into());
        self
    }

    /// The refusal naming `status` as the upstream status of the call that
    /// failed, its extension member `upstream_status`.
    #[must_use]
    pub fn upstream_status(mut self, status: StatusCode) -> Self {
        self.0.upstream.status = Some(status.as_u16());
        self
    }

    /// The refusal of a record lost in a point-in-time restore, naming the
    /// restore point as its extension member `restore_point`.
    #[must_use]
    pub fn restore_point(mut self, at: jiff::Timestamp) -> Self {
        self.0.restore_point = Some(at);
        self
    }

    /// The refusal answered with `tag` as its `ETag`, as a `412` names the
    /// current entity tag (ITS-REST Overview, "If-Match and accidental
    /// overwrites").
    #[must_use]
    pub fn tagged(mut self, tag: Option<HeaderValue>) -> Self {
        self.0.tag = tag;
        self
    }

    /// The store could not be read or written; the cause is logged, never
    /// answered.
    #[must_use]
    pub fn store(error: &(dyn std::error::Error + 'static)) -> Self {
        tracing::error!(error = %error, "a REST API call could not reach the execution store");
        Self::new(
            proc::UNAVAILABLE,
            "the execution store could not be read or written",
        )
    }

    /// A CDR call failed: its upstream status, refusal class and request id.
    #[must_use]
    pub fn cdr(error: &CdrError) -> Self {
        let mut refused = Self::new(proc::CDR, "the CDR refused or failed a call");
        refused.0.upstream = Upstream {
            status: error.status().map(|status| status.as_u16()),
            class: error.class().map(|class| format!("{class:?}")),
            request_id: error.request_id().map(|id| id.as_str().to_owned()),
        };
        refused
    }

    /// The refusal on a route of the CDS binding: each binding code of the
    /// PROC terminology as its `openehr_cds` counterpart, the rest kept.
    #[must_use]
    pub fn in_cds(mut self) -> Self {
        for code in &mut self.0.codes {
            let counterpart = [
                (proc::REQUEST, cds::REQUEST),
                (proc::IF_MATCH, cds::IF_MATCH),
                (proc::UNAUTHENTICATED, cds::UNAUTHENTICATED),
                (proc::FORBIDDEN, cds::FORBIDDEN),
                (proc::NOT_FOUND, cds::NOT_FOUND),
                (proc::STALE, cds::STALE),
                (proc::IDENTIFIER, cds::IDENTIFIER),
                (proc::STATE, cds::STATE),
                (proc::NOT_DEPLOYABLE, cds::NOT_DEPLOYABLE),
                (proc::CDR, cds::CDR),
                (proc::UNAVAILABLE, cds::UNAVAILABLE),
            ]
            .into_iter()
            .find(|(from, _)| from == &*code)
            .map(|(_, to)| to);
            if let Some(to) = counterpart {
                *code = to;
            }
        }
        self
    }

    /// The status the refusal answers with.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.0.status
    }

    /// The codes the refusal carries.
    #[must_use]
    pub fn codes(&self) -> &[Code] {
        &self.0.codes
    }

    /// The refusal's message, the problem's `detail`.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// The refusal as problem details.
    #[must_use]
    pub fn problem(&self) -> Problem {
        let codes: Vec<Coded<'_>> = self
            .0
            .codes
            .iter()
            .map(|code| Coded {
                terminology: code.terminology().id(),
                code: code.code(),
            })
            .collect();
        let mut problem = Problem::of(&problem_type(self.0.status)).with_detail(&self.0.message);
        problem = extend(problem, "codes", &codes);
        if !self.0.violations.is_empty() {
            problem = extend(problem, "violations", &self.0.violations);
        }
        if let Some(status) = self.0.upstream.status {
            problem = extend(problem, "upstream_status", status);
        }
        if let Some(class) = &self.0.upstream.class {
            problem = extend(problem, "refusal_class", class);
        }
        if let Some(id) = &self.0.upstream.request_id {
            problem = extend(problem, "cdr_request_id", id);
        }
        if let Some(at) = self.0.restore_point {
            problem = extend(problem, "restore_point", at.to_string());
        }
        problem
    }
}

/// `problem` with the extension member `name`, or unchanged and logged when
/// the member does not serialise, which the tests rule out for every member
/// this module writes.
fn extend(problem: Problem, name: &str, value: impl Serialize) -> Problem {
    match problem.clone().with_extension(name, value) {
        Ok(extended) => extended,
        Err(error) => {
            tracing::error!(%error, member = name, "a problem member was dropped");
            problem
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = self.problem().into_response();
        let headers = response.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Some(tag) = self.0.tag {
            headers.insert(header::ETAG, tag);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "the problem is read as JSON, the wire seam it is answered at"
    )]

    use axum::response::IntoResponse;
    use serde_json::{Value, json};

    use super::{ApiError, BASE, Kind, Terminology, cds, proc, registry};

    async fn body(error: ApiError) -> (http::StatusCode, http::HeaderMap, Value) {
        let response = error.into_response();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, headers, serde_json::from_slice(&bytes).unwrap())
    }

    #[test]
    fn every_kind_is_registered_once_under_the_base() {
        let types = registry().unwrap();
        for kind in Kind::ALL {
            let defined = types.get(kind.slug()).unwrap();
            assert_eq!(format!("{BASE}{}", kind.slug()), defined.uri());
            assert_eq!(Some(kind.title()), defined.title());
            assert_eq!(kind.status(), defined.status());
            assert_eq!(Some(kind), Kind::of(kind.status()));
        }
        assert_eq!(Kind::ALL.len(), types.iter().count());
    }

    #[test]
    fn every_code_answers_a_status_with_a_kind() {
        for code in proc::ALL.iter().chain(&[
            cds::REQUEST,
            cds::IF_MATCH,
            cds::UNAUTHENTICATED,
            cds::FORBIDDEN,
            cds::NOT_FOUND,
            cds::IDENTIFIER,
            cds::STATE,
            cds::NOT_DEPLOYABLE,
            cds::LOST_IN_RESTORE,
            cds::STALE,
            cds::CDR,
            cds::UNAVAILABLE,
        ]) {
            assert!(Kind::of(code.status()).is_some(), "{}", code.code());
        }
    }

    #[tokio::test]
    async fn a_refusal_is_a_problem_carrying_its_coded_errors() {
        let (status, headers, body) =
            body(ApiError::new(proc::STATE, "no such move").detail("P-STATE /transition")).await;
        assert_eq!(http::StatusCode::CONFLICT, status);
        assert_eq!("application/problem+json", headers["content-type"]);
        assert_eq!("no-store", headers["cache-control"]);
        assert_eq!(
            json!({
                "type": format!("{BASE}conflict"),
                "title": "The operation is refused in the record's current state",
                "status": 409,
                "detail": "no such move",
                "codes": [{"terminology": "openehr_proc", "code": "P-STATE"}],
                "violations": ["P-STATE /transition"],
            }),
            body
        );
    }

    #[tokio::test]
    async fn a_refused_definition_names_each_rule_once_and_each_pointer() {
        let (status, _, body) = body(ApiError::checks(
            Terminology::Proc,
            "refused",
            vec![
                ("D4".to_owned(), "D4 /plans/0".to_owned()),
                ("D4".to_owned(), "D4 /plans/1".to_owned()),
                ("D2".to_owned(), "D2".to_owned()),
            ],
        ))
        .await;
        assert_eq!(http::StatusCode::UNPROCESSABLE_ENTITY, status);
        assert_eq!(format!("{BASE}unprocessable"), body["type"]);
        assert_eq!(
            json!(["D4 /plans/0", "D4 /plans/1", "D2"]),
            body["violations"]
        );
        assert_eq!(
            json!([
                {"terminology": "openehr_proc", "code": "D4"},
                {"terminology": "openehr_proc", "code": "D2"}
            ]),
            body["codes"]
        );
    }

    #[tokio::test]
    async fn a_refusal_with_no_violation_carries_none() {
        let (_, _, body) = body(ApiError::new(proc::NOT_FOUND, "no such record")).await;
        assert!(body.get("violations").is_none(), "{body}");
        assert_eq!(format!("{BASE}not-found"), body["type"]);
    }

    #[tokio::test]
    async fn a_stale_refusal_names_the_current_tag() {
        let tag = http::HeaderValue::from_static("\"a::2\"");
        let (status, headers, body) =
            body(ApiError::new(proc::STALE, "the record changed").tagged(Some(tag.clone()))).await;
        assert_eq!(http::StatusCode::PRECONDITION_FAILED, status);
        assert_eq!(tag, headers["etag"]);
        assert_eq!(format!("{BASE}version-conflict"), body["type"]);
    }

    #[tokio::test]
    async fn an_upstream_status_and_a_restore_point_are_typed_members() {
        let (_, _, failed) = body(
            ApiError::new(proc::CDR, "the exchange was refused")
                .upstream_status(http::StatusCode::BAD_REQUEST),
        )
        .await;
        assert_eq!(format!("{BASE}cdr-failed"), failed["type"]);
        assert_eq!(json!(400), failed["upstream_status"]);
        let at: jiff::Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
        let (status, _, lost) =
            body(ApiError::new(cds::LOST_IN_RESTORE, "lost").restore_point(at)).await;
        assert_eq!(http::StatusCode::GONE, status);
        assert_eq!(format!("{BASE}lost-in-restore"), lost["type"]);
        assert_eq!(json!("2026-12-01T10:00:00Z"), lost["restore_point"]);
    }

    #[tokio::test]
    async fn a_refusal_on_a_cds_route_takes_the_cds_codes() {
        let refused = ApiError::new(proc::NOT_FOUND, "no such record").in_cds();
        assert_eq!("B-NOT-FOUND", refused.codes()[0].code());
        assert_eq!(http::StatusCode::NOT_FOUND, refused.status());
        let (_, _, body) = body(refused).await;
        assert_eq!(
            json!([{"terminology": "openehr_cds", "code": "B-NOT-FOUND"}]),
            body["codes"]
        );
        let kept = ApiError::checks(
            Terminology::Proc,
            "refused",
            vec![("D4".to_owned(), "D4".to_owned())],
        )
        .in_cds();
        assert_eq!("D4", kept.codes()[0].code());
    }
}
