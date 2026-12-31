// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Commit points (`docs/architecture.md` section 9.4): the key, the
//! composition built through the Web Template and checked before the CDR
//! sees it, and the attempt that adopts what the CDR holds under the key.

#![expect(
    clippy::disallowed_types,
    reason = "a FLAT document and a result set cell are JSON at the Simplified Formats and AQL seams"
)]

use std::future::{Future, ready};
use std::sync::Mutex;

use ferrotask_cdr::commit::compose::{CommitTemplate, ComposeError, Origin, VersionError, entries};
use ferrotask_cdr::commit::key::{CommitKey, KeyError};
use ferrotask_cdr::commit::point::{self, Attempt, AttemptError, Outcome};
use ferrotask_cdr::error::{CdrError, Operation, Refusal, RequestId};
use ferrotask_engine::cdr::{
    CdrPort, Column, Commit, CompositionVersion, ContributionUid, EhrId, Parameter, QueryRequest,
    Rows, StoredQuery, StoredVersion, Subject, Template, TemplateId, VersionAt, VersionUid,
};
use http::StatusCode;
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::object_id::ObjectId;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::base_types::identification::uid_based_id::UidBasedId;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::composition::composition::Composition;
use openehr_rm::v1_2::composition::content::content_item::ContentItem;
use serde_json::value::RawValue;
use uuid::Uuid;

const FOLLOW_UP: &str = include_str!("../fixtures/templates/ferrotask.follow_up.v1.opt");
const KEYLESS: &str = include_str!("../fixtures/templates/ferrotask.follow_up_keyless.v1.opt");
const STROKE: &str = include_str!("../fixtures/templates/stroke_risk_score.opt");

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

fn key() -> CommitKey {
    CommitKey::new(
        Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_1a2b),
        "/definition/tasks/2",
        "follow-up",
        1,
    )
    .unwrap()
}

fn module() -> Origin {
    Origin::Module {
        id: "sepsis_screen".to_owned(),
        hash: [0xab; 32],
    }
}

fn now() -> Timestamp {
    "2026-12-11T09:30:00Z".parse().unwrap()
}

fn object(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    match value {
        serde_json::Value::Object(map) => map,
        _ => panic!("a FLAT document is an object"),
    }
}

fn follow_up(days: &serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    object(serde_json::json!({
        "ctx/language": "en",
        "ctx/territory": "NL",
        "ctx/composer_name": "FerroTASK",
        "report/category|code": "433",
        "report/category|terminology": "openehr",
        "report/category|value": "event",
        "report/follow_up/interval_days": days,
    }))
}

fn composition() -> Composition {
    CommitTemplate::from_opt14(FOLLOW_UP)
        .unwrap()
        .compose(&follow_up(&serde_json::json!(14)), &key(), &module(), now())
        .unwrap()
}

fn generic_value(reference: Option<&ObjectRef>) -> Option<(String, String, String, String)> {
    match reference? {
        ObjectRef::ObjectRef(data) => match &data.id {
            ObjectId::GenericId(id) => Some((
                data.namespace.clone(),
                data.r#type.clone(),
                id.value.clone(),
                id.scheme.clone(),
            )),
            _ => None,
        },
        _ => None,
    }
}

#[test]
fn a_key_renders_its_four_fields_and_refuses_an_ambiguous_one() {
    assert_eq!(
        "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9f1a2b::/definition/tasks/2::follow-up::1",
        key().value()
    );
    assert_eq!(
        Some((
            "ferrotask".to_owned(),
            "TASK_EXECUTION".to_owned(),
            key().value(),
            "ferrotask-commit-key".to_owned()
        )),
        generic_value(Some(&key().workflow_id()))
    );
    assert_eq!(
        Err(KeyError::Path),
        CommitKey::new(Uuid::nil(), "a::b", "p", 0)
    );
    assert_eq!(
        Err(KeyError::Point),
        CommitKey::new(Uuid::nil(), "/a", "", 0)
    );
    assert_eq!(Ok(key()), CommitKey::parse(&key().value()));
    assert_eq!(
        Err(KeyError::Value),
        CommitKey::parse("not-a-uuid::/a::p::1")
    );
    assert_eq!(
        Err(KeyError::Value),
        CommitKey::parse(&format!("{}::extra", key().value()))
    );
}

#[test]
fn an_admin_entry_carries_the_key_and_names_the_module_in_its_feeder_audit() {
    let composition = composition();
    let content = composition.content.as_ref().unwrap();
    let ContentItem::AdminEntry(entry) = &content[0] else {
        panic!("the template's entry is an ADMIN_ENTRY");
    };
    assert_eq!(
        Some(key().value()),
        generic_value(entry.workflow_id.as_deref()).map(|(_, _, value, _)| value)
    );
    let audit = entry.feeder_audit.as_ref().unwrap();
    assert_eq!("ferrotask", audit.originating_system_audit.system_id);
    let ids = audit.originating_system_item_ids.as_ref().unwrap();
    assert_eq!(1, ids.len());
    assert_eq!(Some("ferrotask"), ids[0].issuer.as_deref());
    assert_eq!(Some("cds-module"), ids[0].r#type.as_deref());
    assert_eq!(format!("sepsis_screen::{}", "ab".repeat(32)), ids[0].id);
}

#[test]
fn a_care_entry_names_the_module_in_its_guideline_id() {
    let template = CommitTemplate::from_opt14(STROKE).unwrap();
    let flat = object(serde_json::json!({
        "ctx/language": "en",
        "ctx/territory": "NL",
        "ctx/composer_name": "FerroTASK",
        "id/category|code": "433",
        "id/category|terminology": "openehr",
        "id/category|value": "event",
        "id/content_openehr-ehr-observation.chadsvas_score.v1/events_at0002:0/time": "2026-12-11T09:30:00Z",
        "id/content_openehr-ehr-observation.chadsvas_score.v1/events_at0002:0/value": 3,
        "id/content_openehr-ehr-observation.chadsvas_score.v1/history_origin": "2026-12-11T09:30:00Z",
    }));
    let composition = template.compose(&flat, &key(), &module(), now()).unwrap();
    let ContentItem::Observation(entry) = &composition.content.as_ref().unwrap()[0] else {
        panic!("the template's entry is an OBSERVATION");
    };
    assert_eq!(
        Some(key().value()),
        generic_value(entry.workflow_id.as_deref()).map(|(_, _, value, _)| value)
    );
    assert_eq!(
        Some((
            "ferrotask".to_owned(),
            "DECISION_MODULE".to_owned(),
            format!("sepsis_screen::{}", "ab".repeat(32)),
            "ferrotask-artefact".to_owned()
        )),
        generic_value(entry.guideline_id.as_deref())
    );
}

#[test]
fn a_task_commit_carries_the_key_alone() {
    let composition = CommitTemplate::from_opt14(FOLLOW_UP)
        .unwrap()
        .compose(
            &follow_up(&serde_json::json!(14)),
            &key(),
            &Origin::Task,
            now(),
        )
        .unwrap();
    let ContentItem::AdminEntry(entry) = &composition.content.as_ref().unwrap()[0] else {
        panic!("the template's entry is an ADMIN_ENTRY");
    };
    assert!(entry.workflow_id.is_some());
    assert!(entry.feeder_audit.is_none());
}

#[test]
fn each_committed_entry_is_named_by_its_version_and_path() {
    let composition = composition();
    let version = VersionUid::new("8849182c-82ad-4088-a07f-48ead4180515::cdr.example::1");
    let named = entries(&composition, &version).unwrap();
    assert_eq!(1, named.len());
    let ContentItem::AdminEntry(entry) = &composition.content.as_ref().unwrap()[0] else {
        panic!("the template's entry is an ADMIN_ENTRY");
    };
    assert_eq!("local", named[0].namespace);
    assert_eq!("ADMIN_ENTRY", named[0].r#type);
    assert_eq!(
        Some(format!("/content[{}]", entry.archetype_node_id)),
        named[0].path
    );
    let UidBasedId::ObjectVersionId(id) = &named[0].id else {
        panic!("an entry is named by its composition's version");
    };
    assert_eq!(version.as_str(), id.value());
    assert_eq!(
        Err(VersionError),
        entries(&composition, &VersionUid::new("no version"))
    );
}

#[test]
fn a_malformed_composition_is_refused_with_its_path_before_the_cdr_sees_it() {
    let template = CommitTemplate::from_opt14(FOLLOW_UP).unwrap();
    let mut unknown = follow_up(&serde_json::json!(14));
    unknown.insert(
        "report/follow_up/no_such_node".to_owned(),
        serde_json::json!(1),
    );
    let refused = template
        .compose(&unknown, &key(), &module(), now())
        .unwrap_err();
    assert!(
        matches!(&refused, ComposeError::Flat { path: Some(path) } if path.contains("no_such_node")),
        "{refused:?}"
    );

    let mut missing = follow_up(&serde_json::json!(14));
    missing.remove("report/follow_up/interval_days");
    let refused = template
        .compose(&missing, &key(), &module(), now())
        .unwrap_err();
    let ComposeError::Invalid { violations } = &refused else {
        panic!("a missing mandatory element fails the RM instance check: {refused:?}");
    };
    assert!(
        violations.iter().any(|v| v
            .path
            .contains("openEHR-EHR-ADMIN_ENTRY.ferrotask_follow_up.v0")),
        "the violation names the missing entry's path: {violations:?}"
    );
    assert!(
        !refused.to_string().contains("14"),
        "no refusal names a value"
    );
}

#[test]
fn a_template_that_constrains_workflow_id_is_refused() {
    let refused = CommitTemplate::from_opt14(KEYLESS).unwrap_err();
    assert!(
        matches!(&refused, ComposeError::WorkflowIdConstrained { path } if path.contains("ADMIN_ENTRY") || path.contains("follow_up")),
        "{refused:?}"
    );
}

// NOTE: RM Release-1.1.0, Common IM, 6.3.2: a deleted version has no data, so the engine's question reads the versions below it too.
#[test]
fn the_engine_s_key_query_reads_every_version() {
    let query = point::key_query(point::Reads::Every);
    assert_eq!(
        "SELECT DISTINCT c/uid/value FROM EHR h[ehr_id/value=$ehr_id] CONTAINS VERSION v[ALL_VERSIONS] CONTAINS COMPOSITION c CONTAINS ENTRY n WHERE n/workflow_id/namespace = 'ferrotask' AND n/workflow_id/id/value = $commit_key ORDER BY c/uid/value",
        query.aql()
    );
}

#[test]
fn the_key_query_is_one_stored_text_named_by_its_hash() {
    let query = point::key_query(point::Reads::Latest);
    assert_eq!(
        "SELECT DISTINCT c/uid/value FROM EHR h[ehr_id/value=$ehr_id] CONTAINS COMPOSITION c CONTAINS ENTRY n WHERE n/workflow_id/namespace = 'ferrotask' AND n/workflow_id/id/value = $commit_key ORDER BY c/uid/value",
        query.aql()
    );
    assert!(query.query().name().starts_with("eu.ferrotask::"));
    assert_eq!("1.0.0", query.query().version());
    let request = point::key_request(&EhrId::new(EHR), &key(), point::Reads::Every);
    assert_eq!(Some(EhrId::new(EHR)), request.ehr);
    assert_eq!(
        Some(&Parameter::Text(key().value())),
        request.parameters.get("commit_key")
    );
}

/// A CDR that holds what it is sent and answers the key query from it.
#[derive(Default)]
struct HoldingCdr {
    held: Mutex<Vec<(EhrId, String, Composition)>>,
    writes: Mutex<usize>,
    /// The write is taken and its answer lost, as when the caller is killed
    /// or the answer times out.
    lose_answer: Mutex<bool>,
    refuse: bool,
}

impl HoldingCdr {
    fn holding(ehr: &EhrId, version: &str, composition: Composition) -> Self {
        let cdr = Self::default();
        cdr.held
            .lock()
            .unwrap()
            .push((ehr.clone(), version.to_owned(), composition));
        cdr
    }

    fn compositions(&self) -> usize {
        self.held.lock().unwrap().len()
    }

    fn writes(&self) -> usize {
        *self.writes.lock().unwrap()
    }
}

fn keys_of(composition: &Composition) -> Vec<String> {
    composition
        .content
        .iter()
        .flat_map(|content| content.iter())
        .filter_map(|item| match item {
            ContentItem::AdminEntry(entry) => entry.workflow_id.as_deref(),
            ContentItem::Observation(entry) => entry.workflow_id.as_deref(),
            _ => None,
        })
        .filter_map(|reference| generic_value(Some(reference)).map(|(_, _, value, _)| value))
        .collect()
}

impl CdrPort for HoldingCdr {
    type Error = CdrError;

    fn ehr_of(
        &self,
        _subject: &Subject,
    ) -> impl Future<Output = Result<Option<EhrId>, CdrError>> + Send {
        ready(Ok(None))
    }

    fn reads_ehr(&self, _ehr: &EhrId) -> impl Future<Output = Result<bool, CdrError>> + Send {
        ready(Ok(true))
    }

    fn register_query(
        &self,
        _query: &StoredQuery,
    ) -> impl Future<Output = Result<(), CdrError>> + Send {
        ready(Ok(()))
    }

    fn query(&self, request: &QueryRequest) -> impl Future<Output = Result<Rows, CdrError>> + Send {
        assert_eq!(
            point::key_query(point::Reads::Every).query(),
            &request.query
        );
        let Some(Parameter::Text(wanted)) = request.parameters.get("commit_key") else {
            panic!("the key query names its key");
        };
        let ehr = request.ehr.clone().unwrap();
        let rows = self
            .held
            .lock()
            .unwrap()
            .iter()
            .filter(|(held, _, composition)| {
                *held == ehr && keys_of(composition).iter().any(|key| key == wanted)
            })
            .map(|(_, version, _)| {
                vec![RawValue::from_string(serde_json::to_string(version).unwrap()).unwrap()]
            })
            .collect();
        ready(Ok(Rows {
            columns: vec![Column {
                name: "#0".to_owned(),
                path: Some("c/uid/value".to_owned()),
            }],
            rows,
        }))
    }

    fn composition(
        &self,
        _ehr: &EhrId,
        _version: &VersionUid,
    ) -> impl Future<Output = Result<Option<CompositionVersion>, CdrError>> + Send {
        ready(Ok(None))
    }

    fn version(
        &self,
        _ehr: &EhrId,
        _at: &VersionAt,
    ) -> impl Future<Output = Result<Option<StoredVersion>, CdrError>> + Send {
        ready(Ok(None))
    }

    fn template(
        &self,
        _id: &TemplateId,
    ) -> impl Future<Output = Result<Template, CdrError>> + Send {
        ready(Err(CdrError::Unset))
    }

    fn commit(
        &self,
        ehr: &EhrId,
        commit: &Commit,
    ) -> impl Future<Output = Result<ContributionUid, CdrError>> + Send {
        let request_id = RequestId::random();
        if self.refuse {
            return ready(Err(CdrError::Refused {
                operation: Operation::Commit,
                status: StatusCode::UNPROCESSABLE_ENTITY,
                class: Refusal::Invalid,
                request_id,
            }));
        }
        let mut writes = self.writes.lock().unwrap();
        *writes += 1;
        let mut held = self.held.lock().unwrap();
        for composition in &commit.compositions {
            let version = format!("{}::ferroehr.test::1", Uuid::now_v7());
            held.push((
                ehr.clone(),
                version,
                serde_json::from_str(composition.get()).unwrap(),
            ));
        }
        let mut lose = self.lose_answer.lock().unwrap();
        if *lose {
            *lose = false;
            return ready(Err(CdrError::Timeout {
                operation: Operation::Commit,
                request_id,
            }));
        }
        ready(Ok(ContributionUid::new(format!("contribution-{writes}"))))
    }
}

fn committer() -> PartyProxy {
    serde_json::from_str(r#"{"_type":"PARTY_SELF"}"#).unwrap()
}

fn attempt<'a>(
    ehr: &'a EhrId,
    key: &'a CommitKey,
    composition: &Composition,
    committer: &'a PartyProxy,
) -> Attempt<'a> {
    Attempt {
        ehr,
        key,
        reads: point::Reads::Every,
        composition: serde_json::value::to_raw_value(composition).unwrap(),
        committer,
        description: Some("decision record dr-1"),
    }
}

#[tokio::test]
async fn a_first_attempt_writes_once_and_reads_the_version_back() {
    let cdr = HoldingCdr::default();
    let (ehr, key, composition, committer) = (EhrId::new(EHR), key(), composition(), committer());
    let outcome = point::attempt(&cdr, attempt(&ehr, &key, &composition, &committer))
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Committed { .. }));
    assert_eq!(1, cdr.writes());
    assert_eq!(1, cdr.compositions());
}

#[tokio::test]
async fn a_killed_commit_is_reconciled_to_exactly_one_composition() {
    let cdr = HoldingCdr::default();
    *cdr.lose_answer.lock().unwrap() = true;
    let (ehr, key, composition, committer) = (EhrId::new(EHR), key(), composition(), committer());
    let lost = point::attempt(&cdr, attempt(&ehr, &key, &composition, &committer)).await;
    assert!(
        matches!(lost, Err(AttemptError::Cdr(CdrError::Timeout { .. }))),
        "{lost:?}"
    );
    let outcome = point::attempt(&cdr, attempt(&ehr, &key, &composition, &committer))
        .await
        .unwrap();
    assert!(
        matches!(outcome, Outcome::Adopted(_)),
        "the retry adopts what the lost write left"
    );
    let again = point::attempt(&cdr, attempt(&ehr, &key, &composition, &committer))
        .await
        .unwrap();
    assert_eq!(outcome.version(), again.version());
    assert_eq!(1, cdr.writes(), "nothing is written twice");
    assert_eq!(1, cdr.compositions(), "the key holds one composition");
}

#[tokio::test]
async fn a_composition_the_cdr_holds_with_no_intent_in_the_store_is_adopted_and_never_written() {
    let ehr = EhrId::new(EHR);
    let held = "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1";
    let cdr = HoldingCdr::holding(&ehr, held, composition());
    let (key, composition, committer) = (key(), composition(), committer());
    let outcome = point::attempt(&cdr, attempt(&ehr, &key, &composition, &committer))
        .await
        .unwrap();
    assert_eq!(Outcome::Adopted(VersionUid::new(held)), outcome);
    assert_eq!(0, cdr.writes());
}

#[tokio::test]
async fn a_key_in_another_ehr_is_not_adopted() {
    let other = EhrId::new("00000000-0000-4000-8000-000000000000");
    let cdr = HoldingCdr::holding(&other, "x::ferroehr.test::1", composition());
    let (ehr, key, composition, committer) = (EhrId::new(EHR), key(), composition(), committer());
    let outcome = point::attempt(&cdr, attempt(&ehr, &key, &composition, &committer))
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Committed { .. }));
}

#[tokio::test]
async fn a_refusal_is_the_typed_failure_with_its_status_class_and_request_id() {
    let cdr = HoldingCdr {
        refuse: true,
        ..HoldingCdr::default()
    };
    let (ehr, key, composition, committer) = (EhrId::new(EHR), key(), composition(), committer());
    let refused = point::attempt(&cdr, attempt(&ehr, &key, &composition, &committer))
        .await
        .unwrap_err();
    let AttemptError::Cdr(error) = &refused else {
        panic!("{refused:?}");
    };
    assert_eq!(Some(StatusCode::UNPROCESSABLE_ENTITY), error.status());
    assert_eq!(Some(Refusal::Invalid), error.class());
    assert!(error.request_id().is_some());
    assert_eq!(0, cdr.compositions());
}

#[tokio::test]
async fn two_versions_of_one_composition_are_one_commit_named_by_the_first() {
    let ehr = EhrId::new(EHR);
    let cdr = HoldingCdr::holding(&ehr, "a::ferroehr.test::10", composition());
    for version in ["a::ferroehr.test::9", "a::ferroehr.test::11"] {
        cdr.held
            .lock()
            .unwrap()
            .push((ehr.clone(), version.to_owned(), composition()));
    }
    assert_eq!(
        Some(VersionUid::new("a::ferroehr.test::9")),
        point::lookup(&cdr, &ehr, &key(), point::Reads::Every)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn a_key_held_by_two_compositions_is_refused() {
    let ehr = EhrId::new(EHR);
    let cdr = HoldingCdr::holding(&ehr, "a::ferroehr.test::1", composition());
    cdr.held
        .lock()
        .unwrap()
        .push((ehr.clone(), "b::ferroehr.test::1".to_owned(), composition()));
    let refused = point::lookup(&cdr, &ehr, &key(), point::Reads::Every)
        .await
        .unwrap_err();
    assert!(matches!(refused, AttemptError::Ambiguous(2)));
}

// NOTE: CDS 3.0.0 draft master09, OUTPUT_TARGET: a score is written at the node its target path names.
#[test]
fn a_targets_composition_path_names_its_flat_path_and_the_fixed_category() {
    let template = CommitTemplate::from_opt14(ferrotask_testkit::seed::TEMPLATE).unwrap();
    let target = template
        .target(&format!(
            "/content[{}]{}",
            ferrotask_testkit::seed::NOTE_ARCHETYPE,
            ferrotask_testkit::seed::NOTE_TEXT_PATH
        ))
        .unwrap();
    assert_eq!("DV_TEXT", target.rm_type);
    assert!(
        template
            .target("/content[openEHR-EHR-EVALUATION.other.v1]")
            .is_none()
    );
    let mut flat = template.category();
    flat.insert("ctx/language".to_owned(), "en".into());
    flat.insert("ctx/territory".to_owned(), "NL".into());
    flat.insert("ctx/composer_name".to_owned(), "FerroTASK".into());
    flat.insert(target.flat.clone(), "2 notes".into());
    let composition = template.compose(&flat, &key(), &module(), now());
    assert!(composition.is_ok(), "{:?} {flat:?}", composition.err());
}
