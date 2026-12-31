// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One contract test per port operation: the request FerroTASK sends and
//! the answer it reads, in the ITS-REST 1.1.0 shapes.

use std::collections::BTreeMap;

use ferrotask_cdr::error::Refusal;
use ferrotask_engine::cdr::{
    CdrPort, Column, Commit, EhrId, Parameter, Query, QueryRequest, StoredQuery, Subject, Template,
    TemplateId, VersionAt, VersionContent, VersionUid,
};
use http::StatusCode;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::composition::composition::Composition;
use wiremock::matchers::{
    body_partial_json, body_string, header, header_exists, method, path, query_param,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::{EHR, TOKEN, VERSION, adapter};

/// The synthetic composition of the testkit's fixture CDR.
pub(crate) const COMPOSITION: &str = include_str!(
    "../../../../tools/ferrotask-testkit/fixtures/cdr/compositions/7d44b88c-4199-4bad-97dc-d78268e01398/8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1.json"
);

/// The `Ehr` example of the ITS-REST 1.1.0 EHR API.
#[expect(
    clippy::disallowed_types,
    reason = "a stubbed CDR answer is JSON on the wire"
)]
fn ehr_body() -> serde_json::Value {
    serde_json::json!({
        "system_id": { "value": "9624982A-9F42-41A5-9318-AE13D5F5031F" },
        "ehr_id": { "value": EHR },
        "ehr_status": {
            "id": { "_type": "OBJECT_VERSION_ID", "value": "8849182c-82ad-4088-a07f-48ead4180515::openEHRSys.example.com::1" },
            "namespace": "local",
            "type": "EHR_STATUS"
        },
        "ehr_access": {
            "id": { "_type": "OBJECT_VERSION_ID", "value": "59a8d0ac-140e-4feb-b2d6-af99f8e68af8::openEHRSys.example.com::1" },
            "namespace": "local",
            "type": "EHR_ACCESS"
        },
        "time_created": { "value": "2015-01-20T19:30:22.765+01:00" }
    })
}

/// A result set in the shape of the ITS-REST 1.1.0 query API's example.
#[expect(
    clippy::disallowed_types,
    reason = "a stubbed CDR answer is JSON on the wire"
)]
fn result_set() -> serde_json::Value {
    serde_json::json!({
        "meta": { "_type": "RESULTSET", "_schema_version": "1.0.0" },
        "q": "SELECT c/uid/value AS uid FROM EHR e CONTAINS COMPOSITION c",
        "columns": [ { "name": "uid", "path": "/uid/value" }, { "name": "systolic" } ],
        "rows": [ [ VERSION, 120 ], [ VERSION, { "_type": "DV_QUANTITY", "magnitude": 118.5, "units": "mm[Hg]" } ] ]
    })
}

fn composition() -> Composition {
    serde_json::from_str(COMPOSITION).unwrap()
}

/// The fixture composition as the bytes a commit point stores.
fn encoded() -> Box<serde_json::value::RawValue> {
    serde_json::from_str(COMPOSITION).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn committer() -> PartyProxy {
    serde_json::from_value(serde_json::json!({ "_type": "PARTY_SELF" })).unwrap()
}

#[tokio::test]
async fn a_subject_resolves_to_its_ehr_id() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .and(query_param("subject_id", "synthetic-subject-1"))
        .and(query_param("subject_namespace", "ferrotask.test"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .and(header_exists("x-request-id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ehr_body()))
        .expect(1)
        .mount(&server)
        .await;
    let found = adapter(&server.uri())
        .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
        .await
        .unwrap();
    assert_eq!(Some(EhrId::new(EHR)), found);
}

#[tokio::test]
async fn a_404_for_the_subject_is_an_absent_ehr() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let found = adapter(&server.uri())
        .ehr_of(&Subject::new("synthetic-subject-2", "ferrotask.test"))
        .await
        .unwrap();
    assert_eq!(None, found, "no EHR and a restricted one read as absent");
}

#[tokio::test]
async fn an_ehr_the_reader_reads_answers_true() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/openehr/v1/ehr/{EHR}")))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .and(header_exists("x-request-id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ehr_body()))
        .expect(1)
        .mount(&server)
        .await;
    let reads = adapter(&server.uri())
        .reads_ehr(&EhrId::new(EHR))
        .await
        .unwrap();
    assert!(reads);
}

#[tokio::test]
async fn a_404_for_the_ehr_is_an_ehr_the_reader_may_not_read() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/openehr/v1/ehr/{EHR}")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let reads = adapter(&server.uri())
        .reads_ehr(&EhrId::new(EHR))
        .await
        .unwrap();
    assert!(!reads, "no EHR and a restricted one read the same");
}

#[tokio::test]
async fn a_403_for_the_ehr_is_a_typed_refusal() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/openehr/v1/ehr/{EHR}")))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let error = adapter(&server.uri())
        .reads_ehr(&EhrId::new(EHR))
        .await
        .unwrap_err();
    assert_eq!(Some(StatusCode::FORBIDDEN), error.status());
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn a_stored_query_posts_to_its_name_and_version_with_parameters_and_ehr_scope() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/openehr/v1/query/eu.ferrotask::systolic/1.0.0"))
        .and(header("openehr-ehr-id", EHR))
        .and(header("content-type", "application/json"))
        .and(body_partial_json(serde_json::json!({
            "offset": 0,
            "fetch": 10,
            "query_parameters": { "name": "Synthetic report", "limit": 3, "high": true, "ratio": 0.5 }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(result_set()))
        .expect(1)
        .mount(&server)
        .await;
    let mut request = QueryRequest::new(Query::new("eu.ferrotask::systolic", "1.0.0"));
    request.ehr = Some(EhrId::new(EHR));
    request.offset = Some(0);
    request.fetch = Some(10);
    request.parameters = BTreeMap::from([
        (
            "name".to_owned(),
            Parameter::Text("Synthetic report".to_owned()),
        ),
        ("limit".to_owned(), Parameter::Integer(3)),
        ("high".to_owned(), Parameter::Boolean(true)),
        ("ratio".to_owned(), Parameter::Real(0.5)),
    ]);
    let rows = adapter(&server.uri()).query(&request).await.unwrap();
    assert_eq!(
        vec![
            Column {
                name: "uid".to_owned(),
                path: Some("/uid/value".to_owned())
            },
            Column {
                name: "systolic".to_owned(),
                path: None
            },
        ],
        rows.columns
    );
    let cells: Vec<Vec<&str>> = rows
        .rows
        .iter()
        .map(|row| row.iter().map(|cell| cell.get()).collect())
        .collect();
    assert_eq!(
        vec![
            vec![format!("\"{VERSION}\"").as_str(), "120"],
            vec![
                format!("\"{VERSION}\"").as_str(),
                r#"{"_type":"DV_QUANTITY","magnitude":118.5,"units":"mm[Hg]"}"#
            ],
        ],
        cells,
        "each cell is the canonical JSON the CDR returned"
    );
}

#[tokio::test]
async fn a_population_query_sends_no_ehr_scope() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/openehr/v1/query/eu.ferrotask::population/1.0.0"))
        .and(header_exists("openehr-ehr-id"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/openehr/v1/query/eu.ferrotask::population/1.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(result_set()))
        .mount(&server)
        .await;
    let request = QueryRequest::new(Query::new("eu.ferrotask::population", "1.0.0"));
    let rows = adapter(&server.uri()).query(&request).await.unwrap();
    assert_eq!(2, rows.rows.len());
}

const AQL: &str = "SELECT c/uid/value FROM EHR h[ehr_id/value = $ehr_id] CONTAINS COMPOSITION c";

fn stored() -> StoredQuery {
    StoredQuery::new(Query::new("eu.ferrotask::systolic", "1.0.0"), AQL)
}

#[tokio::test]
async fn a_registration_puts_the_aql_under_its_name_and_version() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(
            "/openehr/v1/definition/query/eu.ferrotask::systolic/1.0.0",
        ))
        .and(query_param("query_type", "AQL"))
        .and(header("content-type", "text/plain"))
        .and(body_string(AQL))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    adapter(&server.uri())
        .register_query(&stored())
        .await
        .unwrap();
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn a_409_registers_only_when_the_stored_version_holds_the_same_text() {
    for (held, registered) in [(AQL, true), ("SELECT e FROM EHR e", false)] {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(
                "/openehr/v1/definition/query/eu.ferrotask::systolic/1.0.0",
            ))
            .respond_with(ResponseTemplate::new(409))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(
                "/openehr/v1/definition/query/eu.ferrotask::systolic/1.0.0",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "eu.ferrotask::systolic",
                "type": "AQL",
                "version": "1.0.0",
                "saved": "2026-12-11T09:00:00Z",
                "q": held
            })))
            .expect(1)
            .mount(&server)
            .await;
        let outcome = adapter(&server.uri()).register_query(&stored()).await;
        if registered {
            outcome.unwrap();
        } else {
            let error = outcome.unwrap_err();
            assert_eq!(Some(Refusal::Conflict), error.class(), "{error:?}");
            assert_eq!(Some(StatusCode::CONFLICT), error.status());
        }
    }
}

#[tokio::test]
async fn a_composition_reads_at_its_version() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/openehr/v1/ehr/{EHR}/composition/{VERSION}")))
        .respond_with(ResponseTemplate::new(200).set_body_string(COMPOSITION))
        .expect(1)
        .mount(&server)
        .await;
    let read = adapter(&server.uri())
        .composition(&EhrId::new(EHR), &VersionUid::new(VERSION))
        .await
        .unwrap()
        .expect("the version is read");
    assert_eq!(&composition(), read.composition());
    assert_eq!(
        "CompositionVersion(..)",
        format!("{read:?}"),
        "no value renders"
    );
}

#[tokio::test]
async fn a_404_or_a_deleted_version_reads_as_absent() {
    let server = MockServer::start().await;
    let deleted = "c0f4b6a4-6f0c-4c3c-9f5a-3f4c2b9d1e10::ferroehr.test::2";
    Mock::given(method("GET"))
        .and(path(format!("/openehr/v1/ehr/{EHR}/composition/{VERSION}")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/openehr/v1/ehr/{EHR}/composition/{deleted}")))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let cdr = adapter(&server.uri());
    let ehr = EhrId::new(EHR);
    assert!(
        cdr.composition(&ehr, &VersionUid::new(VERSION))
            .await
            .unwrap()
            .is_none(),
        "404"
    );
    assert!(
        cdr.composition(&ehr, &VersionUid::new(deleted))
            .await
            .unwrap()
            .is_none(),
        "204"
    );
}

#[tokio::test]
async fn an_adl14_template_is_fetched_as_xml_and_an_adl2_one_as_text() {
    let server = MockServer::start().await;
    let xml = "<template xmlns=\"http://schemas.openehr.org/v1\"/>";
    let adl = "operational_template (adl_version=2.0.6; rm_release=1.1.0; generated)";
    Mock::given(method("GET"))
        .and(path(
            "/openehr/v1/definition/template/adl1.4/ferrotask.synthetic_report.v1",
        ))
        .and(header("accept", "application/xml"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(xml, "application/xml"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/openehr/v1/definition/template/adl2/ferrotask.synthetic_report.v1",
        ))
        .and(header("accept", "text/plain"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(adl, "text/plain"))
        .expect(1)
        .mount(&server)
        .await;
    let cdr = adapter(&server.uri());
    assert_eq!(
        Template::Adl14(xml.to_owned()),
        cdr.template(&TemplateId::Adl14(
            "ferrotask.synthetic_report.v1".to_owned()
        ))
        .await
        .unwrap()
    );
    assert_eq!(
        Template::Adl2(adl.to_owned()),
        cdr.template(&TemplateId::Adl2(
            "ferrotask.synthetic_report.v1".to_owned()
        ))
        .await
        .unwrap()
    );
}

#[tokio::test]
async fn a_commit_sends_each_composition_as_the_bytes_it_was_given() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/openehr/v1/ehr/{EHR}/contribution")))
        .respond_with(
            ResponseTemplate::new(201)
                .insert_header("etag", "\"f0e1d2c3-b4a5-4697-8879-6a5b4c3d2e1f\""),
        )
        .expect(1)
        .mount(&server)
        .await;
    // NOTE: the fixture's bytes are pretty-printed, which a decode and re-encode would not keep.
    let stored = encoded();
    assert_ne!(
        serde_json::to_string(&composition()).unwrap(),
        stored.get(),
        "the fixture differs from what re-encoding writes"
    );
    let commit = Commit {
        compositions: vec![stored.clone()],
        committer: committer(),
        description: None,
    };
    adapter(&server.uri())
        .commit(&EhrId::new(EHR), &commit)
        .await
        .unwrap();
    let received = server.received_requests().await.unwrap();
    let body = std::str::from_utf8(&received[0].body).unwrap();
    assert!(
        body.contains(&format!("\"data\":{}", stored.get())),
        "the version data on the wire is the stored bytes, unchanged"
    );
}

#[expect(
    clippy::disallowed_types,
    reason = "the received contribution is read back as the JSON the CDR got"
)]
#[tokio::test]
async fn a_commit_posts_a_contribution_and_reads_its_uid_from_the_etag() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/openehr/v1/ehr/{EHR}/contribution")))
        .and(header("prefer", "return=minimal"))
        .and(body_partial_json(serde_json::json!({
            "audit": {
                "_type": "UPDATE_AUDIT",
                "change_type": { "value": "creation", "defining_code": { "code_string": "249" } },
                "description": { "_type": "DV_TEXT", "value": "decision record dr-1, artefact 00ff" },
                "committer": { "_type": "PARTY_SELF" }
            },
            "versions": [
                {
                    "lifecycle_state": { "defining_code": { "code_string": "532" } },
                    "commit_audit": { "change_type": { "defining_code": { "code_string": "249" } } },
                    "data": { "_type": "COMPOSITION", "archetype_node_id": "openEHR-EHR-COMPOSITION.report.v1" }
                },
                {
                    "lifecycle_state": { "defining_code": { "code_string": "532" } },
                    "commit_audit": { "change_type": { "defining_code": { "code_string": "249" } } },
                    "data": { "_type": "COMPOSITION" }
                }
            ]
        })))
        .respond_with(
            ResponseTemplate::new(201)
                .insert_header("etag", "\"f0e1d2c3-b4a5-4697-8879-6a5b4c3d2e1f\"")
                .insert_header(
                    "location",
                    format!("https://cdr.test/openehr/v1/ehr/{EHR}/contribution/f0e1d2c3-b4a5-4697-8879-6a5b4c3d2e1f").as_str(),
                ),
        )
        .expect(1)
        .mount(&server)
        .await;
    let commit = Commit {
        compositions: vec![encoded(), encoded()],
        committer: committer(),
        description: Some("decision record dr-1, artefact 00ff".to_owned()),
    };
    let uid = adapter(&server.uri())
        .commit(&EhrId::new(EHR), &commit)
        .await
        .unwrap();
    assert_eq!("f0e1d2c3-b4a5-4697-8879-6a5b4c3d2e1f", uid.as_str());
    let received = server.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&received[0].body).unwrap();
    let versions = body["versions"].as_array().unwrap();
    assert_eq!(2, versions.len());
    assert!(
        versions
            .iter()
            .all(|version| version.get("preceding_version_uid").is_none()),
        "every version creates a composition"
    );
}

// NOTE: ITS-REST 1.1.0 versioned_composition_version_get_by_id; RM Common IM: a deleted version has no data, and an imported one has the state of the version it wraps.
#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures are the wire's JSON"
)]
async fn a_version_is_read_with_its_state_and_its_predecessor() {
    use ferrotask_engine::cdr::LifecycleCode;
    let object = VERSION.split("::").next().unwrap();
    let below = format!("{object}::example.org::7");
    let original = |code: &str, data: Option<serde_json::Value>| {
        let mut version = serde_json::json!({
            "_type": "ORIGINAL_VERSION",
            "uid": {"_type": "OBJECT_VERSION_ID", "value": VERSION},
            "preceding_version_uid": {"_type": "OBJECT_VERSION_ID", "value": below},
            "commit_audit": {"time_committed": {"value": "2026-01-01T00:00:00Z"}},
            "lifecycle_state": {
                "_type": "DV_CODED_TEXT",
                "value": "a state",
                "defining_code": {
                    "_type": "CODE_PHRASE",
                    "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
                    "code_string": code
                }
            }
        });
        if let Some(data) = data {
            version["data"] = data;
        }
        version
    };
    let content = serde_json::to_value(composition()).unwrap();
    let imported = serde_json::json!({
        "_type": "IMPORTED_VERSION",
        "commit_audit": {"time_committed": {"value": "2026-12-31T10:00:00+01:00"}},
        "item": original("553", Some(content.clone()))
    });
    let own = "2026-01-01T00:00:00Z";
    for (body, state, held, committed) in [
        (
            original("532", Some(content.clone())),
            LifecycleCode::Complete,
            true,
            own,
        ),
        (original("523", None), LifecycleCode::Deleted, false, own),
        (
            imported,
            LifecycleCode::Incomplete,
            true,
            "2026-12-31T09:00:00Z",
        ),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/openehr/v1/ehr/{EHR}/versioned_composition/{object}/version/{VERSION}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        let read = adapter(&server.uri())
            .version(&EhrId::new(EHR), &VersionAt::Uid(VersionUid::new(VERSION)))
            .await
            .unwrap()
            .expect("the version");
        assert_eq!(VERSION, read.uid.as_str());
        assert_eq!(state, read.state);
        assert_eq!(
            Some(committed.parse().unwrap()),
            read.committed,
            "{state:?}: when this CDR took it"
        );
        assert_eq!(Some(VersionUid::new(below.clone())), read.preceding);
        assert_eq!(
            held,
            !matches!(read.content, VersionContent::Nothing),
            "{state:?}"
        );
    }
}

#[tokio::test]
async fn a_version_the_cdr_does_not_know_is_absent_and_a_refused_read_is_an_error() {
    for (status, absent) in [(404, true), (403, false)] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let read = adapter(&server.uri())
            .version(&EhrId::new(EHR), &VersionAt::Uid(VersionUid::new(VERSION)))
            .await;
        assert_eq!(absent, matches!(read, Ok(None)), "{status}");
        assert_eq!(!absent, read.is_err(), "{status}");
    }
}

// NOTE: ITS-REST 1.1.0 versioned_composition_version_get_at_time: "otherwise retrieves the latest VERSION".
#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures are the wire's JSON"
)]
async fn the_latest_version_is_asked_with_no_time_and_names_itself() {
    let object = VERSION.split("::").next().unwrap();
    let named = serde_json::json!({
        "_type": "ORIGINAL_VERSION",
        "uid": {"_type": "OBJECT_VERSION_ID", "value": VERSION}
    });
    let unnamed = serde_json::json!({"_type": "ORIGINAL_VERSION"});
    for (body, answers) in [(named, true), (unnamed, false)] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/openehr/v1/ehr/{EHR}/versioned_composition/{object}/version"
            )))
            .and(wiremock::matchers::query_param_is_missing(
                "version_at_time",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
        let older = VersionUid::new(format!("{object}::example.org::1"));
        let read = adapter(&server.uri())
            .version(&EhrId::new(EHR), &VersionAt::LatestOf(older))
            .await;
        assert_eq!(
            answers.then(|| VersionUid::new(VERSION)),
            read.ok().flatten().map(|version| version.uid),
            "a version that names no identifier is unread"
        );
    }
}
