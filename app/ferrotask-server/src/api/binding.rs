// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The HTTP rules every route of the binding shares: the PROC 2.0.0
//! draft's chapter "REST binding (ITS)", rules R6 to R16, after ITS-REST
//! Release-1.1.0's Overview.
//!
//! A record answers a strong entity tag, `"<uid>::<row version>"`, and a
//! change names it in `If-Match`, compared by the strong comparison RFC
//! 9110 §13.1.1 requires: a missing `If-Match` answers `400`, a stale one
//! `412` with the current tag. `Prefer: return=minimal|identifier|
//! representation` chooses the body of a created record or event, minimal
//! by default, and `Location` is sent only on `201`. A JSON body that does
//! not read answers `400` with the binding's problem details.

use axum::Json;
use axum::body::Bytes;
use axum::response::{IntoResponse, Response};
use ferrotask_operator_api::sort::{self, Key, Sort};
use ferrotask_store::page::Window;
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::api::error::{ApiError, proc};

/// What `Prefer: return=…` asks a creating request to answer
/// (ITS-REST Overview, "Prefer minimal, identifier or full representation
/// response").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Return {
    /// No body: the default when no `Prefer` is sent.
    #[default]
    Minimal,
    /// A body holding only the identifier.
    Identifier,
    /// The resource after the change.
    Representation,
}

/// The preferences of one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Prefer {
    /// The body asked for.
    pub answer: Return,
    /// Whether references are resolved in the representation
    /// (ITS-REST Overview, "Prefer resolving Object references").
    pub resolve_refs: bool,
}

impl Prefer {
    /// The preferences `headers` carry; a preference the binding does not
    /// know is ignored, as RFC 7240 §2 asks of a server.
    #[must_use]
    pub fn of(headers: &HeaderMap) -> Self {
        let mut prefer = Self::default();
        let mut answered = false;
        for value in headers.get_all("prefer") {
            let Ok(text) = value.to_str() else {
                continue;
            };
            for token in text.split(',').map(str::trim) {
                let token = token.split(';').next().unwrap_or_default().trim();
                match token {
                    "resolve_refs" => prefer.resolve_refs = true,
                    "return=minimal" if !answered => {
                        prefer.answer = Return::Minimal;
                        answered = true;
                    }
                    "return=identifier" if !answered => {
                        prefer.answer = Return::Identifier;
                        answered = true;
                    }
                    "return=representation" if !answered => {
                        prefer.answer = Return::Representation;
                        answered = true;
                    }
                    _ => {}
                }
            }
        }
        prefer
    }
}

/// A record's strong entity tag: its uid and its row version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag(String);

impl Tag {
    /// The tag of the record `uid` at `version`.
    #[must_use]
    pub fn new(uid: impl std::fmt::Display, version: impl std::fmt::Display) -> Self {
        Self(format!("{uid}::{version}"))
    }

    /// The tag as an `ETag` value, quoted and with no weakness indicator.
    #[must_use]
    pub fn header(&self) -> Option<HeaderValue> {
        HeaderValue::from_str(&format!("\"{}\"", self.0)).ok()
    }

    /// Whether `If-Match` in `headers` names this tag, by the strong
    /// comparison of RFC 9110 §8.8.3.2: a weak tag never matches.
    ///
    /// # Errors
    ///
    /// [`proc::IF_MATCH`] when `headers` carry no `If-Match`,
    /// [`proc::REQUEST`] when it is `*` or does not read as a list of
    /// entity tags, and [`proc::STALE`] with this tag as `ETag` when no
    /// tag of the list matches.
    pub fn check(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let tags = if_match(headers)?;
        if tags.iter().any(|tag| tag == &self.0) {
            Ok(())
        } else {
            Err(
                ApiError::new(proc::STALE, "the record changed since it was read")
                    .tagged(self.header()),
            )
        }
    }
}

/// The strong tags `If-Match` names, their weak ones left out.
///
/// # Errors
///
/// As [`Tag::check`].
pub fn if_match(headers: &HeaderMap) -> Result<Vec<String>, ApiError> {
    let mut values = headers.get_all(header::IF_MATCH).iter().peekable();
    if values.peek().is_none() {
        return Err(ApiError::new(
            proc::IF_MATCH,
            "a change names the record's entity tag in If-Match",
        ));
    }
    let unread = || {
        ApiError::new(
            proc::REQUEST,
            "If-Match is not a list of the entity tags a read answered",
        )
    };
    let mut strong = Vec::new();
    for value in values {
        let text = value.to_str().map_err(|_not_text| unread())?;
        for member in text.split(',').map(str::trim) {
            if member == "*" {
                return Err(unread());
            }
            // NOTE: RFC 9110 §8.8.3.2: under the strong comparison If-Match requires, a weak tag matches nothing.
            if member.starts_with("W/") {
                continue;
            }
            let opaque = member
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
                .filter(|opaque| !opaque.contains('"'))
                .ok_or_else(unread)?;
            strong.push(opaque.to_owned());
        }
    }
    Ok(strong)
}

/// The rows a listing answers when the request names no `fetch`; no
/// specification fixes the cap: our own design.
pub const DEFAULT_FETCH: usize = 50;

/// The page `offset` and `fetch` ask for.
///
/// ITS-REST Query API, "Common Headers and Query Parameters": `offset` is
/// the 0-based row to start from, default 0, and `fetch` the number of
/// rows, [`DEFAULT_FETCH`] when the request names none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// The first row.
    pub offset: usize,
    /// The most rows.
    pub fetch: usize,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            offset: 0,
            fetch: DEFAULT_FETCH,
        }
    }
}

impl Page {
    /// The page a request's query string asks for; parameters other than
    /// `offset` and `fetch` are left to the route.
    ///
    /// # Errors
    ///
    /// [`proc::REQUEST`] when `offset` or `fetch` is not a non-negative
    /// integer.
    pub fn of(query: Option<&str>) -> Result<Self, ApiError> {
        let mut page = Self::default();
        for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            let number = || {
                value.parse::<usize>().map_err(|_not_a_count| {
                    ApiError::new(proc::REQUEST, "offset and fetch are non-negative integers")
                })
            };
            match name.as_ref() {
                "offset" => page.offset = number()?,
                "fetch" => page.fetch = number()?,
                _ => {}
            }
        }
        Ok(page)
    }

    /// The page as the store's statements apply it.
    #[must_use]
    pub fn window(self) -> Window {
        Window::new(self.offset, self.fetch)
    }

    /// The rows of `rows` this page holds, for a listing whose rows the
    /// caller's CDR decides on after the read.
    #[must_use]
    pub fn apply<T>(self, rows: Vec<T>) -> Vec<T> {
        rows.into_iter()
            .skip(self.offset)
            .take(self.fetch)
            .collect()
    }
}

/// Reads the sort of `query`, the list's default when it names none.
///
/// # Errors
///
/// [`proc::REQUEST`] for a key outside the list's set, an order that names
/// no direction, or either named twice.
pub fn sorted<K: Key>(query: Option<&str>) -> Result<Sort<K>, ApiError> {
    let (mut key, mut order) = (None, None);
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        let slot = match name.as_ref() {
            sort::SORT => &mut key,
            sort::ORDER => &mut order,
            _ => continue,
        };
        if slot.replace(value).is_some() {
            return Err(ApiError::new(
                proc::REQUEST,
                format!("{name} is named once"),
            ));
        }
    }
    Sort::read(key.as_deref(), order.as_deref())
        .map_err(|error| ApiError::new(proc::REQUEST, error.to_string()))
}

/// Refuses an `openehr-audit-details` header that names a committer: on
/// FerroTASK's own records the actor is always the caller (PROC 2.0.0
/// draft, "REST binding (ITS)", rule R10).
///
/// # Errors
///
/// [`proc::REQUEST`] when the header names a committer.
pub fn no_committer(headers: &HeaderMap) -> Result<(), ApiError> {
    let names_committer = headers
        .get_all("openehr-audit-details")
        .iter()
        .any(|value| {
            value
                .to_str()
                .map_or(true, |text| text.contains("committer"))
        });
    if names_committer {
        return Err(ApiError::new(
            proc::REQUEST,
            "the committer is the caller; openehr-audit-details names none",
        ));
    }
    Ok(())
}

/// The reason a change records: its `openehr-audit-details` description.
///
/// ITS-REST Overview, "openehr-version and openehr-audit-details": clients
/// "MAY supply values for the `AUDIT_DETAILS` attributes", `description`
/// among them, which the header carries as `description.value`.
///
/// # Errors
///
/// [`proc::REQUEST`] when the header names no description.
pub fn audit_description(headers: &HeaderMap) -> Result<String, ApiError> {
    const KEY: &str = "description.value=\"";
    headers
        .get_all("openehr-audit-details")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|text| {
            let start = text.find(KEY)?.checked_add(KEY.len())?;
            let rest = text.get(start..)?;
            rest.find('"')
                .and_then(|end| rest.get(..end))
                .map(str::to_owned)
        })
        .filter(|reason| !reason.trim().is_empty())
        .ok_or_else(|| {
            ApiError::new(
                proc::REQUEST,
                "the change records its reason in openehr-audit-details description.value",
            )
        })
}

/// Reads `body` as the JSON of `T`.
///
/// # Errors
///
/// [`proc::REQUEST`] when it does not read.
pub fn json<T: DeserializeOwned>(body: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|error| {
        ApiError::new(proc::REQUEST, "the body is not what this route reads").detail(format!(
            "line {} column {}",
            error.line(),
            error.column()
        ))
    })
}

/// The answer of a `GET` of a record: `200`, the record and its tag.
pub fn read(body: &impl Serialize, tag: Option<&Tag>) -> Response {
    let mut response = (StatusCode::OK, Json(body)).into_response();
    if let Some(value) = tag.and_then(Tag::header) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response
}

/// What a creating request made: where it is, the tag of the record it
/// changed or made, and its two bodies.
#[derive(Debug)]
pub struct Created<I, R> {
    /// The path of what was made, below `{base}`.
    pub location: String,
    /// The tag of the record answered.
    pub tag: Option<Tag>,
    /// The body under `return=identifier`.
    pub identifier: I,
    /// The body under `return=representation`.
    pub representation: R,
}

impl<I: Serialize, R: Serialize> Created<I, R> {
    /// The `201` answer `prefer` asks for, with `Location` and `ETag`.
    pub fn answer(self, prefer: Prefer) -> Response {
        self.answer_with(StatusCode::CREATED, prefer)
    }

    /// The answer with `status`, `Location` only when it is `201`
    /// (ITS-REST Overview, "Location").
    pub fn answer_with(self, status: StatusCode, prefer: Prefer) -> Response {
        let mut response = match prefer.answer {
            Return::Minimal => status.into_response(),
            Return::Identifier => (status, Json(self.identifier)).into_response(),
            Return::Representation => (status, Json(self.representation)).into_response(),
        };
        let headers = response.headers_mut();
        if status == StatusCode::CREATED
            && let Ok(location) =
                HeaderValue::from_str(&format!("{}{}", crate::api::BASE, self.location))
        {
            headers.insert(header::LOCATION, location);
        }
        if let Some(value) = self.tag.as_ref().and_then(Tag::header) {
            headers.insert(header::ETAG, value);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use http::{HeaderMap, HeaderValue, StatusCode};

    use super::{
        DEFAULT_FETCH, Page, Prefer, Return, Tag, audit_description, if_match, no_committer,
    };

    fn headers(name: &'static str, value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(name, HeaderValue::from_static(value));
        headers
    }

    #[test]
    fn minimal_is_the_default_and_the_first_return_counts() {
        assert_eq!(Prefer::default(), Prefer::of(&HeaderMap::new()));
        let prefer = Prefer::of(&headers(
            "prefer",
            "return=representation, resolve_refs, return=minimal",
        ));
        assert_eq!(Return::Representation, prefer.answer);
        assert!(prefer.resolve_refs);
        assert_eq!(
            Return::Identifier,
            Prefer::of(&headers("prefer", "handling=strict, return=identifier")).answer
        );
    }

    #[test]
    fn a_missing_if_match_is_400_and_a_stale_one_412_with_the_current_tag() {
        let tag = Tag::new("7c4d", 3);
        let missing = tag.check(&HeaderMap::new()).unwrap_err();
        assert_eq!(StatusCode::BAD_REQUEST, missing.status());
        assert_eq!("P-IF-MATCH", missing.codes()[0].code());
        let stale = tag.check(&headers("if-match", "\"7c4d::2\"")).unwrap_err();
        assert_eq!(StatusCode::PRECONDITION_FAILED, stale.status());
        assert!(
            tag.check(&headers("if-match", "\"x::1\", \"7c4d::3\""))
                .is_ok()
        );
    }

    #[test]
    fn a_weak_tag_never_matches_under_the_strong_comparison() {
        let tag = Tag::new("7c4d", 3);
        let weak = tag
            .check(&headers("if-match", "W/\"7c4d::3\""))
            .unwrap_err();
        assert_eq!(StatusCode::PRECONDITION_FAILED, weak.status());
    }

    #[test]
    fn a_star_or_an_unquoted_tag_is_not_read() {
        for value in ["*", "7c4d::3", "\"7c4d::3"] {
            let refused = if_match(&headers("if-match", value)).unwrap_err();
            assert_eq!(StatusCode::BAD_REQUEST, refused.status(), "{value}");
            assert_eq!("P-REQUEST", refused.codes()[0].code(), "{value}");
        }
    }

    #[test]
    fn the_tag_is_strong() {
        assert_eq!(
            Some(HeaderValue::from_static("\"7c4d::3\"")),
            Tag::new("7c4d", 3).header()
        );
    }

    #[test]
    fn offset_and_fetch_page_the_rows() {
        let page = Page::of(Some("from_sequence=2&offset=1&fetch=2")).unwrap();
        assert_eq!(vec![2, 3], page.apply(vec![1, 2, 3, 4]));
        assert_eq!(vec![1, 2], Page::of(None).unwrap().apply(vec![1, 2]));
        let rows: Vec<usize> = (0..DEFAULT_FETCH + 5).collect();
        assert_eq!(
            DEFAULT_FETCH,
            Page::of(None).unwrap().apply(rows).len(),
            "a request without fetch answers at most the default cap"
        );
        assert!(Page::of(Some("fetch=-1")).is_err());
    }

    #[test]
    fn a_percent_encoded_paging_name_is_read_decoded() {
        assert_eq!(
            Page {
                offset: 3,
                fetch: 4
            },
            Page::of(Some("off%73et=3&f%65tch=4")).unwrap()
        );
    }

    #[test]
    fn a_committer_in_the_audit_details_is_refused() {
        assert!(no_committer(&HeaderMap::new()).is_ok());
        let refused = no_committer(&headers(
            "openehr-audit-details",
            "committer.name=\"someone\"",
        ))
        .unwrap_err();
        assert_eq!(StatusCode::BAD_REQUEST, refused.status());
        assert!(
            no_committer(&headers(
                "openehr-audit-details",
                "description.value=\"note\""
            ))
            .is_ok()
        );
    }

    #[test]
    fn the_reason_is_the_audit_details_description() {
        let reason = audit_description(&headers(
            "openehr-audit-details",
            "change_type.code_string=\"251\", description.value=\"recall of lot 7\"",
        ))
        .unwrap();
        assert_eq!("recall of lot 7", reason);
        assert!(audit_description(&HeaderMap::new()).is_err());
        assert!(
            audit_description(&headers("openehr-audit-details", "description.value=\" \""))
                .is_err()
        );
    }
}
