// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The error body every refusal of the REST API answers with, ITS-REST's.
//!
//! The PROC 2.0.0 and CDS 3.0.0 drafts' chapters "REST binding (ITS)" fix
//! it (rule R15 and the CDS chapter's codes). The body carries `message`
//! and `validationErrors`, the members the `OpenAPI` `Error` schema requires, and `errors`, each a `DV_CODED_TEXT`
//! whose `defining_code` names a code of the `openehr_proc` or
//! `openehr_cds` terminology, as ITS-REST Overview, "HTTP status codes",
//! shows. A message names rules, states and paths and never a clinical
//! value, an identifier or a token. A CDR failure is named by its upstream
//! status, its refusal class and the request id sent, never its body
//! (`docs/architecture.md` section 9.1).

use std::borrow::Cow;

use axum::response::{IntoResponse, Response};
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

    /// The code as the `DV_CODED_TEXT` an `errors` member carries, its
    /// `value` the code (CDS draft, "Reason codes").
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
    /// The decision record was lost in a point-in-time restore.
    pub const LOST_IN_RESTORE: Code = cds("B-LOST-IN-RESTORE", StatusCode::GONE);
    /// The entity tag `If-Match` names is not the current one.
    pub const STALE: Code = cds("B-STALE", StatusCode::PRECONDITION_FAILED);
    /// The CDR refused or failed a call the operation needs.
    pub const CDR: Code = cds("B-CDR", StatusCode::BAD_GATEWAY);
    /// The engine could not read or write its store, or could not check
    /// the access token.
    pub const UNAVAILABLE: Code = cds("B-UNAVAILABLE", StatusCode::SERVICE_UNAVAILABLE);
}

/// The error body of ITS-REST Overview, "HTTP status codes".
#[derive(Debug, Serialize)]
struct Body<'a> {
    message: &'a str,
    #[serde(rename = "validationErrors")]
    validation_errors: &'a [String],
    errors: Vec<DvCodedText>,
}

/// A refusal of a REST API route, answered with the ITS-REST error body.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
    codes: Vec<Code>,
    validation: Vec<String>,
    tag: Option<HeaderValue>,
}

impl ApiError {
    /// A refusal with `code` and `message`.
    #[must_use]
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            status: code.status(),
            message: message.into(),
            codes: vec![code],
            validation: Vec::new(),
            tag: None,
        }
    }

    /// The refusal of a definition: every rule it breaks, coded once, and
    /// one `validationErrors` line per failure, which names the rule and
    /// the JSON pointer.
    #[must_use]
    pub fn rules(message: impl Into<String>, broken: Vec<(String, String)>) -> Self {
        Self::checks(Terminology::Proc, message, broken)
    }

    /// The refusal of an artefact by the load checks of `terminology` it
    /// fails, as [`ApiError::rules`] for a definition.
    #[must_use]
    pub fn checks(
        terminology: Terminology,
        message: impl Into<String>,
        broken: Vec<(String, String)>,
    ) -> Self {
        let mut codes: Vec<Code> = Vec::new();
        let mut validation = Vec::with_capacity(broken.len());
        for (rule, line) in broken {
            validation.push(line);
            let code = Code::check(terminology, rule);
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: message.into(),
            codes,
            validation,
            tag: None,
        }
    }

    /// The refusal with `line` added to its `validationErrors`.
    #[must_use]
    pub fn detail(mut self, line: impl Into<String>) -> Self {
        self.validation.push(line.into());
        self
    }

    /// The refusal answered with `tag` as its `ETag`, as a `412` names the
    /// current entity tag (ITS-REST Overview, "If-Match and accidental
    /// overwrites").
    #[must_use]
    pub fn tagged(mut self, tag: Option<HeaderValue>) -> Self {
        self.tag = tag;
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
        if let Some(status) = error.status() {
            refused = refused.detail(format!("upstream_status {}", status.as_u16()));
        }
        if let Some(class) = error.class() {
            refused = refused.detail(format!("refusal_class {class:?}"));
        }
        if let Some(id) = error.request_id() {
            refused = refused.detail(format!("cdr_request_id {}", id.as_str()));
        }
        refused
    }

    /// The refusal on a route of the CDS binding: each binding code of the
    /// PROC terminology as its `openehr_cds` counterpart, the rest kept.
    #[must_use]
    pub fn in_cds(mut self) -> Self {
        for code in &mut self.codes {
            let counterpart = [
                (proc::REQUEST, cds::REQUEST),
                (proc::IF_MATCH, cds::IF_MATCH),
                (proc::UNAUTHENTICATED, cds::UNAUTHENTICATED),
                (proc::FORBIDDEN, cds::FORBIDDEN),
                (proc::NOT_FOUND, cds::NOT_FOUND),
                (proc::STALE, cds::STALE),
                (proc::IDENTIFIER, cds::IDENTIFIER),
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
    pub const fn status(&self) -> StatusCode {
        self.status
    }

    /// The codes the refusal carries.
    #[must_use]
    pub fn codes(&self) -> &[Code] {
        &self.codes
    }

    /// The refusal's message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Body {
            message: &self.message,
            validation_errors: &self.validation,
            errors: self.codes.iter().map(Code::coded).collect(),
        };
        let mut response = (self.status, axum::Json(body)).into_response();
        let headers = response.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Some(tag) = self.tag {
            headers.insert(header::ETAG, tag);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "the error body is read as JSON, the wire seam it is answered at"
    )]

    use axum::response::IntoResponse;
    use serde_json::{Value, json};

    use super::{ApiError, proc};

    async fn body(error: ApiError) -> (http::StatusCode, Value) {
        let response = error.into_response();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn a_refusal_carries_the_schema_members_and_its_coded_errors() {
        let (status, body) =
            body(ApiError::new(proc::STATE, "no such move").detail("P-STATE /transition")).await;
        assert_eq!(http::StatusCode::CONFLICT, status);
        assert_eq!("no such move", body["message"]);
        assert_eq!(json!(["P-STATE /transition"]), body["validationErrors"]);
        let error = &body["errors"][0];
        assert_eq!("DV_CODED_TEXT", error["_type"]);
        assert_eq!("P-STATE", error["value"]);
        assert_eq!(
            "openehr_proc",
            error["defining_code"]["terminology_id"]["value"]
        );
        assert_eq!("P-STATE", error["defining_code"]["code_string"]);
    }

    #[tokio::test]
    async fn a_refused_definition_names_each_rule_once_and_each_pointer() {
        let (status, body) = body(ApiError::rules(
            "refused",
            vec![
                ("D4".to_owned(), "D4 /plans/0".to_owned()),
                ("D4".to_owned(), "D4 /plans/1".to_owned()),
                ("D2".to_owned(), "D2".to_owned()),
            ],
        ))
        .await;
        assert_eq!(http::StatusCode::UNPROCESSABLE_ENTITY, status);
        assert_eq!(
            json!(["D4 /plans/0", "D4 /plans/1", "D2"]),
            body["validationErrors"]
        );
        let codes: Vec<&str> = body["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|error| error["defining_code"]["code_string"].as_str().unwrap())
            .collect();
        assert_eq!(vec!["D4", "D2"], codes);
    }

    #[tokio::test]
    async fn an_empty_refusal_still_carries_validation_errors() {
        let (_, body) = body(ApiError::new(proc::NOT_FOUND, "no such record")).await;
        assert_eq!(json!([]), body["validationErrors"]);
    }

    #[test]
    fn a_refusal_on_a_cds_route_takes_the_cds_codes() {
        let refused = ApiError::new(proc::NOT_FOUND, "no such record").in_cds();
        assert_eq!("B-NOT-FOUND", refused.codes()[0].code());
        assert_eq!(http::StatusCode::NOT_FOUND, refused.status());
        let kept = ApiError::rules("refused", vec![("D4".to_owned(), "D4".to_owned())]).in_cds();
        assert_eq!("D4", kept.codes()[0].code());
    }
}
