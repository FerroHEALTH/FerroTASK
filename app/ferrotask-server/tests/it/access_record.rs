// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The access record lane (`docs/architecture.md` section 11.5): one record
//! per CDR call that reaches patient data, by operation; a call whose
//! record has no place refused before it reaches the CDR; and no clinical
//! value, query parameter or body in a written record.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ehds_logging::record::{AccessRecord, Acting, Action, Outcome};
use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_cdr::error::{CdrError, Operation, RequestId};
use ferrotask_engine::cdr::{
    CdrPort, Commit, CompositionVersion, ContributionUid, EhrId, LifecycleCode, Parameter, Query,
    QueryRequest, Rows, StoredQuery, StoredVersion, Subject, Template, TemplateId, VersionAt,
    VersionContent, VersionUid,
};
use ferrotask_engine::change::{
    ChangeEvent, ChangeFeed, ChangedVersion, EventKind, FeedDomain, FeedRead,
};
use ferrotask_server::audit::Recording;
use ferrotask_server::audit::cdr::Recorded;
use ferrotask_server::config::audit::AuditSection;
use http::StatusCode;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::composition::composition::Composition;

use crate::access::{CLIENT, ORIGIN, full, memory, recorder, written};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const VERSION: &str = "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1";
const TEMPLATE: &str = "ferrotask.synthetic_report.v1";

/// A value of the composition no record may carry.
const CLINICAL: &str = "Synthetic report";

/// A query parameter value no record may carry.
const PARAMETER: &str = "parameter-sentinel-7731";

/// The subject identifier the resolution asks about, which its record
/// names as the data subject.
const SUBJECT: &str = "synthetic-subject-1";

fn composition() -> Composition {
    serde_json::from_str(include_str!(
        "../../../../tools/ferrotask-testkit/fixtures/cdr/compositions/7d44b88c-4199-4bad-97dc-d78268e01398/8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1.json"
    ))
    .unwrap()
}

/// A port that answers every call and counts the calls that reach it, or
/// refuses every call with a `403`.
#[derive(Debug, Default, Clone)]
struct Stub {
    reached: Arc<Mutex<usize>>,
    refusing: bool,
}

impl Stub {
    fn reached(&self) -> usize {
        *self.reached.lock().unwrap()
    }

    fn answer<T>(&self, value: T, operation: Operation) -> Result<T, CdrError> {
        *self.reached.lock().unwrap() += 1;
        if self.refusing {
            return Err(CdrError::Refused {
                operation,
                status: StatusCode::FORBIDDEN,
                class: ferrotask_cdr::error::Refusal::Forbidden,
                request_id: RequestId::random(),
            });
        }
        Ok(value)
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the stub answers at once, which the async form states plainly"
)]
impl CdrPort for Stub {
    type Error = CdrError;

    async fn ehr_of(&self, _subject: &Subject) -> Result<Option<EhrId>, CdrError> {
        self.answer(Some(EhrId::new(EHR)), Operation::ResolveEhr)
    }

    async fn reads_ehr(&self, _ehr: &EhrId) -> Result<bool, CdrError> {
        self.answer(true, Operation::ReadEhr)
    }

    async fn register_query(&self, _query: &StoredQuery) -> Result<(), CdrError> {
        self.answer((), Operation::RegisterQuery)
    }

    async fn query(&self, _request: &QueryRequest) -> Result<Rows, CdrError> {
        let rows = Rows {
            columns: Vec::new(),
            rows: vec![vec![
                serde_json::value::to_raw_value(&format!("{CLINICAL} {PARAMETER}")).unwrap(),
            ]],
        };
        self.answer(rows, Operation::StoredQuery)
    }

    async fn composition(
        &self,
        _ehr: &EhrId,
        _version: &VersionUid,
    ) -> Result<Option<CompositionVersion>, CdrError> {
        self.answer(
            Some(CompositionVersion::new(composition())),
            Operation::ReadComposition,
        )
    }

    async fn version(
        &self,
        _ehr: &EhrId,
        _at: &VersionAt,
    ) -> Result<Option<StoredVersion>, CdrError> {
        self.answer(
            Some(StoredVersion {
                uid: VersionUid::new(VERSION),
                state: LifecycleCode::Complete,
                preceding: None,
                committed: None,
                content: VersionContent::Composition(CompositionVersion::new(composition())),
            }),
            Operation::ReadVersion,
        )
    }

    async fn template(&self, _id: &TemplateId) -> Result<Template, CdrError> {
        Err(CdrError::Unset)
    }

    async fn commit(&self, _ehr: &EhrId, _commit: &Commit) -> Result<ContributionUid, CdrError> {
        self.answer(ContributionUid::new("contribution-1"), Operation::Commit)
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the stub answers at once, which the async form states plainly"
)]
impl ChangeFeed for Stub {
    type Error = CdrError;

    async fn read(
        &self,
        domain: FeedDomain,
        _after: Option<u64>,
        _limit: u32,
    ) -> Result<FeedRead, CdrError> {
        let event = ChangeEvent {
            domain,
            seq: Some(1),
            kind: EventKind::Commit,
            ehr_id: Some(EhrId::new(EHR)),
            contribution: Some(ContributionUid::new("contribution-1")),
            committed_at: Some(String::from("2026-12-10T10:00:00+01:00")),
            versions: vec![ChangedVersion {
                vo_id: Some(String::from("8849182c-82ad-4088-a07f-48ead4180515")),
                kind: String::from("COMPOSITION"),
                template_id: Some(TEMPLATE.to_owned()),
                change_type: String::from("249"),
            }],
        };
        self.answer(FeedRead::Page(vec![event]), Operation::FeedRead)
    }

    async fn acknowledge(&self, _domain: FeedDomain, _last_seq: u64) -> Result<(), CdrError> {
        self.answer((), Operation::FeedAcknowledge)
    }
}

fn request() -> QueryRequest {
    QueryRequest {
        query: Query::new("org.ferrotask::reach", "1.0.0"),
        ehr: Some(EhrId::new(EHR)),
        parameters: BTreeMap::from([(
            String::from("marker"),
            Parameter::Text(PARAMETER.to_owned()),
        )]),
        offset: None,
        fetch: None,
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn commit() -> Commit {
    Commit {
        compositions: vec![serde_json::value::to_raw_value(&composition()).unwrap()],
        committer: serde_json::from_value::<PartyProxy>(
            serde_json::json!({ "_type": "PARTY_SELF" }),
        )
        .unwrap(),
        description: Some(String::from("engine commit")),
    }
}

/// Makes every call that reaches patient data once through `port`.
async fn every_call<P: CdrPort<Error = CdrError> + ChangeFeed<Error = CdrError> + Sync>(
    port: &P,
) -> Vec<bool> {
    let ehr = EhrId::new(EHR);
    vec![
        CdrPort::ehr_of(port, &Subject::new(SUBJECT, "ferrotask.test"))
            .await
            .is_ok(),
        port.reads_ehr(&ehr).await.is_ok(),
        port.query(&request()).await.is_ok(),
        port.composition(&ehr, &VersionUid::new(VERSION))
            .await
            .is_ok(),
        port.commit(&ehr, &commit()).await.is_ok(),
        port.read(FeedDomain::Clinical, None, 10).await.is_ok(),
    ]
}

/// Returns each record's operation.
fn operations(records: &[AccessRecord]) -> Vec<&str> {
    records
        .iter()
        .map(|record| record.request.operation.as_str())
        .collect()
}

#[tokio::test]
async fn every_call_that_reaches_patient_data_writes_one_record() {
    let (log, sink) = memory();
    let port = recorder(&log).wrap(Stub::default());
    assert!(every_call(&port).await.into_iter().all(|ok| ok));
    let records = sink.records();
    assert_eq!(
        vec![
            "ehr_get_by_subject",
            "ehr_get",
            "query_execute_stored",
            "composition_get_by_version_uid",
            "contribution_create",
            "outbox_read",
        ],
        operations(&records)
    );
    let actions: Vec<Action> = records.iter().map(|record| record.action).collect();
    assert_eq!(
        vec![
            Action::Read,
            Action::Read,
            Action::Query,
            Action::Read,
            Action::Create,
            Action::Query
        ],
        actions
    );
    for record in &records {
        assert_eq!(Outcome::Success, record.outcome);
        assert_eq!(CLIENT, record.accessor.subject);
        assert_eq!(Some(Acting::System), record.accessor.acting);
        assert_eq!(
            vec![Some(ORIGIN.to_owned())],
            record
                .origins
                .iter()
                .map(|origin| origin.endpoint.clone())
                .collect::<Vec<_>>()
        );
        let ehrs: Vec<&str> = record
            .subject
            .ehrs
            .iter()
            .map(|at| at.ehr_id.as_str())
            .collect();
        assert_eq!(vec![EHR], ehrs, "{}", record.request.operation);
    }
    assert_eq!(
        Some("org.ferrotask::reach/1.0.0"),
        records[2].request.stored_query.as_deref()
    );
    assert_eq!(Some(VERSION), records[3].request.resource.as_deref());
    assert_eq!(
        Some("contribution-1"),
        records[4].request.resource.as_deref()
    );
}

#[tokio::test]
async fn a_registration_a_template_and_an_acknowledgement_record_nothing() {
    let (log, sink) = memory();
    let port = recorder(&log).wrap(Stub::default());
    port.register_query(&StoredQuery::new(
        Query::new("org.ferrotask::reach", "1.0.0"),
        "SELECT e/ehr_id/value FROM EHR e",
    ))
    .await
    .unwrap();
    port.template(&TemplateId::Adl14(TEMPLATE.to_owned()))
        .await
        .unwrap_err();
    port.acknowledge(FeedDomain::Clinical, 1).await.unwrap();
    assert!(sink.records().is_empty());
}

#[tokio::test]
async fn a_refused_call_is_recorded_with_its_outcome() {
    let (log, sink) = memory();
    let port = recorder(&log).wrap(Stub {
        refusing: true,
        ..Stub::default()
    });
    assert!(every_call(&port).await.into_iter().all(|ok| !ok));
    let records = sink.records();
    assert_eq!(6, records.len());
    for record in &records {
        assert_eq!(Outcome::MinorFailure, record.outcome);
        assert!(record.request.id.is_some(), "the request id is named");
    }
}

#[tokio::test]
async fn a_call_whose_record_has_no_place_never_reaches_the_cdr() {
    let stub = Stub::default();
    let port: Recorded<Stub> = recorder(&full()).wrap(stub.clone());
    let ehr = EhrId::new(EHR);
    let refused = [
        port.reads_ehr(&ehr).await.unwrap_err(),
        port.query(&request()).await.unwrap_err(),
        port.composition(&ehr, &VersionUid::new(VERSION))
            .await
            .unwrap_err(),
        port.commit(&ehr, &commit()).await.unwrap_err(),
        port.read(FeedDomain::Clinical, None, 10).await.unwrap_err(),
    ];
    for error in &refused {
        assert!(
            matches!(error, CdrError::Unrecorded { .. }),
            "refused as unrecorded: {error}"
        );
    }
    assert_eq!(0, stub.reached(), "no call reached the CDR");
}

#[tokio::test]
async fn no_written_record_carries_a_clinical_value_or_a_parameter() {
    let (log, sink) = memory();
    let port = recorder(&log).wrap(Stub::default());
    every_call(&port).await;
    for record in sink.records() {
        let text = written(&record);
        for value in [CLINICAL, PARAMETER] {
            assert!(
                !text.contains(value),
                "{} carries {value}",
                record.request.operation
            );
        }
        assert!(text.contains(EHR), "the record names the EHR");
        if record.request.operation == "ehr_get_by_subject" {
            assert!(text.contains(SUBJECT), "the resolution names whose data");
        }
    }
}

// NOTE: #794: neither spool case is about the write bound, so a loaded runner's fsync never fails it.
const STORED_WITHIN: ferrohealth_config::units::Duration =
    ferrohealth_config::units::Duration::from_secs(30);

#[tokio::test]
async fn a_full_spool_refuses_the_next_access_before_the_cdr() {
    let directory = tempfile::tempdir().unwrap();
    let mut section = AuditSection {
        spool_dir: Some(directory.path().join("spool")),
        max_records: 1,
        write_timeout: STORED_WITHIN,
        ..AuditSection::default()
    };
    section.endpoint.url = SecretUrl::new("https://127.0.0.1:9/fhir");
    let recording = Recording::open(&section.resolve().unwrap()).unwrap();
    let stub = Stub::default();
    let port = recorder(recording.log()).wrap(stub.clone());
    let ehr = EhrId::new(EHR);
    assert!(
        port.reads_ehr(&ehr).await.unwrap(),
        "the first access is recorded"
    );
    let refused = port.reads_ehr(&ehr).await.unwrap_err();
    assert!(matches!(refused, CdrError::Unrecorded { .. }), "{refused}");
    assert_eq!(
        1,
        stub.reached(),
        "the refused access never reached the CDR"
    );
    assert_eq!(1, recording.status().depth.waiting());
}

#[tokio::test]
async fn serve_and_a_job_spool_apart_and_one_job_holds_the_job_spool() {
    let directory = tempfile::tempdir().unwrap();
    let mut section = AuditSection {
        spool_dir: Some(directory.path().join("audit").join("spool")),
        write_timeout: STORED_WITHIN,
        ..AuditSection::default()
    };
    section.endpoint.url = SecretUrl::new("https://127.0.0.1:9/fhir");
    section.endpoint.timeout = ferrohealth_config::units::Duration::from_millis(100);
    section.endpoint.retry.initial_backoff = ferrohealth_config::units::Duration::from_millis(50);
    section.endpoint.retry.max_backoff = ferrohealth_config::units::Duration::from_millis(100);
    let settings = section.resolve().unwrap();
    let serving = Recording::open(&settings).unwrap();
    let job = Recording::open_job(&settings).unwrap();
    let second = Recording::open_job(&settings).unwrap_err();
    assert!(
        matches!(second, ferrotask_server::audit::OpenError::Held),
        "{second}"
    );
    let port = recorder(job.log()).wrap(Stub::default());
    port.reads_ehr(&EhrId::new(EHR)).await.unwrap();
    assert_eq!(
        1,
        job.deliver(settings.delivery_bound()).await,
        "the record nothing took waits for the next job"
    );
    assert_eq!(
        0,
        serving.status().depth.waiting(),
        "serve's spool is its own"
    );
    let next = Recording::open_job(&settings).unwrap();
    drop(next);
}
