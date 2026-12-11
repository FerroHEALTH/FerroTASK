// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reference CDR's EHR existence check (`docs/architecture.md` section
//! 8.5).
//!
//! Every ITS-REST route that names an EHR answers `404` for an unknown EHR
//! and for a restricted one alike, so the privacy role asks the CDR's own
//! check whether an EHR it holds a key for was deleted. On the reference
//! CDR that is `GET {rest_root}/extensions/v1/admin/ehr-existence`, the
//! `ehr_id` parameter repeated once per id, 1 to 100 ids, which answers
//! `exists`, `deleted` (with the deletion instant and audit reference) or
//! `unknown` per id. `{rest_root}` is the ITS-REST base URL without its two
//! last segments, `openehr/v1`. A CDR that answers the route with `404` has
//! no check, which [`ExistenceAnswer::Unsupported`] reports. ITS-REST 1.1.0
//! defines no such check: our own design over the reference CDR's
//! extension.

use http::{Method, StatusCode};
use openehr_its::rest::client::{CallOptions, ClientError, Request};
use url::Url;

use ferrotask_engine::cdr::EhrId;

use crate::adapter::{ItsRestCdr, failure};
use crate::error::{CdrError, Operation, RequestId};

/// The most EHR ids one check names.
pub const MAX_IDS: usize = 100;

/// The check's path below the extensions base.
const PATH: &str = "/admin/ehr-existence";

/// The correlation header every call carries.
const REQUEST_ID: &str = "x-request-id";

/// What the CDR knows of one EHR id.
#[derive(Clone, PartialEq, Eq)]
pub enum Existence {
    /// The EHR exists, whatever its access settings.
    Exists,
    /// The EHR was deleted.
    Deleted {
        /// When it was deleted, as the CDR wrote it (RFC 3339).
        deleted_at: Option<String>,
        /// The request id the deletion's access records carry.
        audit_reference: Option<String>,
    },
    /// The CDR knows no such EHR.
    Unknown,
}

impl std::fmt::Debug for Existence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.status())
    }
}

impl Existence {
    /// Returns the status as the check names it.
    #[must_use]
    pub const fn status(&self) -> &'static str {
        match self {
            Self::Exists => "exists",
            Self::Deleted { .. } => "deleted",
            Self::Unknown => "unknown",
        }
    }
}

/// The answer of one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExistenceAnswer {
    /// The CDR has no existence check: it answered the route with `404`.
    Unsupported,
    /// One entry per id asked, in the order asked.
    Answered(Vec<Existence>),
}

/// One entry of the check's answer.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    ehr_id: String,
    status: String,
    #[serde(default)]
    deleted_at: Option<String>,
    #[serde(default)]
    audit_reference: Option<String>,
}

/// The check's answer body.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    ehrs: Vec<Entry>,
}

/// Returns the extensions base of `base`, the ITS-REST base URL: its REST
/// root, then `extensions/v1`.
pub(crate) fn extensions_base(base: &Url) -> Result<Url, CdrError> {
    let mut url = rest_root(base)?;
    let path = format!("{}/extensions/v1", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Ok(url)
}

/// Returns the REST root of `base`, the ITS-REST base URL without its two
/// last segments, the API name and its version.
pub(crate) fn rest_root(base: &Url) -> Result<Url, CdrError> {
    let mut segments: Vec<&str> = base
        .path_segments()
        .ok_or(CdrError::BaseUrl)?
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() < 2 {
        return Err(CdrError::BaseUrl);
    }
    segments.truncate(segments.len() - 2);
    let mut url = base.clone();
    url.set_path(&format!("/{}", segments.join("/")));
    url.set_query(None);
    Ok(url)
}

/// Returns the query of `ehr_ids`, each as an `ehr_id` parameter.
fn query(ehr_ids: &[EhrId]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for id in ehr_ids {
        serializer.append_pair("ehr_id", id.as_str());
    }
    serializer.finish()
}

/// Reads `body`, the answer to `ehr_ids`, keeping one entry per id in the
/// order asked; `None` for a body of another shape or order.
fn read(body: &[u8], ehr_ids: &[EhrId]) -> Option<Vec<Existence>> {
    let body: Body = serde_json::from_slice(body).ok()?;
    if body.ehrs.len() != ehr_ids.len() {
        return None;
    }
    body.ehrs
        .into_iter()
        .zip(ehr_ids)
        .map(|(entry, asked)| {
            if !entry.ehr_id.eq_ignore_ascii_case(asked.as_str()) {
                return None;
            }
            match (
                entry.status.as_str(),
                entry.deleted_at,
                entry.audit_reference,
            ) {
                ("exists", None, None) => Some(Existence::Exists),
                ("unknown", None, None) => Some(Existence::Unknown),
                ("deleted", deleted_at, audit_reference) => Some(Existence::Deleted {
                    deleted_at,
                    audit_reference,
                }),
                _ => None,
            }
        })
        .collect()
}

impl ItsRestCdr {
    /// Asks the CDR's existence check about `ehr_ids`, 1 to [`MAX_IDS`].
    ///
    /// The call goes under the identity the adapter acts for, which for the
    /// reconciliation is the privacy role's own (section 8.5), with one
    /// renewal of a credential the CDR refuses with `401` and the client's
    /// retry budget over failures. A `404` is [`ExistenceAnswer::Unsupported`].
    ///
    /// # Errors
    ///
    /// Returns [`CdrError::Request`] for no id or more than [`MAX_IDS`],
    /// [`CdrError::Unread`] for an answer that does not name each id once in
    /// the order asked, and another [`CdrError`] for a refusal or a failure.
    pub async fn ehr_existence(&self, ehr_ids: &[EhrId]) -> Result<ExistenceAnswer, CdrError> {
        let operation = Operation::EhrExistence;
        if ehr_ids.is_empty() || ehr_ids.len() > MAX_IDS {
            return Err(CdrError::Request {
                operation,
                reason: "a check names 1 to 100 EHR ids",
            });
        }
        let client = self.client_at(extensions_base(&self.base_url()?)?)?;
        let request_id = RequestId::random();
        let options = CallOptions::default()
            .with_header(REQUEST_ID, request_id.as_str())
            .map_err(|_header| CdrError::Request {
                operation,
                reason: "the request id is not a header value",
            })?;
        let build = || {
            let mut request = Request::new(Method::GET, PATH.to_owned());
            request.raw_query(&query(ehr_ids));
            request.apply_options(&options);
            request
        };
        let answer = match client.execute(build()).await {
            Err(ClientError::Unauthorized { .. }) => client.execute(build()).await,
            answered => answered,
        }
        .map_err(|source| failure(operation, &request_id, source))?;
        let status = answer.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(ExistenceAnswer::Unsupported);
        }
        if status != StatusCode::OK {
            return Err(CdrError::Refused {
                operation,
                status,
                class: crate::error::Refusal::Undocumented,
                request_id,
            });
        }
        read(answer.body(), ehr_ids)
            .map(ExistenceAnswer::Answered)
            .ok_or(CdrError::Unread {
                operation,
                status,
                request_id,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extensions_base_replaces_the_two_last_segments() {
        let base = Url::parse("https://cdr.example/ferroehr/rest/openehr/v1/").expect("url");
        assert_eq!(
            extensions_base(&base).expect("base").as_str(),
            "https://cdr.example/ferroehr/rest/extensions/v1"
        );
        let short = Url::parse("https://cdr.example/v1").expect("url");
        assert!(matches!(extensions_base(&short), Err(CdrError::BaseUrl)));
    }

    #[test]
    fn an_answer_names_each_id_once_in_order() {
        let ids = [EhrId::new("a"), EhrId::new("b"), EhrId::new("c")];
        let body = br#"{"ehrs":[{"ehr_id":"a","status":"exists"},{"ehr_id":"b","status":"deleted","deleted_at":"2026-12-01T09:15:00Z","audit_reference":"r"},{"ehr_id":"c","status":"unknown"}]}"#;
        assert_eq!(
            read(body, &ids),
            Some(vec![
                Existence::Exists,
                Existence::Deleted {
                    deleted_at: Some("2026-12-01T09:15:00Z".to_owned()),
                    audit_reference: Some("r".to_owned()),
                },
                Existence::Unknown,
            ])
        );
        let reordered = br#"{"ehrs":[{"ehr_id":"b","status":"exists"},{"ehr_id":"a","status":"exists"},{"ehr_id":"c","status":"exists"}]}"#;
        assert_eq!(read(reordered, &ids), None);
        let restriction = br#"{"ehrs":[{"ehr_id":"a","status":"restricted"},{"ehr_id":"b","status":"exists"},{"ehr_id":"c","status":"exists"}]}"#;
        assert_eq!(read(restriction, &ids), None);
    }
}
