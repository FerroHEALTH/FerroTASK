// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reference CDR's change feed, an extension of that CDR
//! (`docs/architecture.md` section 9.3).
//!
//! ITS-REST 1.1.0 defines no change feed. The reference CDR serves the
//! events of its transactional outbox to a reader a `read_change_feed`
//! grant names: `GET {rest_root}/extensions/v1/admin/outbox/{reader}` reads
//! after the reader's cursor, or after `after`, and moves nothing; `POST
//! …/{reader}/ack` takes `{"last_seq": n}` and moves the cursor (FerroEHR
//! book, `beyond-core/outbox-feed.md`). Both routes need the scope
//! `__ferroehr.outbox` and, with the CDR's `[authz.rbac]`, its admin role.
//! A `404` means no grant in force names the reader, which here means the
//! deployment polls instead. A `410` means the CDR pruned events after the
//! position. No specification governs this: our own design over the
//! reference CDR's extension.

use http::{HeaderValue, Method, StatusCode};
use openehr_its::rest::client::{CallOptions, ClientError, Request};

use ferrotask_engine::cdr::{ContributionUid, EhrId};
use ferrotask_engine::change::{
    ChangeEvent, ChangeFeed, ChangedVersion, EventKind, FeedDomain, FeedRead,
};

use crate::adapter::{ItsRestCdr, failure};
use crate::error::{CdrError, Operation, Refusal, RequestId};
use crate::existence::extensions_base;

/// The most events one read asks for, the CDR's own bound.
pub const MAX_LIMIT: u32 = 1000;

/// The correlation header every call carries.
const REQUEST_ID: &str = "x-request-id";

/// A reader name the CDR's grant admits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader(String);

impl Reader {
    /// Takes `name`, which matches `^[a-z][a-z0-9-]{0,62}$` (the reference
    /// CDR's reader pattern).
    ///
    /// # Errors
    ///
    /// Returns [`CdrError::Request`] for a name outside the pattern.
    pub fn new(name: &str) -> Result<Self, CdrError> {
        let valid = name.len() <= 63
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if valid {
            Ok(Self(name.to_owned()))
        } else {
            Err(CdrError::Request {
                operation: Operation::FeedRead,
                reason: "the reader name is outside ^[a-z][a-z0-9-]{0,62}$",
            })
        }
    }

    /// Returns the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The change feed of the CDR an [`ItsRestCdr`] reaches, read as `reader`.
#[derive(Debug, Clone)]
pub struct ItsRestFeed {
    cdr: ItsRestCdr,
    reader: Reader,
}

impl ItsRestFeed {
    /// Reads the feed of `cdr` as `reader`, under the identity `cdr` acts
    /// for.
    #[must_use]
    pub fn new(cdr: ItsRestCdr, reader: Reader) -> Self {
        Self { cdr, reader }
    }

    async fn call(
        &self,
        operation: Operation,
        build: impl Fn() -> Request,
    ) -> Result<(openehr_its::rest::client::Answer, RequestId), CdrError> {
        let client = self
            .cdr
            .client_at(extensions_base(&self.cdr.base_url()?)?)?;
        let request_id = RequestId::random();
        let options = CallOptions::default()
            .with_header(REQUEST_ID, request_id.as_str())
            .map_err(|_header| CdrError::Request {
                operation,
                reason: "the request id is not a header value",
            })?;
        let request = || {
            let mut request = build();
            request.apply_options(&options);
            request
        };
        let answer = match client.execute(request()).await {
            Err(ClientError::Unauthorized { .. }) => client.execute(request()).await,
            answered => answered,
        }
        .map_err(|source| failure(operation, &request_id, source))?;
        Ok((answer, request_id))
    }

    fn path(&self, ack: bool) -> String {
        let suffix = if ack { "/ack" } else { "" };
        format!("/admin/outbox/{}{suffix}", self.reader.as_str())
    }
}

fn refused(operation: Operation, status: StatusCode, request_id: RequestId) -> CdrError {
    let class = match status {
        StatusCode::BAD_REQUEST => Refusal::Malformed,
        StatusCode::UNAUTHORIZED => Refusal::Unauthorized,
        StatusCode::FORBIDDEN => Refusal::Forbidden,
        StatusCode::CONFLICT => Refusal::Conflict,
        _ => Refusal::Undocumented,
    };
    CdrError::Refused {
        operation,
        status,
        class,
        request_id,
    }
}

/// One versioned object of an event envelope.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WireVersion {
    #[serde(default)]
    vo_id: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    sys_version: Option<u64>,
    #[serde(default)]
    version_tree_id: Option<String>,
    change_type: String,
    #[serde(default)]
    template_id: Option<String>,
}

/// One event envelope.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WireEvent {
    seq: u64,
    #[serde(default)]
    event: Option<String>,
    #[serde(default)]
    contribution_id: Option<String>,
    ehr_id: Option<String>,
    #[serde(default)]
    vo_id: Option<String>,
    #[serde(default)]
    committed_at: Option<String>,
    versions: Vec<WireVersion>,
}

/// A feed page.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePage {
    reader: String,
    events: Vec<WireEvent>,
}

/// The acknowledgement body.
#[derive(serde::Serialize)]
struct Ack {
    last_seq: u64,
}

/// The member of the `410` problem a `Prefer: return=representation` read
/// asks for; the problem's other members are not read.
#[derive(serde::Deserialize)]
struct Pruned {
    oldest_seq: Option<u64>,
}

/// Reads one envelope of `domain`; `None` for an event of another shape.
fn event(domain: FeedDomain, wire: WireEvent) -> Option<ChangeEvent> {
    let kind = match wire.event.as_deref() {
        None => EventKind::Commit,
        Some("erase") => EventKind::Erase,
        Some(_) => return None,
    };
    // NOTE: FerroEHR book, "The event envelope": an erasure tombstone has no
    // contribution and no commit instant, and every commit has both.
    // NOTE: FerroEHR `service/admin/delete.rs`: only a party's tombstone names the party's vo_id, and only a commit names each version's.
    let shaped = match kind {
        EventKind::Commit => {
            wire.contribution_id.is_some() && wire.committed_at.is_some() && wire.vo_id.is_none()
        }
        EventKind::Erase => {
            wire.contribution_id.is_none()
                && wire.committed_at.is_none()
                && (wire.vo_id.is_some() == (domain == FeedDomain::Party))
        }
    };
    if !shaped {
        return None;
    }
    let versions = wire
        .versions
        .into_iter()
        .map(|v| {
            let erase = v.change_type == "erase";
            let complete = v.vo_id.is_some()
                && v.kind.is_some()
                && v.sys_version.is_some()
                && v.version_tree_id.is_some();
            ((kind == EventKind::Erase) == erase && (erase || complete)).then(|| ChangedVersion {
                vo_id: v.vo_id,
                kind: v.kind.unwrap_or_default(),
                template_id: v.template_id,
                change_type: v.change_type,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(ChangeEvent {
        domain,
        seq: Some(wire.seq),
        kind,
        ehr_id: wire.ehr_id.map(EhrId::new),
        contribution: wire.contribution_id.map(ContributionUid::new),
        committed_at: wire.committed_at,
        versions,
    })
}

/// Reads a page of `domain` for `reader`; `None` for a page of another
/// shape, another reader's, or out of `seq` order.
fn page(body: &[u8], domain: FeedDomain, reader: &Reader) -> Option<Vec<ChangeEvent>> {
    let page: WirePage = serde_json::from_slice(body).ok()?;
    if page.reader != reader.as_str() {
        return None;
    }
    let events = page
        .events
        .into_iter()
        .map(|wire| event(domain, wire))
        .collect::<Option<Vec<_>>>()?;
    let ordered = events.windows(2).all(|pair| match pair {
        [a, b] => a.seq < b.seq,
        _ => true,
    });
    ordered.then_some(events)
}

impl ChangeFeed for ItsRestFeed {
    type Error = CdrError;

    async fn read(
        &self,
        domain: FeedDomain,
        after: Option<u64>,
        limit: u32,
    ) -> Result<FeedRead, CdrError> {
        let operation = Operation::FeedRead;
        if limit == 0 || limit > MAX_LIMIT {
            return Err(CdrError::Request {
                operation,
                reason: "a feed read asks for 1 to 1000 events",
            });
        }
        let path = self.path(false);
        let (answer, request_id) = self
            .call(operation, || {
                let mut request = Request::new(Method::GET, path.clone());
                request.query("domain", domain.as_str());
                request.query("limit", limit);
                if let Some(after) = after {
                    request.query("after", after);
                }
                request
                    .headers_mut()
                    .insert("prefer", HeaderValue::from_static("return=representation"));
                request
            })
            .await?;
        let status = answer.status();
        match status {
            StatusCode::OK => page(answer.body(), domain, &self.reader)
                .map(FeedRead::Page)
                .ok_or(CdrError::Unread {
                    operation,
                    status,
                    request_id,
                }),
            StatusCode::NOT_FOUND => Ok(FeedRead::Unavailable),
            StatusCode::GONE => serde_json::from_slice::<Pruned>(answer.body())
                .map(|pruned| FeedRead::Pruned {
                    oldest_seq: pruned.oldest_seq,
                })
                .map_err(|_shape| CdrError::Unread {
                    operation,
                    status,
                    request_id,
                }),
            _ => Err(refused(operation, status, request_id)),
        }
    }

    async fn acknowledge(&self, domain: FeedDomain, last_seq: u64) -> Result<(), CdrError> {
        let operation = Operation::FeedAcknowledge;
        let path = self.path(true);
        let body = serde_json::to_vec(&Ack { last_seq }).map_err(|_encode| CdrError::Request {
            operation,
            reason: "the acknowledgement could not be encoded",
        })?;
        let (answer, request_id) = self
            .call(operation, || {
                let mut request = Request::new(Method::POST, path.clone());
                request.query("domain", domain.as_str());
                request.raw_body(
                    body.clone(),
                    Some(HeaderValue::from_static("application/json")),
                );
                request
            })
            .await?;
        let status = answer.status();
        if status == StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(refused(operation, status, request_id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader() -> Reader {
        Reader::new("ferrotask").expect("a reader name")
    }

    #[test]
    fn a_reader_name_follows_the_cdr_pattern() {
        assert!(Reader::new("ferrotask-1").is_ok());
        for bad in ["", "1abc", "Ferrotask", "a_b", &"a".repeat(64)] {
            assert!(Reader::new(bad).is_err(), "{bad:?} is refused");
        }
    }

    #[test]
    fn a_commit_and_an_erasure_read_from_the_documented_envelope() {
        let body = br#"{"reader":"ferrotask","events":[
          {"seq":42,"contribution_id":"c1","ehr_id":"e1","committed_at":"2026-11-02T09:15:00Z",
           "versions":[{"vo_id":"v1","kind":"COMPOSITION","sys_version":3,"version_tree_id":"3","change_type":"251","template_id":"vital_signs.v1"}]},
          {"seq":43,"event":"erase","ehr_id":"e2","versions":[{"kind":"EHR","change_type":"erase"}]}]}"#;
        let events = page(body, FeedDomain::Clinical, &reader()).expect("reads");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, EventKind::Commit);
        assert_eq!(
            events[0].versions[0].template_id.as_deref(),
            Some("vital_signs.v1")
        );
        assert_eq!(events[1].kind, EventKind::Erase);
        assert_eq!(events[1].seq, Some(43));
        assert_eq!(
            events[1].versions[0].vo_id, None,
            "an EHR's tombstone names no object"
        );
    }

    #[test]
    fn the_reference_cdrs_ehr_tombstone_reads() {
        // NOTE: captured from FerroEHR 6.0.0-rc9 after `DELETE /admin/ehr/{ehr_id}`, verbatim.
        let body = br#"{"reader":"ferrotask","events":[{"seq":2,"event":"erase","ehr_id":"01a2651b-e7d2-7371-940f-154caed94a57","versions":[{"kind":"EHR","change_type":"erase"}]}]}"#;
        let events = page(body, FeedDomain::Clinical, &reader()).expect("reads");
        assert_eq!(events[0].kind, EventKind::Erase);
        assert_eq!(
            events[0].ehr_id.as_ref().map(EhrId::as_str),
            Some("01a2651b-e7d2-7371-940f-154caed94a57")
        );
        assert_eq!(events[0].versions[0].kind, "EHR");
        assert_eq!(events[0].versions[0].vo_id, None);
    }

    #[test]
    fn a_party_tombstone_reads_and_an_ehr_tombstone_naming_a_party_does_not() {
        // NOTE: FerroEHR book, beyond-core/outbox-feed.md "The event envelope": a party's tombstone has a null ehr_id and the party's vo_id.
        let party = br#"{"reader":"ferrotask","events":[
          {"seq":7,"event":"erase","ehr_id":null,"vo_id":"p1","versions":[
            {"vo_id":"p1","kind":"PERSON","change_type":"erase"},
            {"vo_id":"r1","kind":"PARTY_RELATIONSHIP","change_type":"erase"}]}]}"#;
        let events = page(party, FeedDomain::Party, &reader()).expect("reads");
        assert_eq!(events[0].kind, EventKind::Erase);
        assert_eq!(events[0].versions.len(), 2);
        assert!(
            page(party, FeedDomain::Clinical, &reader()).is_none(),
            "a clinical tombstone names no party"
        );
    }

    #[test]
    fn a_commit_entry_without_its_vo_id_is_unread() {
        let body = br#"{"reader":"ferrotask","events":[
          {"seq":1,"contribution_id":"c1","ehr_id":"e1","committed_at":"2026-11-02T09:15:00Z",
           "versions":[{"kind":"COMPOSITION","sys_version":1,"version_tree_id":"1","change_type":"249"}]}]}"#;
        assert!(page(body, FeedDomain::Clinical, &reader()).is_none());
    }

    #[test]
    fn a_page_of_another_shape_or_order_is_unread() {
        let unknown = br#"{"reader":"ferrotask","events":[{"seq":1,"contribution_id":"c","ehr_id":"e","committed_at":"t","versions":[],"extra":1}]}"#;
        assert!(
            page(unknown, FeedDomain::Clinical, &reader()).is_none(),
            "an unknown member"
        );
        let other = br#"{"reader":"someone","events":[]}"#;
        assert!(
            page(other, FeedDomain::Clinical, &reader()).is_none(),
            "another reader"
        );
        let backwards = br#"{"reader":"ferrotask","events":[
          {"seq":5,"contribution_id":"c","ehr_id":"e","committed_at":"t","versions":[]},
          {"seq":4,"contribution_id":"c","ehr_id":"e","committed_at":"t","versions":[]}]}"#;
        assert!(
            page(backwards, FeedDomain::Clinical, &reader()).is_none(),
            "out of order"
        );
        let half_erase = br#"{"reader":"ferrotask","events":[{"seq":1,"event":"erase","contribution_id":"c","ehr_id":"e","versions":[]}]}"#;
        assert!(
            page(half_erase, FeedDomain::Clinical, &reader()).is_none(),
            "an erasure with a contribution"
        );
    }
}
