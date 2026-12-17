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
use ferrotask_cdr::onward::{OnwardRefusal, refusal_in};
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
pub mod proc;

/// The `openehr_cds` binding codes of the CDS 3.0.0 draft's chapter "REST
/// binding (ITS)", "Headers, Prefer and errors".
pub mod cds;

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

    /// A CDR call failed: its upstream status, refusal class and request id,
    /// or, for a call the person's token exchange stopped, the refusal
    /// [`Self::onward`] gives.
    #[must_use]
    pub fn cdr(error: &CdrError) -> Self {
        if let Some(refusal) = refusal_in(error) {
            return Self::onward(refusal);
        }
        let mut refused = Self::new(proc::CDR, "the CDR refused or failed a call");
        refused.0.upstream = Upstream {
            status: error.status().map(|status| status.as_u16()),
            class: error.class().map(|class| format!("{class:?}")),
            request_id: error.request_id().map(|id| id.as_str().to_owned()),
        };
        refused
    }

    /// The person's token was not exchanged for the CDR (section 11.3): a
    /// token the exchange does not take is forbidden, a missing scope
    /// ceiling and a failed exchange are CDR failures, the latter with the
    /// authorization server's status.
    #[must_use]
    pub fn onward(refusal: &OnwardRefusal) -> Self {
        match refusal {
            OnwardRefusal::NoSubjectToken | OnwardRefusal::ForeignIssuer => Self::new(
                proc::FORBIDDEN,
                "the access token cannot be exchanged for the CDR",
            ),
            OnwardRefusal::NoCeiling => Self::new(
                proc::CDR,
                "the cdr runtime setting names no scope ceiling for the token exchange",
            ),
            _ => {
                let refused = Self::new(
                    proc::CDR,
                    "the CDR's authorization server refused the exchange",
                );
                match refusal.status() {
                    Some(status) => refused.upstream_status(status),
                    None => refused,
                }
            }
        }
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

    use ferrotask_cdr::error::CdrError;
    use ferrotask_cdr::onward::OnwardRefusal;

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

    #[test]
    fn a_token_the_exchange_does_not_take_is_forbidden() {
        for refusal in [OnwardRefusal::NoSubjectToken, OnwardRefusal::ForeignIssuer] {
            let refused = ApiError::onward(&refusal);
            assert_eq!(http::StatusCode::FORBIDDEN, refused.status(), "{refusal:?}");
            assert_eq!("P-FORBIDDEN", refused.codes()[0].code());
            assert_eq!(http::StatusCode::FORBIDDEN, refused.in_cds().status());
        }
    }

    #[test]
    fn no_scope_ceiling_is_a_cdr_failure() {
        let refused = ApiError::onward(&OnwardRefusal::NoCeiling);
        assert_eq!(http::StatusCode::BAD_GATEWAY, refused.status());
        assert_eq!("P-CDR", refused.codes()[0].code());
        assert!(
            refused.message().contains("scope ceiling"),
            "{}",
            refused.message()
        );
    }

    #[test]
    fn a_cdr_failure_with_no_exchange_refusal_keeps_its_own_answer() {
        let refused = ApiError::cdr(&CdrError::Unset);
        assert_eq!(http::StatusCode::BAD_GATEWAY, refused.status());
        assert_eq!("the CDR refused or failed a call", refused.message());
    }
}
