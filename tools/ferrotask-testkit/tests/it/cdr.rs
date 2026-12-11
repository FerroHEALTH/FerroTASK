// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The fixture CDR answers the engine's CDR port from files, with a `404`'s
//! absence where the fixture holds nothing and a typed error for a query or
//! a template it does not hold.

use std::path::Path;

use ferrotask_engine::cdr::{
    CdrPort, Commit, CommitVersion, EhrId, Query, QueryRequest, StoredQuery, Subject, Template,
    TemplateId, VersionUid,
};
use ferrotask_testkit::cdr::{Call, FixtureCdr, FixtureError};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const VERSION: &str = "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1";

fn fixture() -> FixtureCdr {
    FixtureCdr::from_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/cdr")).unwrap()
}

/// Runs every port operation through the trait alone, as the engine does.
async fn through_the_port<P: CdrPort>(cdr: &P) -> Result<(), P::Error> {
    let ehr = cdr
        .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
        .await?
        .expect("the subject has an EHR");
    assert_eq!(EhrId::new(EHR), ehr);
    cdr.register_query(&StoredQuery::new(
        Query::new("eu.ferrotask::systolic", "1.0.0"),
        "SELECT e FROM EHR e",
    ))
    .await?;
    let mut request = QueryRequest::new(Query::new("eu.ferrotask::systolic", "1.0.0"));
    request.ehr = Some(ehr.clone());
    let rows = cdr.query(&request).await?;
    assert_eq!(1, rows.rows.len());
    assert_eq!("120", rows.rows[0][1].get());
    let read = cdr.composition(&ehr, &VersionUid::new(VERSION)).await?;
    assert!(read.is_some(), "the composition is held");
    let template = cdr
        .template(&TemplateId::Adl14(
            "ferrotask.synthetic_report.v1".to_owned(),
        ))
        .await?;
    assert!(
        matches!(template, Template::Adl14(xml) if xml.contains("ferrotask.synthetic_report.v1"))
    );
    let template = cdr
        .template(&TemplateId::Adl2(
            "ferrotask.synthetic_report.v1".to_owned(),
        ))
        .await?;
    assert!(matches!(template, Template::Adl2(_)));
    let uid = cdr
        .commit(
            &ehr,
            &Commit {
                versions: vec![CommitVersion::Delete {
                    preceding: VersionUid::new(VERSION),
                }],
                committer: serde_json::from_str(r#"{"_type":"PARTY_SELF"}"#).unwrap(),
                description: None,
            },
        )
        .await?;
    assert_eq!("fixture-contribution-1", uid.as_str());
    Ok(())
}

#[tokio::test]
async fn the_fixture_answers_every_port_operation_from_files() {
    let cdr = fixture();
    through_the_port(&cdr).await.unwrap();
    assert_eq!(1, cdr.commits().len(), "the commit is kept");
    assert_eq!(7, cdr.calls().len(), "every call is logged");
    assert_eq!(1, cdr.registered().len(), "the registration is kept");
    assert!(matches!(cdr.calls()[0], Call::EhrOf(_)));
}

#[tokio::test]
async fn what_the_fixture_does_not_hold_is_absent_or_a_typed_error() {
    let cdr = fixture();
    let ehr = EhrId::new(EHR);
    assert_eq!(
        None,
        cdr.ehr_of(&Subject::new("synthetic-subject-9", "ferrotask.test"))
            .await
            .unwrap(),
        "an unknown subject reads as the CDR's 404"
    );
    assert!(
        cdr.composition(
            &ehr,
            &VersionUid::new("0f0f0f0f-0000-4000-8000-000000000000::ferroehr.test::1")
        )
        .await
        .unwrap()
        .is_none()
    );
    let unknown = cdr
        .query(&QueryRequest::new(Query::new(
            "eu.ferrotask::absent",
            "1.0.0",
        )))
        .await;
    assert!(matches!(unknown, Err(FixtureError::UnknownQuery)));
    let missing = cdr.template(&TemplateId::Adl14("absent".to_owned())).await;
    assert!(matches!(missing, Err(FixtureError::UnknownTemplate(_))));
}

#[tokio::test]
async fn a_failing_fixture_refuses_every_call() {
    let cdr = fixture().failing();
    let refused = cdr
        .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
        .await;
    assert!(matches!(refused, Err(FixtureError::Refused)));
}

#[tokio::test]
async fn a_stored_query_registers_once_per_name_and_version_and_text() {
    let cdr = FixtureCdr::default();
    let query = Query::new("eu.ferrotask::systolic", "1.0.0");
    let first = StoredQuery::new(query.clone(), "SELECT e FROM EHR e");
    cdr.register_query(&first).await.unwrap();
    cdr.register_query(&first).await.unwrap();
    let other = StoredQuery::new(query.clone(), "SELECT c FROM EHR e CONTAINS COMPOSITION c");
    assert!(matches!(
        cdr.register_query(&other).await,
        Err(FixtureError::QueryConflict)
    ));
    assert_eq!(
        std::collections::BTreeMap::from([(query, "SELECT e FROM EHR e".to_owned())]),
        cdr.registered()
    );
}

#[tokio::test]
async fn an_ehr_reads_unless_unknown_or_hidden() {
    let cdr = fixture();
    assert!(cdr.reads_ehr(&EhrId::new(EHR)).await.unwrap());
    assert!(
        !cdr.reads_ehr(&EhrId::new("00000000-0000-4000-8000-000000000000"))
            .await
            .unwrap(),
        "an unknown EHR answers as the CDR's 404"
    );
    let hidden = fixture().hiding(EhrId::new(EHR));
    assert!(
        !hidden.reads_ehr(&EhrId::new(EHR)).await.unwrap(),
        "a hidden EHR answers as the CDR's 404"
    );
    assert_eq!(
        vec![Call::ReadsEhr(EhrId::new(EHR))],
        hidden.calls(),
        "the read is logged"
    );
}
