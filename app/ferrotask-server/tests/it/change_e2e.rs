// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The change lane against PostgreSQL and a stub of the reference CDR's
//! change feed (`docs/architecture.md` section 9.3): a round reads after
//! FerroTASK's own position, applies the page with the position, then
//! acknowledges it; a `404` and a `410` stop the round and are reported; an
//! acknowledgement the CDR refuses fails the round and leaves the position
//! moved; after a restore the reader scans in safe mode, then reads the lost
//! window again and acknowledges nothing below the floor above the CDR's
//! cursor. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

use std::sync::Arc;

use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::change::FeedDomain;
use ferrotask_server::change::{ChangeLane, Round, Stopped};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::watch::Watches;
use ferrotask_store::feed::{self, Position};
use ferrotask_store::seal::{LookupKey, LookupKeys};
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::cdr::one_try_config;
use crate::settings_e2e::{Stores, admitted, stores};

pub(crate) const READ: &str = "/extensions/v1/admin/outbox/ferrotask";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// Mounts the stub token endpoint that issues the service identity's
/// client credentials token.
async fn token_endpoint(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"access_token":"service-token","token_type":"Bearer","expires_in":300}"#,
            "application/json",
        ))
        .mount(server)
        .await;
}

/// The service identity's adapter at `server`, with its token endpoint.
async fn cdr(server: &MockServer) -> ServiceCdr {
    token_endpoint(server).await;
    let config = one_try_config();
    let endpoint = Endpoint::Token(url::Url::parse(&format!("{}/token", server.uri())).unwrap());
    let token = ServiceToken::new(ClientCredentials::new(
        endpoint,
        "ferrotask".to_owned(),
        "test-secret".to_owned().into(),
    ))
    .unwrap();
    let url = url::Url::parse(&format!("{}/openehr/v1", server.uri())).unwrap();
    ServiceCdr::new(&config, move || Some(url.clone()), token).unwrap()
}

async fn lane(stores: &Stores, server: &MockServer) -> (ChangeLane<Watches>, ItsRestFeed) {
    let cdr = cdr(server).await;
    let feed = ItsRestFeed::new(cdr.cdr().clone(), Reader::new("ferrotask").unwrap());
    let lane = ChangeLane::with_cdr(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        stores.lane(&stores.application),
        cdr.into_cdr(),
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
        crate::access::recorder(&crate::access::memory().0),
    );
    (lane, feed)
}

pub(crate) fn page(seqs: &[u64]) -> String {
    let events: Vec<String> = seqs
        .iter()
        .map(|seq| {
            format!(
                r#"{{"seq":{seq},"contribution_id":"c{seq}","ehr_id":"8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b","committed_at":"2026-11-02T09:15:00Z","versions":[{{"vo_id":"v{seq}","kind":"COMPOSITION","sys_version":1,"version_tree_id":"1","change_type":"249","template_id":"vital_signs.v1"}}]}}"#
            )
        })
        .collect();
    format!(
        r#"{{"reader":"ferrotask","events":[{}]}}"#,
        events.join(",")
    )
}

/// The CDR's store of the change poll's query, to be answered.
fn stores_query() -> wiremock::MockBuilder {
    Mock::given(method("PUT")).and(path(
        "/openehr/v1/definition/query/eu.ferrotask::changes_since/1.0.0",
    ))
}

/// A run of the stored query, answered with the result set of `row`.
fn runs(row: &str) -> Mock {
    Mock::given(method("POST"))
        .and(path(RUN))
        .respond_with(ResponseTemplate::new(200).set_body_raw(result_set(row), "application/json"))
}

/// What a mocked read asks of its `after` parameter.
#[derive(Clone, Copy)]
enum After {
    /// Any value or none.
    Any,
    /// No `after`: the read from the reader's position.
    Missing,
    /// This sequence.
    Seq(&'static str),
}

/// A read of the change feed in `domain` (any when `None`) with `after`,
/// answered with the page of `seqs`.
fn read(domain: Option<&str>, after: After, seqs: &[u64]) -> Mock {
    let mut read = Mock::given(method("GET")).and(path(READ));
    if let Some(domain) = domain {
        read = read.and(query_param("domain", domain));
    }
    read = match after {
        After::Any => read,
        After::Missing => read.and(query_param_is_missing("after")),
        After::Seq(seq) => read.and(query_param("after", seq)),
    };
    read.respond_with(ResponseTemplate::new(200).set_body_raw(page(seqs), "application/json"))
}

/// An acknowledgement of the change feed, answered with `status`.
fn ack(status: u16) -> Mock {
    Mock::given(method("POST"))
        .and(path(format!("{READ}/ack")))
        .respond_with(ResponseTemplate::new(status))
}

#[tokio::test]
async fn a_round_applies_after_the_position_then_acknowledges() {
    if !admitted("a_round_applies_after_the_position_then_acknowledges") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    read(Some("clinical"), After::Missing, &[1, 2])
        .expect(1)
        .mount(&server)
        .await;
    read(None, After::Seq("2"), &[]).mount(&server).await;
    ack(204).expect(1).mount(&server).await;
    let (lane, source) = lane(&stores, &server).await;
    let round = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(
        round,
        Round {
            applied: 2,
            acknowledged: Some(2),
            stopped: None,
            unpositioned: false,
        }
    );
    assert_eq!(
        feed::position(stores.application.pool(), FeedDomain::Clinical)
            .await
            .unwrap(),
        Position {
            processed: Some(2),
            acknowledged: Some(2),
            ..Position::default()
        }
    );
}

#[tokio::test]
async fn a_404_and_a_410_stop_the_round() {
    if !admitted("a_404_and_a_410_stop_the_round") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(READ))
        .and(query_param("domain", "party"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(READ))
        .and(query_param("domain", "clinical"))
        .respond_with(ResponseTemplate::new(410).set_body_raw(
            r#"{"status":410,"detail":"pruned","oldest_seq":100}"#,
            "application/problem+json",
        ))
        .mount(&server)
        .await;
    let (lane, source) = lane(&stores, &server).await;
    let party = lane.round(&source, FeedDomain::Party).await.unwrap();
    assert_eq!(party.stopped, Some(Stopped::Unavailable));
    let clinical = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(
        clinical.stopped,
        Some(Stopped::Pruned {
            oldest_seq: Some(100)
        })
    );
    assert_eq!(
        feed::position(stores.application.pool(), FeedDomain::Clinical)
            .await
            .unwrap(),
        Position::default(),
        "nothing moves"
    );
}

#[tokio::test]
async fn a_refused_acknowledgement_fails_the_round_and_leaves_the_position_moved() {
    if !admitted("a_refused_acknowledgement_fails_the_round_and_leaves_the_position_moved") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    read(None, After::Missing, &[7]).mount(&server).await;
    read(None, After::Seq("7"), &[]).mount(&server).await;
    ack(409).mount(&server).await;
    let (lane, source) = lane(&stores, &server).await;
    let refused = lane.round(&source, FeedDomain::Clinical).await;
    assert!(
        refused.is_err(),
        "a 409 is a failure: the floor keeps every acknowledgement above the cursor"
    );
    assert_eq!(
        feed::position(stores.application.pool(), FeedDomain::Clinical)
            .await
            .unwrap(),
        Position {
            processed: Some(7),
            acknowledged: None,
            ..Position::default()
        }
    );
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn after_a_restore_the_reader_scans_then_acknowledges_only_above_the_floor() {
    if !admitted("after_a_restore_the_reader_scans_then_acknowledges_only_above_the_floor") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    let (lane, source) = lane(&stores, &server).await;
    let pool = stores.application.pool();
    // The restored position is 5; the CDR's cursor stood at 7 before the
    // restore, so a read after the cursor serves 8 first.
    read(Some("clinical"), After::Seq("5"), &[6, 7])
        .mount(&server)
        .await;
    read(None, After::Seq("7"), &[8]).mount(&server).await;
    read(None, After::Seq("8"), &[]).mount(&server).await;
    read(Some("clinical"), After::Missing, &[8])
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{READ}/ack")))
        .and(wiremock::matchers::body_partial_json(
            serde_json::json!({ "last_seq": 8 }),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    ack(409).expect(0).mount(&server).await;
    sqlx::query("INSERT INTO feed_position (feed_domain, processed_seq, acknowledged_seq) VALUES ('clinical', 5, 5)")
        .execute(stores.owner.pool())
        .await
        .unwrap();
    ferrotask_store::journal::safe_mode::enter_safe_mode(
        pool,
        stores.lane(&stores.application).signer(),
        None,
    )
    .await
    .unwrap();

    let scanned = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(scanned.acknowledged, None, "safe mode acknowledges nothing");
    let position = feed::position(pool, FeedDomain::Clinical).await.unwrap();
    assert_eq!((Some(5), Some(8)), (position.processed, position.scanned));

    sqlx::query(
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, lifted_by, lifted_at) \
         VALUES ('lifted', 99, decode(repeat('a2', 32), 'hex'), 'admin', clock_timestamp())",
    )
    .execute(stores.owner.pool())
    .await
    .unwrap();
    let replayed = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(
        replayed.applied, 3,
        "the lost window is read again from the restored position"
    );
    assert_eq!(replayed.acknowledged, Some(8), "only at or above the floor");
    assert!(
        !replayed.unpositioned,
        "the CDR read from the restored position"
    );
    let position = feed::position(pool, FeedDomain::Clinical).await.unwrap();
    assert_eq!(
        (Some(8), Some(8), None, false),
        (
            position.processed,
            position.acknowledged,
            position.ack_floor,
            position.floor_pending
        )
    );
}

#[tokio::test]
async fn after_a_restore_a_cdr_that_serves_only_after_its_cursor_is_found_unpositioned() {
    if !admitted("after_a_restore_a_cdr_that_serves_only_after_its_cursor_is_found_unpositioned") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    let (lane, source) = lane(&stores, &server).await;
    let pool = stores.application.pool();
    // The restored position is 5 and the CDR's cursor stood at 7: this CDR
    // ignores the position and serves 8 first, whatever it is asked.
    read(Some("clinical"), After::Seq("8"), &[])
        .mount(&server)
        .await;
    read(Some("clinical"), After::Any, &[8])
        .mount(&server)
        .await;
    ack(204).mount(&server).await;
    sqlx::query("INSERT INTO feed_position (feed_domain, processed_seq, acknowledged_seq) VALUES ('clinical', 5, 5)")
        .execute(stores.owner.pool())
        .await
        .unwrap();
    ferrotask_store::journal::safe_mode::enter_safe_mode(
        pool,
        stores.lane(&stores.application).signer(),
        None,
    )
    .await
    .unwrap();
    lane.round(&source, FeedDomain::Clinical).await.unwrap();
    sqlx::query(
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, lifted_by, lifted_at) \
         VALUES ('lifted', 99, decode(repeat('a2', 32), 'hex'), 'admin', clock_timestamp())",
    )
    .execute(stores.owner.pool())
    .await
    .unwrap();
    let after = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert!(
        after.unpositioned,
        "the read after 5 began at the floor 8, so 6 and 7 come only from the poll"
    );
}

/// The change query's run path on the stub.
pub(crate) const RUN: &str = "/openehr/v1/query/eu.ferrotask::changes_since/1.0.0";

pub(crate) fn result_set(rows: &str) -> String {
    format!(
        r#"{{"meta":{{"_type":"RESULTSET","_schema_version":"1.0.0"}},"columns":[{{"name":"ehr_id"}},{{"name":"contribution_id"}},{{"name":"committed_at"}},{{"name":"version_uid"}},{{"name":"change_type"}},{{"name":"template_id"}}],"rows":[{rows}]}}"#
    )
}

#[tokio::test]
async fn a_poll_registers_its_query_runs_it_from_the_position_and_moves_it() {
    if !admitted("a_poll_registers_its_query_runs_it_from_the_position_and_moves_it") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    stores_query()
        .and(query_param("query_type", "AQL"))
        .and(wiremock::matchers::body_string(
            ferrotask_engine::change::poll::AQL,
        ))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    runs(r#"["8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b","c1","2099-01-01T00:00:00Z","v1::sys::1","249","vital_signs.v1"]"#)
        .mount(&server)
        .await;
    let (lane, _source) = lane(&stores, &server).await;
    let polled = lane.poll().await.unwrap();
    assert_eq!(polled.applied, 1);
    assert_eq!(
        polled.since,
        Some("2099-01-01T00:00:00Z".parse().unwrap()),
        "the position moves to the page's latest commit"
    );
    let again = lane.poll().await.unwrap();
    assert_eq!(
        again.applied, 1,
        "the commit at the position comes again: at least once"
    );
}

// NOTE: docs/architecture.md section 25.6: every replica's poll shares the deployment's
// poll_in_flight slots, so a poll that finds them held sends no query.
#[tokio::test]
async fn a_poll_never_runs_a_query_beyond_the_deployment_s_in_flight_bound() {
    if !admitted("a_poll_never_runs_a_query_beyond_the_deployment_s_in_flight_bound") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    stores_query()
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    runs(r#"["8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b","c1","2099-01-01T00:00:00Z","v1::sys::1","249","vital_signs.v1"]"#)
        .mount(&server)
        .await;
    let (lane, _source) = lane(&stores, &server).await;
    // The lane's settings are unserved, so the schema's default bound is in force.
    let bound = ferrotask_operator_api::settings::schema::Cdr::default().poll_in_flight;
    let replicas = sqlx::postgres::PgPoolOptions::new()
        .max_connections(bound)
        .connect_with((*stores.owner.pool().connect_options()).clone())
        .await
        .unwrap();
    let mut held = Vec::new();
    for _ in 0..bound {
        held.push(
            ferrotask_store::poll::slot(&replicas, bound)
                .await
                .unwrap()
                .expect("a slot is free"),
        );
    }
    let polled = lane.poll().await.unwrap();
    assert!(polled.slots_full, "every slot is held by another replica");
    assert_eq!(0, polled.applied);
    let runs = |requests: &[wiremock::Request]| {
        requests
            .iter()
            .filter(|request| request.url.path() == RUN)
            .count()
    };
    assert_eq!(
        0,
        runs(&server.received_requests().await.unwrap()),
        "no query beyond the bound"
    );
    for slot in held {
        slot.release().await.unwrap();
    }
    let polled = lane.poll().await.unwrap();
    assert!(!polled.slots_full);
    assert_eq!(1, polled.applied, "a freed slot lets the next poll run");
}

#[tokio::test]
async fn an_assurance_refusal_applies_nothing_and_is_reported_until_a_round_passes() {
    use ferrotask_server::change::health::AssuranceRefusal;

    if !admitted("an_assurance_refusal_applies_nothing_and_is_reported_until_a_round_passes") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    let refusal = AssuranceRefusal::default();
    let (lane, _source) = lane(&stores, &server).await;
    Mock::given(wiremock::matchers::path_regex("^/openehr/"))
        .respond_with(ResponseTemplate::new(401).insert_header(
            "www-authenticate",
            r#"Bearer realm="ferroehr", error="insufficient_user_authentication""#,
        ))
        .mount(&server)
        .await;
    let lane = lane.reporting(refusal.clone());
    let before = ferrotask_store::poll::since(stores.application.pool())
        .await
        .unwrap();
    let ticked = lane.tick().await;
    assert!(ticked.failed && ticked.assurance_refused, "{ticked:?}");
    let refused = refusal.last().expect("the refusal is recorded");
    assert_eq!(http::StatusCode::UNAUTHORIZED, refused.status);
    assert!(!refused.request_id.is_empty(), "the request id is named");
    assert_eq!(
        before,
        ferrotask_store::poll::since(stores.application.pool())
            .await
            .unwrap(),
        "the poll position does not move"
    );
    server.reset().await;
    token_endpoint(&server).await;
    stores_query()
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(RUN))
        .respond_with(ResponseTemplate::new(200).set_body_raw(result_set(""), "application/json"))
        .mount(&server)
        .await;
    let ticked = lane.tick().await;
    assert!(!ticked.failed, "{ticked:?}");
    assert_eq!(None, refusal.last(), "a passing round clears it");
}
