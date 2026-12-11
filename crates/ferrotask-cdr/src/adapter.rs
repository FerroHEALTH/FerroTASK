// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR port over the generated ITS-REST 1.1.0 client of `openehr-its`
//! (`docs/architecture.md` section 9.1).
//!
//! The generated per-group clients own every operation's path, parameters
//! and documented statuses. This module adds what FerroTASK needs on top:
//! the base URL read from the `cdr` runtime setting on every call, so a
//! changed URL applies to the next call with no restart; the identity the
//! adapter acts for (section 9.5), with one renewal of a credential the CDR
//! refuses with `401`; a fresh `X-Request-Id` per call; the `404` for the
//! EHR read as absent inputs; and every other failure turned into a typed
//! [`CdrError`] that keeps no body. Our own design over ITS-REST.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use ferrotask_engine::cdr::{
    CdrPort, Column, Commit, CommitVersion, CompositionVersion, ContributionUid, EhrId, Parameter,
    Query, QueryRequest, Rows, StoredQuery, Subject, Template, TemplateId, VersionUid,
};
use http::StatusCode;
use openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId;
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_its::rest::client::{
    CallOptions, Client, ClientError, CredentialsProvider, ErrorBody, ReqwestTransport,
    RetryPolicy, TransportError,
};
use openehr_its::rest::generated::common::{UpdateAudit, UpdateAuditData};
use openehr_its::rest::generated::definition::client::{
    DefinitionClient, DefinitionQueryVersionGetOutcome, DefinitionQueryVersionStoreYamlOutcome,
    DefinitionTemplateAdl2GetOutcome, DefinitionTemplateAdl14GetOutcome,
};
use openehr_its::rest::generated::definition::{
    DefinitionQueryVersionGetParams, DefinitionQueryVersionStoreYamlParams,
    DefinitionTemplateAdl2GetParams, DefinitionTemplateAdl14GetParams,
};
use openehr_its::rest::generated::ehr::client::{
    CompositionGetOutcome, ContributionCreateOutcome, EhrClient, EhrGetByIdOutcome,
    EhrGetBySubjectOutcome,
};
use openehr_its::rest::generated::ehr::{
    CompositionGetParams, ContributionCreateParams, EhrGetByIdParams, EhrGetBySubjectParams,
    NewContribution, UpdateVersion, Versionable,
};
use openehr_its::rest::generated::query::client::{
    QueryClient, QueryExecuteStoredQueryVersionBodyOutcome,
};
use openehr_its::rest::generated::query::{
    Query as StoredQueryBody, QueryExecuteStoredQueryVersionBodyParams, ResultSet,
};
use openehr_its::rest::stored_query::{QualifiedQueryName, VersionPattern};
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use openehr_rm::v1_2::data_types::text::dv_text::{DvText, DvTextData};
use openehr_term::codes::{AuditChangeType, VersionLifecycleState};
use url::Url;

use crate::error::{CdrError, Operation, Refusal, RequestId};

/// The correlation header every call carries.
const REQUEST_ID: &str = "x-request-id";

/// The single-EHR scope of a query sent in its body (ITS-REST 1.1.0 query
/// API, "About the `ehr_id` parameter").
const EHR_ID_HEADER: &str = "openehr-ehr-id";

/// The media type of an ADL 1.4 OPT (ITS-REST 1.1.0 definition API).
const OPT_XML: &str = "application/xml";

/// The media type of an ADL2 OPT (ITS-REST 1.1.0 definition API).
const ADL2_TEXT: &str = "text/plain";

/// The query type a stored query is registered with (ITS-REST 1.1.0
/// definition API, `query_type`).
const AQL_TYPE: &str = "AQL";

/// Asks for no representation of a commit; the uid comes from the `ETag`.
const PREFER_MINIMAL: &str = "return=minimal";

/// Where the CDR is: read on every call, so a changed `cdr` runtime setting
/// applies to the next call.
pub trait Location: Send + Sync {
    /// Returns the ITS-REST base URL, ending in the API version segment, or
    /// `None` while none is set.
    fn base_url(&self) -> Option<Url>;
}

impl<F: Fn() -> Option<Url> + Send + Sync> Location for F {
    fn base_url(&self) -> Option<Url> {
        self()
    }
}

/// Returns the client TLS of a CDR call over `roots`.
///
/// It speaks TLS 1.3 over the family's provider, which offers the hybrid key
/// exchange X25519MLKEM768 first and the classical groups after it
/// (`docs/architecture.md` section 26.3).
///
/// # Errors
///
/// Returns the rustls error when the provider cannot speak TLS 1.3.
pub fn client_tls(roots: rustls::RootCertStore) -> Result<rustls::ClientConfig, rustls::Error> {
    Ok(
        rustls::ClientConfig::builder_with_provider(ferrohealth_server::tls::provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

/// Returns the client TLS of a CDR call over `roots` presenting `chain`.
///
/// It presents the client certificate `chain` with `key` (RFC 8446
/// §4.4.2), the mutual TLS a certificate-bound token is presented over (RFC
/// 8705 §3), with the provider and the version of [`client_tls`].
///
/// # Errors
///
/// Returns the rustls error when the provider cannot speak TLS 1.3 or
/// refuses the key.
pub fn client_tls_presenting(
    roots: rustls::RootCertStore,
    chain: Vec<rustls::pki_types::CertificateDer<'static>>,
    key: rustls::pki_types::PrivateKeyDer<'static>,
) -> Result<rustls::ClientConfig, rustls::Error> {
    rustls::ClientConfig::builder_with_provider(ferrohealth_server::tls::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots)
        .with_client_auth_cert(chain, key)
}

/// How the adapter reaches the CDR.
#[derive(Debug, Clone)]
pub struct Config {
    tls: Arc<rustls::ClientConfig>,
    timeout: Duration,
    retry: RetryPolicy,
    max_body: usize,
}

impl Config {
    /// Returns the configuration over `tls`, the client TLS every call
    /// takes, with a 30-second timeout per attempt, the client's default
    /// retry budget and answers of at most 16 MiB.
    #[must_use]
    pub fn new(tls: rustls::ClientConfig) -> Self {
        Self {
            tls: Arc::new(tls),
            timeout: Duration::from_secs(30),
            retry: RetryPolicy::default(),
            max_body: 16 * 1024 * 1024,
        }
    }

    /// Returns this configuration with `timeout` per attempt.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Returns this configuration with `retry` as the budget over
    /// idempotent calls.
    #[must_use]
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Returns this configuration reading at most `limit` bytes of an
    /// answer.
    #[must_use]
    pub fn with_max_body(mut self, limit: usize) -> Self {
        self.max_body = limit;
        self
    }
}

/// The HTTP engine could not be built from the configuration.
#[derive(Debug, thiserror::Error)]
#[error("the CDR client could not be built")]
pub struct BuildError(#[source] reqwest::Error);

/// The CDR port over ITS-REST 1.1.0, acting for one identity.
///
/// Cheap to clone: clones share the connection pool.
#[derive(Clone)]
pub struct ItsRestCdr {
    transport: ReqwestTransport,
    location: Arc<dyn Location>,
    identity: Arc<dyn CredentialsProvider>,
    retry: RetryPolicy,
}

impl fmt::Debug for ItsRestCdr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ItsRestCdr")
            .field("retry", &self.retry)
            .finish_non_exhaustive()
    }
}

impl ItsRestCdr {
    /// Returns the adapter for the CDR `location` names, acting for
    /// `identity`: the service identity's [`crate::credentials::ServiceToken`],
    /// or the token a person's call was exchanged for.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] when the HTTP engine refuses the configuration.
    pub fn new(
        config: &Config,
        location: impl Location + 'static,
        identity: impl CredentialsProvider + 'static,
    ) -> Result<Self, BuildError> {
        let builder = reqwest::Client::builder()
            .tls_backend_preconfigured(rustls::ClientConfig::clone(&config.tls));
        let transport = ReqwestTransport::with_builder_timeout(builder, config.timeout)
            .map_err(BuildError)?
            .with_max_body(config.max_body);
        Ok(Self {
            transport,
            location: Arc::new(location),
            identity: Arc::new(identity),
            retry: config.retry,
        })
    }

    /// Returns this adapter acting for `identity`, sharing the pool and the
    /// location.
    #[must_use]
    pub fn acting_for(&self, identity: impl CredentialsProvider + 'static) -> Self {
        Self {
            identity: Arc::new(identity),
            ..self.clone()
        }
    }

    /// Returns the generated-client runtime at the current base URL.
    fn client(&self) -> Result<Client<ReqwestTransport>, CdrError> {
        self.client_at(self.base_url()?)
    }

    /// Returns the current ITS-REST base URL.
    pub(crate) fn base_url(&self) -> Result<Url, CdrError> {
        self.location.base_url().ok_or(CdrError::Unset)
    }

    /// Returns the client runtime at `base`, acting for the adapter's
    /// identity with its retry budget.
    pub(crate) fn client_at(&self, base: Url) -> Result<Client<ReqwestTransport>, CdrError> {
        let client =
            Client::new(self.transport.clone(), base).map_err(|_base| CdrError::BaseUrl)?;
        Ok(client
            .with_credentials_provider(Arc::clone(&self.identity))
            .with_retry(self.retry))
    }

    /// Returns what one call needs: the runtime at the current base URL and
    /// the options that carry a fresh request id.
    fn prepare(&self, operation: Operation) -> Result<Prepared, CdrError> {
        let client = self.client()?;
        let request_id = RequestId::random();
        let options = CallOptions::default()
            .with_header(REQUEST_ID, request_id.as_str())
            .map_err(|_header| CdrError::Request {
                operation,
                reason: "the request id is not a header value",
            })?;
        Ok(Prepared {
            operation,
            client,
            options,
            request_id,
        })
    }
}

/// One call's runtime, options and request id.
struct Prepared {
    operation: Operation,
    client: Client<ReqwestTransport>,
    options: CallOptions,
    request_id: RequestId,
}

/// Sends `$call` with the options of `$prepared` bound to `$options`, and
/// once more when the CDR refuses the credential with `401`: the identity
/// has dropped the refused token, so the second attempt carries a new one,
/// and a credential refused twice is the `401` it is (RFC 6750 §3.1). The
/// result is the outcome or the typed failure.
macro_rules! renewing {
    ($prepared:ident, $options:ident => $call:expr) => {{
        let first = {
            let $options = $prepared.options.clone();
            $call
        };
        let answered = match first {
            Err(ClientError::Unauthorized { .. }) => {
                let $options = $prepared.options.clone();
                $call
            }
            answered => answered,
        };
        answered.map_err(|source| failure($prepared.operation, &$prepared.request_id, source))
    }};
}

/// Returns the typed failure of `source`, keeping no body and no engine
/// message.
pub(crate) fn failure(
    operation: Operation,
    request_id: &RequestId,
    source: ClientError,
) -> CdrError {
    let request_id = request_id.clone();
    let refused = |status, class| CdrError::Refused {
        operation,
        status,
        class,
        request_id: request_id.clone(),
    };
    match source {
        ClientError::Unauthorized { challenge, .. } => refused(
            StatusCode::UNAUTHORIZED,
            if challenge
                .as_deref()
                .is_some_and(insufficient_authentication)
            {
                Refusal::AssuranceRefused
            } else {
                Refusal::Unauthorized
            },
        ),
        ClientError::Forbidden { .. } => refused(StatusCode::FORBIDDEN, Refusal::Forbidden),
        ClientError::UndocumentedStatus { status, .. } => refused(status, Refusal::Undocumented),
        ClientError::ServiceFailure { status, .. } => CdrError::Failed {
            operation,
            status,
            request_id,
        },
        ClientError::Transport {
            source: TransportError::Timeout { .. },
            ..
        }
        | ClientError::DeadlineElapsed { .. } => CdrError::Timeout {
            operation,
            request_id,
        },
        ClientError::Transport { .. } => CdrError::Unreachable {
            operation,
            request_id,
        },
        ClientError::AnswerTooLarge { status, .. } | ClientError::Body { status, .. } => {
            CdrError::Unread {
                operation,
                status,
                request_id,
            }
        }
        ClientError::Credentials { source, .. } => CdrError::Credentials { operation, source },
        ClientError::BaseUrl { .. } => CdrError::BaseUrl,
        ClientError::DpopProof { .. }
        | ClientError::Build { .. }
        | ClientError::HeaderName { .. }
        | ClientError::HeaderValue { .. }
        | ClientError::InvalidCredentials { .. }
        | ClientError::UnsupportedMediaType { .. }
        | ClientError::Serialize { .. } => CdrError::Request {
            operation,
            reason: "the client refused to build the request",
        },
    }
}

/// Returns whether the `WWW-Authenticate` value `challenge` carries the
/// error code `insufficient_user_authentication` (RFC 9470 §3, RFC 6750
/// §3), compared on the auth-param's name and value.
fn insufficient_authentication(challenge: &str) -> bool {
    challenge
        .split([',', ' '])
        .filter_map(|param| param.trim().split_once('='))
        .any(|(name, value)| {
            name.trim().eq_ignore_ascii_case("error")
                && value.trim().trim_matches('"') == "insufficient_user_authentication"
        })
}

/// Returns the refusal of a documented error answer.
fn refusal(
    operation: Operation,
    request_id: RequestId,
    status: StatusCode,
    class: Refusal,
) -> CdrError {
    CdrError::Refused {
        operation,
        status,
        class,
        request_id,
    }
}

/// Returns the class of a commit's `400`: invalid content when the body
/// lists validation errors, malformed otherwise. The body is read for this
/// alone and dropped.
fn commit_bad_request(body: &ErrorBody) -> Refusal {
    if body.validation_errors().is_empty() {
        Refusal::Malformed
    } else {
        Refusal::Invalid
    }
}

/// Returns the query parameters of `request` as the wire carries them.
#[expect(
    clippy::disallowed_types,
    reason = "the ITS-REST query_parameters member is a JSON object, the wire seam this builds"
)]
fn parameters(request: &QueryRequest) -> Option<BTreeMap<String, serde_json::Value>> {
    (!request.parameters.is_empty()).then(|| {
        request
            .parameters
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    Parameter::Text(text) => serde_json::Value::from(text.as_str()),
                    Parameter::Integer(number) => serde_json::Value::from(*number),
                    Parameter::Real(number) => serde_json::Value::from(*number),
                    Parameter::Boolean(flag) => serde_json::Value::from(*flag),
                };
                (name.clone(), value)
            })
            .collect()
    })
}

/// Returns the rows of `set`, each cell as the canonical JSON the CDR
/// returned.
#[expect(
    clippy::disallowed_types,
    reason = "a result set row is an array of JSON values on the wire; each becomes a raw value here"
)]
fn rows(operation: Operation, request_id: &RequestId, set: ResultSet) -> Result<Rows, CdrError> {
    let columns = set
        .columns
        .unwrap_or_default()
        .into_iter()
        .map(|column| Column {
            name: column.name,
            path: column.path,
        })
        .collect();
    let rows = set
        .rows
        .into_iter()
        .map(|row| {
            row.iter()
                .map(|cell: &serde_json::Value| serde_json::value::to_raw_value(cell))
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_unwritten| CdrError::Unread {
            operation,
            status: StatusCode::OK,
            request_id: request_id.clone(),
        })?;
    Ok(Rows { columns, rows })
}

/// Returns the paging member of a request as the wire carries it.
fn paging(value: Option<u32>) -> Option<i64> {
    value.map(i64::from)
}

/// Returns the coded text of an openEHR terminology concept.
fn openehr_coded(code: &str, rubric: &str) -> DvCodedText {
    DvCodedText {
        value: rubric.to_owned(),
        hyperlink: None,
        formatting: None,
        mappings: None,
        language: None,
        encoding: None,
        defining_code: CodePhrase {
            terminology_id: TerminologyId::new("openehr", ""),
            code_string: code.to_owned(),
            preferred_term: None,
        },
    }
}

/// Returns the audit of `commit` with the change type `change`.
fn audit(commit: &Commit, change: AuditChangeType) -> UpdateAudit {
    UpdateAudit::UpdateAudit(UpdateAuditData {
        _type: Some("UPDATE_AUDIT".to_owned()),
        system_id: None,
        change_type: openehr_coded(change.code(), change.rubric()),
        description: commit.description.as_ref().map(|text| {
            DvText::DvText(DvTextData {
                value: text.clone(),
                hyperlink: None,
                formatting: None,
                mappings: None,
                language: None,
                encoding: None,
            })
        }),
        committer: commit.committer.clone(),
        additional_properties: BTreeMap::default(),
    })
}

/// Returns the version uid `uid` as the wire carries it.
fn version_uid(operation: Operation, uid: &VersionUid) -> Result<ObjectVersionId, CdrError> {
    ObjectVersionId::new(uid.as_str()).map_err(|_malformed| CdrError::Request {
        operation,
        reason: "a preceding version uid is not an OBJECT_VERSION_ID",
    })
}

/// Returns the ITS-REST contribution of `commit`.
///
/// RM Release 1.2.0 common, change control: a new version is `creation`, a
/// later one `modification`, and a logical deletion carries no data, the
/// change type `deleted` and the lifecycle state `deleted`.
fn contribution(commit: &Commit) -> Result<NewContribution, CdrError> {
    let operation = Operation::Commit;
    let complete = openehr_coded(
        VersionLifecycleState::Complete.code(),
        VersionLifecycleState::Complete.rubric(),
    );
    let versions = commit
        .versions
        .iter()
        .map(|version| {
            let (preceding, data, lifecycle, change) = match version {
                CommitVersion::Create(composition) => (
                    None,
                    Some(Versionable::Composition((**composition).clone())),
                    complete.clone(),
                    AuditChangeType::Creation,
                ),
                CommitVersion::Modify {
                    preceding,
                    composition,
                } => (
                    Some(version_uid(operation, preceding)?),
                    Some(Versionable::Composition((**composition).clone())),
                    complete.clone(),
                    AuditChangeType::Modification,
                ),
                CommitVersion::Delete { preceding } => (
                    Some(version_uid(operation, preceding)?),
                    None,
                    openehr_coded(
                        VersionLifecycleState::Deleted.code(),
                        VersionLifecycleState::Deleted.rubric(),
                    ),
                    AuditChangeType::Deleted,
                ),
            };
            Ok(UpdateVersion {
                preceding_version_uid: preceding,
                signature: None,
                lifecycle_state: lifecycle,
                attestations: None,
                data,
                commit_audit: audit(commit, change),
                additional_properties: BTreeMap::default(),
            })
        })
        .collect::<Result<Vec<_>, CdrError>>()?;
    Ok(NewContribution {
        uid: None,
        versions,
        // NOTE: RM Release 1.2.0 CONTRIBUTION.audit records the commit of the contribution as a whole, which is its creation.
        audit: audit(commit, AuditChangeType::Creation),
        additional_properties: BTreeMap::default(),
    })
}

/// Returns the contribution uid an `ETag` names (RFC 9110 §8.8.3, an
/// opaque-tag in double quotes), or else the last segment of `Location`.
fn contribution_uid(etag: Option<&str>, location: Option<&str>) -> Option<ContributionUid> {
    let from_etag = etag
        .map(|tag| tag.trim_start_matches("W/").trim_matches('"'))
        .filter(|uid| !uid.is_empty());
    let from_location = || {
        location
            .and_then(|location| location.trim_end_matches('/').rsplit('/').next())
            .filter(|uid| !uid.is_empty())
    };
    from_etag.or_else(from_location).map(ContributionUid::new)
}

/// Reads a stored query's name and version at the wire, refusing what the
/// ITS-REST grammars do not admit.
fn stored_query_id(
    operation: Operation,
    query: &Query,
) -> Result<(QualifiedQueryName, VersionPattern), CdrError> {
    let name = query
        .name()
        .parse()
        .map_err(|_unqualified| CdrError::Request {
            operation,
            reason: "the stored query name is not a qualified query name",
        })?;
    let version = query
        .version()
        .parse()
        .map_err(|_unversioned| CdrError::Request {
            operation,
            reason: "the stored query version is not a version",
        })?;
    Ok((name, version))
}

impl ItsRestCdr {
    /// Runs the stored query `request` names at its exact version (`POST
    /// /query/{qualified_query_name}/{version}`).
    async fn stored(&self, request: &QueryRequest) -> Result<Rows, CdrError> {
        let scoped = |options: CallOptions| match request.ehr.as_ref() {
            Some(ehr) => options.with_header(EHR_ID_HEADER, ehr.as_str()),
            None => Ok(options),
        };
        let operation = Operation::StoredQuery;
        let (qualified_query_name, version) = stored_query_id(operation, &request.query)?;
        let body = StoredQueryBody {
            offset: paging(request.offset),
            fetch: paging(request.fetch),
            query_parameters: parameters(request),
            additional_properties: BTreeMap::default(),
        };
        let params = QueryExecuteStoredQueryVersionBodyParams {
            qualified_query_name,
            version,
            accept: None,
            content_type: None,
        };
        let call = self.prepare(operation)?;
        let outcome = renewing!(call, options => match scoped(options) {
            Ok(options) => {
                QueryClient::new(&call.client)
                    .with_options(options)
                    .query_execute_stored_query_version_body(&params, &body)
                    .await
            }
            Err(refused) => Err(refused),
        })?;
        let request_id = call.request_id;
        let (status, class) = match outcome {
            QueryExecuteStoredQueryVersionBodyOutcome::Ok { body, .. } => {
                return rows(operation, &request_id, body);
            }
            QueryExecuteStoredQueryVersionBodyOutcome::BadRequest { .. } => {
                (StatusCode::BAD_REQUEST, Refusal::Malformed)
            }
            QueryExecuteStoredQueryVersionBodyOutcome::NotFound { .. } => {
                (StatusCode::NOT_FOUND, Refusal::NotFound)
            }
            QueryExecuteStoredQueryVersionBodyOutcome::RequestTimeout { .. } => {
                (StatusCode::REQUEST_TIMEOUT, Refusal::QueryTimeout)
            }
        };
        Err(refusal(operation, request_id, status, class))
    }

    /// Reads the stored query `query` names back after a `409`, and answers
    /// whether it holds `aql` (`GET /definition/query/{qualified_query_name}/{version}`).
    async fn holds(&self, query: &Query, aql: &str) -> Result<bool, CdrError> {
        let operation = Operation::RegisterQuery;
        let (qualified_query_name, version) = stored_query_id(operation, query)?;
        let params = DefinitionQueryVersionGetParams {
            qualified_query_name,
            version,
            accept: None,
        };
        let call = self.prepare(operation)?;
        let outcome = renewing!(call, options => {
            DefinitionClient::new(&call.client)
                .with_options(options)
                .definition_query_version_get(&params)
                .await
        })?;
        Ok(match outcome {
            DefinitionQueryVersionGetOutcome::Ok { body, .. } => body.q == aql,
            DefinitionQueryVersionGetOutcome::NotFound { .. } => false,
        })
    }
}

impl CdrPort for ItsRestCdr {
    type Error = CdrError;

    async fn ehr_of(&self, subject: &Subject) -> Result<Option<EhrId>, CdrError> {
        let params = EhrGetBySubjectParams {
            subject_id: subject.id().to_owned(),
            subject_namespace: subject.namespace().to_owned(),
            accept: None,
        };
        let call = self.prepare(Operation::ResolveEhr)?;
        let outcome = renewing!(call, options => {
            EhrClient::new(&call.client)
                .with_options(options)
                .ehr_get_by_subject(&params)
                .await
        })?;
        Ok(match outcome {
            EhrGetBySubjectOutcome::Ok { body, .. } => Some(EhrId::new(body.ehr_id.value())),
            // NOTE: docs/architecture.md section 9.1: no EHR and an EHDS Art 8 restriction answer the same 404, and both mean the inputs are absent.
            EhrGetBySubjectOutcome::NotFound { .. } => None,
        })
    }

    async fn reads_ehr(&self, ehr: &EhrId) -> Result<bool, CdrError> {
        let params = EhrGetByIdParams {
            ehr_id: ehr.as_str().to_owned(),
            accept: None,
        };
        let call = self.prepare(Operation::ReadEhr)?;
        let outcome = renewing!(call, options => {
            EhrClient::new(&call.client)
                .with_options(options)
                .ehr_get_by_id(&params)
                .await
        })?;
        Ok(match outcome {
            EhrGetByIdOutcome::Ok { .. } => true,
            // NOTE: docs/architecture.md section 11.3: an unknown EHR and one the reader's restrictions hide answer the same 404.
            EhrGetByIdOutcome::NotFound { .. } => false,
        })
    }

    async fn register_query(&self, query: &StoredQuery) -> Result<(), CdrError> {
        let operation = Operation::RegisterQuery;
        let (qualified_query_name, version) = stored_query_id(operation, query.query())?;
        let params = DefinitionQueryVersionStoreYamlParams {
            qualified_query_name,
            version,
            query_type: Some(AQL_TYPE.to_owned()),
            accept: None,
        };
        let call = self.prepare(operation)?;
        let outcome = renewing!(call, options => {
            DefinitionClient::new(&call.client)
                .with_options(options)
                .definition_query_version_store_yaml(&params, query.aql())
                .await
        })?;
        let request_id = call.request_id;
        match outcome {
            DefinitionQueryVersionStoreYamlOutcome::Ok { .. } => Ok(()),
            DefinitionQueryVersionStoreYamlOutcome::BadRequest { .. } => Err(refusal(
                operation,
                request_id,
                StatusCode::BAD_REQUEST,
                Refusal::Malformed,
            )),
            // NOTE: ITS-REST 1.1.0 definition_query_version_store: a stored version is never replaced, so a 409 is registered only when it holds the same text.
            DefinitionQueryVersionStoreYamlOutcome::Conflict { .. } => {
                if self.holds(query.query(), query.aql()).await? {
                    Ok(())
                } else {
                    Err(refusal(
                        operation,
                        request_id,
                        StatusCode::CONFLICT,
                        Refusal::Conflict,
                    ))
                }
            }
        }
    }

    async fn query(&self, request: &QueryRequest) -> Result<Rows, CdrError> {
        self.stored(request).await
    }

    async fn composition(
        &self,
        ehr: &EhrId,
        version: &VersionUid,
    ) -> Result<Option<CompositionVersion>, CdrError> {
        let params = CompositionGetParams {
            ehr_id: ehr.as_str().to_owned(),
            uid_based_id: version.as_str().to_owned(),
            version_at_time: None,
            accept: None,
        };
        let call = self.prepare(Operation::ReadComposition)?;
        let outcome = renewing!(call, options => {
            EhrClient::new(&call.client)
                .with_options(options)
                .composition_get(&params)
                .await
        })?;
        Ok(match outcome {
            CompositionGetOutcome::Ok { body, .. } => Some(CompositionVersion::new(body)),
            // NOTE: ITS-REST 1.1.0 composition_get: 204 is a deleted version, and a 404 on a read of the EHR's data is absent inputs (docs/architecture.md 9.1).
            CompositionGetOutcome::NoContent | CompositionGetOutcome::NotFound { .. } => None,
        })
    }

    async fn template(&self, id: &TemplateId) -> Result<Template, CdrError> {
        let operation = Operation::FetchTemplate;
        let text = |request_id: &RequestId, body: &[u8]| {
            String::from_utf8(body.to_vec()).map_err(|_not_utf8| CdrError::Unread {
                operation,
                status: StatusCode::OK,
                request_id: request_id.clone(),
            })
        };
        match id {
            TemplateId::Adl14(template_id) => {
                let params = DefinitionTemplateAdl14GetParams {
                    template_id: template_id.clone(),
                    accept: Some(OPT_XML.to_owned()),
                };
                let call = self.prepare(operation)?;
                let outcome = renewing!(call, options => {
                    DefinitionClient::new(&call.client)
                        .with_options(options)
                        .definition_template_adl1_4_get(&params)
                        .await
                })?;
                let request_id = call.request_id;
                let (status, class) = match outcome {
                    DefinitionTemplateAdl14GetOutcome::Ok { body, .. } => {
                        return text(&request_id, &body).map(Template::Adl14);
                    }
                    DefinitionTemplateAdl14GetOutcome::BadRequest { .. } => {
                        (StatusCode::BAD_REQUEST, Refusal::Malformed)
                    }
                    DefinitionTemplateAdl14GetOutcome::NotFound { .. } => {
                        (StatusCode::NOT_FOUND, Refusal::NotFound)
                    }
                    DefinitionTemplateAdl14GetOutcome::NotAcceptable { .. } => {
                        (StatusCode::NOT_ACCEPTABLE, Refusal::NotAcceptable)
                    }
                };
                Err(refusal(operation, request_id, status, class))
            }
            TemplateId::Adl2(template_id) => {
                let params = DefinitionTemplateAdl2GetParams {
                    template_id: template_id.clone(),
                    accept: Some(ADL2_TEXT.to_owned()),
                };
                let call = self.prepare(operation)?;
                let outcome = renewing!(call, options => {
                    DefinitionClient::new(&call.client)
                        .with_options(options)
                        .definition_template_adl2_get(&params)
                        .await
                })?;
                let request_id = call.request_id;
                let (status, class) = match outcome {
                    DefinitionTemplateAdl2GetOutcome::Ok { body, .. } => {
                        return text(&request_id, &body).map(Template::Adl2);
                    }
                    DefinitionTemplateAdl2GetOutcome::BadRequest { .. } => {
                        (StatusCode::BAD_REQUEST, Refusal::Malformed)
                    }
                    DefinitionTemplateAdl2GetOutcome::NotFound { .. } => {
                        (StatusCode::NOT_FOUND, Refusal::NotFound)
                    }
                };
                Err(refusal(operation, request_id, status, class))
            }
        }
    }

    async fn commit(&self, ehr: &EhrId, commit: &Commit) -> Result<ContributionUid, CdrError> {
        let operation = Operation::Commit;
        let body = contribution(commit)?;
        let params = ContributionCreateParams {
            ehr_id: ehr.as_str().to_owned(),
            prefer: Some(PREFER_MINIMAL.to_owned()),
            accept: None,
            content_type: None,
            openehr_template_id: None,
        };
        let call = self.prepare(operation)?;
        let outcome = renewing!(call, options => {
            EhrClient::new(&call.client)
                .with_options(options)
                .contribution_create(&params, &body)
                .await
        })?;
        let request_id = call.request_id;
        let (status, class) = match outcome {
            ContributionCreateOutcome::Created { headers, .. } => {
                return contribution_uid(headers.etag.as_deref(), headers.location.as_deref())
                    .ok_or(CdrError::Unread {
                        operation,
                        status: StatusCode::CREATED,
                        request_id,
                    });
            }
            ContributionCreateOutcome::NoContent { headers } => {
                return contribution_uid(headers.etag.as_deref(), headers.location.as_deref())
                    .ok_or(CdrError::Unread {
                        operation,
                        status: StatusCode::NO_CONTENT,
                        request_id,
                    });
            }
            ContributionCreateOutcome::BadRequest { body } => {
                (StatusCode::BAD_REQUEST, commit_bad_request(&body))
            }
            ContributionCreateOutcome::NotFound { .. } => {
                (StatusCode::NOT_FOUND, Refusal::NotFound)
            }
            ContributionCreateOutcome::Conflict { .. } => (StatusCode::CONFLICT, Refusal::Conflict),
        };
        Err(refusal(operation, request_id, status, class))
    }
}

#[cfg(test)]
mod tests {
    use super::contribution_uid;

    #[test]
    fn a_contribution_uid_comes_from_the_etag_or_else_the_location() {
        let uid =
            |etag, location| contribution_uid(etag, location).map(|uid| uid.as_str().to_owned());
        assert_eq!(Some("c1".to_owned()), uid(Some("\"c1\""), None));
        assert_eq!(Some("c1".to_owned()), uid(Some("W/\"c1\""), None));
        assert_eq!(
            Some("c2".to_owned()),
            uid(None, Some("https://cdr.test/ehr/e/contribution/c2"))
        );
        assert_eq!(None, uid(Some("\"\""), None));
        assert_eq!(None, uid(None, None));
    }
}
