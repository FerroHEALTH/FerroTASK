// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reference CDR's change feed, an extension of that CDR
//! (`docs/architecture.md` section 9.3): the read path and parameters, the
//! page, a `404` read as no feed for the reader, a `410` with the oldest
//! retained `seq`, the acknowledgement body, and refusals that keep no body.

use ferrotask_cdr::error::{Operation, Refusal};
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::change::{ChangeFeed, EventKind, FeedDomain, FeedRead};
use http::StatusCode;
use wiremock::matchers::{
    body_json_string, header, method, path, query_param, query_param_is_missing,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::{EHR, TOKEN, adapter};

/// The feed's read path for the reader on a server whose ITS-REST base is
/// `/openehr/v1`.
const READ: &str = "/extensions/v1/admin/outbox/ferrotask";

fn feed(server: &MockServer) -> ItsRestFeed {
    ItsRestFeed::new(adapter(&server.uri()), Reader::new("ferrotask").unwrap())
}

#[tokio::test]
async fn a_read_asks_after_the_cursor_and_reads_the_page() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(READ))
        .and(query_param("domain", "clinical"))
        .and(query_param("limit", "100"))
        .and(query_param_is_missing("after"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(
                r#"{{"reader":"ferrotask","events":[{{"seq":42,"contribution_id":"0196f1f4-8c3a-7d2e-9b1a-3c5d7e9f1a2b","ehr_id":"{EHR}","committed_at":"2026-11-02T09:15:00.123456Z","versions":[{{"vo_id":"0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f","kind":"COMPOSITION","sys_version":3,"version_tree_id":"3","change_type":"251","template_id":"vital_signs.v1"}}]}}]}}"#
            ),
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let FeedRead::Page(events) = feed(&server)
        .read(FeedDomain::Clinical, None, 100)
        .await
        .unwrap()
    else {
        panic!("a page");
    };
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].seq, Some(42));
    assert_eq!(events[0].kind, EventKind::Commit);
    assert_eq!(
        events[0]
            .ehr_id
            .as_ref()
            .map(ferrotask_engine::cdr::EhrId::as_str),
        Some(EHR)
    );
}

#[tokio::test]
async fn a_replay_names_its_position_and_the_party_domain() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(READ))
        .and(query_param("domain", "party"))
        .and(query_param("after", "40"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(r#"{"reader":"ferrotask","events":[]}"#, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;
    let read = feed(&server)
        .read(FeedDomain::Party, Some(40), 10)
        .await
        .unwrap();
    assert_eq!(read, FeedRead::Page(Vec::new()));
}

#[tokio::test]
async fn a_404_is_a_reader_no_grant_names() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(READ))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let read = feed(&server)
        .read(FeedDomain::Clinical, None, 100)
        .await
        .unwrap();
    assert_eq!(read, FeedRead::Unavailable);
}

#[tokio::test]
async fn a_410_names_the_oldest_retained_seq() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(READ))
        .and(header("prefer", "return=representation"))
        .respond_with(ResponseTemplate::new(410).set_body_raw(
            r#"{"type":"about:blank","title":"Gone","status":410,"detail":"the prune removed rows through seq 99","oldest_seq":100}"#,
            "application/problem+json",
        ))
        .mount(&server)
        .await;
    let read = feed(&server)
        .read(FeedDomain::Clinical, Some(10), 100)
        .await
        .unwrap();
    assert_eq!(
        read,
        FeedRead::Pruned {
            oldest_seq: Some(100)
        }
    );
}

#[tokio::test]
async fn a_403_is_a_refusal_naming_no_body() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(READ))
        .respond_with(ResponseTemplate::new(403).set_body_string(format!("not for {EHR}")))
        .mount(&server)
        .await;
    let error = feed(&server)
        .read(FeedDomain::Clinical, None, 100)
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::FORBIDDEN));
    assert_eq!(error.class(), Some(Refusal::Forbidden));
    assert!(!error.to_string().contains(EHR));
}

#[tokio::test]
async fn a_page_of_another_shape_is_unread() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(READ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"reader":"ferrotask","events":[{"seq":1}]}"#,
            "application/json",
        ))
        .mount(&server)
        .await;
    let error = feed(&server)
        .read(FeedDomain::Clinical, None, 100)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ferrotask_cdr::error::CdrError::Unread {
            operation: Operation::FeedRead,
            ..
        }
    ));
}

#[tokio::test]
async fn a_read_asks_for_one_to_a_thousand_events() {
    let server = MockServer::start().await;
    assert!(
        feed(&server)
            .read(FeedDomain::Clinical, None, 0)
            .await
            .is_err()
    );
    assert!(
        feed(&server)
            .read(FeedDomain::Clinical, None, 1001)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_acknowledgement_posts_the_last_seq() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{READ}/ack")))
        .and(query_param("domain", "clinical"))
        .and(body_json_string(r#"{"last_seq":42}"#))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    feed(&server)
        .acknowledge(FeedDomain::Clinical, 42)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_acknowledgement_below_the_cursor_is_a_conflict() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{READ}/ack")))
        .respond_with(ResponseTemplate::new(409))
        .mount(&server)
        .await;
    let error = feed(&server)
        .acknowledge(FeedDomain::Clinical, 1)
        .await
        .unwrap_err();
    assert_eq!(error.class(), Some(Refusal::Conflict));
}
