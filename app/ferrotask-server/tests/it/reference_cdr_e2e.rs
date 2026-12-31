// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK against the selected CDR, the reference CDR or EHRbase
//! (`FERROTASK_E2E_CDR`), seeded with FerroTASK's own template and synthetic
//! compositions (`docs/architecture.md` section 16): a data requirement
//! compiles against the template the CDR serves, a deployment registers its
//! stored query and the query reads the seed back, a composition committed
//! as RM 1.1.0 reads back unchanged (open question Q15), and on the
//! reference CDR the change feed and the poller each see every seeded
//! commit. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cdr::error::CdrError;
use ferrotask_cdr::feed::ItsRestFeed;
use ferrotask_engine::cdr::{CdrPort, Query, StoredQuery, Template, TemplateId};
use ferrotask_engine::change::FeedDomain;
use ferrotask_engine::history::{Attribution, Header};
use ferrotask_engine::populate::{PopulateError, Read, populate};
use ferrotask_engine::retrieve::compile::{CompiledRequirement, Fault, Reader};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_engine::retrieve::versions::{self, Standing};
use ferrotask_operator_api::settings::Group;
use ferrotask_server::change::ChangeLane;
use ferrotask_server::deploy::{Deployer, Request};
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::service::Committed;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::watch::Watches;
use ferrotask_testkit::containers::{Cdr, cdr};
use ferrotask_testkit::seed::{
    NOTE_ARCHETYPE, NOTE_TEXT_PATH, Plan, RM_VERSION, Seeded, Seeder, TEMPLATE_ID, note, subject,
};
use ferrotask_testkit::systems::FixtureSystems;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_its::rest::client::{Credentials, RetryPolicy};
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_rm::Generation;

use crate::deploy_e2e::approve;
use crate::executing::lookup;
use crate::settings_e2e::{
    Stores, admin, admitted, deviates_on_ehrbase, offered, service, stores, version,
};

const ARTEFACT: [u8; 32] = crate::deploy_e2e::EMPTY_OBJECT;
const TEMPLATE_HASH: [u8; 32] = [0xb7; 32];

/// The reader the change feed is granted to.
pub(crate) const READER: &str = "ferrotask";

/// The adapter over the started CDR, its authentication off.
pub(crate) fn adapter(cdr: &Cdr) -> ItsRestCdr {
    adapter_at(cdr.base_url())
}

/// The adapter over a CDR at `url`, its authentication off, trying each call once.
pub(crate) fn adapter_at(url: &str) -> ItsRestCdr {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(30))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(url).unwrap();
    ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unchecked"),
    )
    .unwrap()
}

pub(crate) async fn seeded(cdr: &Cdr, ehrs: usize, compositions_per_ehr: usize) -> Seeded {
    Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs,
            compositions_per_ehr,
            concurrency: 8,
        })
        .await
        .unwrap()
}

/// The deployment's templates, as the CDR serves them.
async fn templates(adapter: &ItsRestCdr) -> Templates {
    let Template::Adl14(xml) = adapter
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
        .unwrap()
    else {
        panic!("an ADL 1.4 template");
    };
    Templates::new([openehr_its::opt14::from_xml(&xml).unwrap()]).unwrap()
}

/// A requirement over the seeded notes, reading the element at `path`.
fn requirement(path: &str) -> DataRequirement {
    serde_json::from_str(&format!(
        r#"{{"_type": "DATA_REQUIREMENT", "name": "notes",
            "archetype_id": "{NOTE_ARCHETYPE}", "template_id": "{TEMPLATE_ID}",
            "elements": [{{"_type": "ELEMENT_BINDING", "name": "text",
              "path": "{path}", "rm_type": "DV_TEXT"}}],
            "cardinality": "many"}}"#
    ))
    .unwrap()
}

pub(crate) fn lane(stores: &Stores, adapter: ItsRestCdr) -> ChangeLane<Watches> {
    ChangeLane::with_cdr(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        stores.lane(&stores.application),
        adapter,
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
        crate::access::recorder(&crate::access::memory().0),
    )
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn a_deployed_requirement_compiles_against_the_seeded_cdr_and_reads_its_notes() {
    if !admitted("a_deployed_requirement_compiles_against_the_seeded_cdr_and_reads_its_notes") {
        return;
    }
    deviates_on_ehrbase(
        &[655],
        "a_deployed_requirement_compiles_against_the_seeded_cdr_and_reads_its_notes",
        async move {
            let cdr = cdr().await.unwrap();
            let seed = seeded(&cdr, 3, 4).await;
            let adapter = adapter(&cdr);
            let templates = templates(&adapter).await;
            let compiled = CompiledRequirement::compile(
                &requirement(NOTE_TEXT_PATH),
                Reader::Retrieve,
                Generation::V1_2,
                &templates,
                "/data_requirements/0",
            )
            .unwrap();
            let refused = CompiledRequirement::compile(
                &requirement("/data[at0001]/items[at0009]/value"),
                Reader::Retrieve,
                Generation::V1_2,
                &templates,
                "/data_requirements/0",
            )
            .unwrap_err();
            assert!(
                matches!(refused.fault(), Fault::PathUnresolved(_)),
                "a path the served template does not hold is refused: {refused:?}"
            );
            let stores = stores().await;
            approve(&stores, b"{}", &TEMPLATE_HASH, "approved").await;
            let deployer =
                Deployer::new(stores.application.clone(), stores.lane(&stores.application));
            let queries = [compiled.stored_query()];
            let settings = crate::hooks_e2e::deployment(
                "org.example::deployed.v1.0.0",
                &serde_json::json!({}),
            );
            deployer
                .deploy(
                    &adapter,
                    &Request {
                        deployment: None,
                        artefact_hash: ARTEFACT,
                        template_hashes: vec![TEMPLATE_HASH],
                        stored_queries: &queries,
                        watches: &[],
                        settings: &settings,
                        set_by: "deployer",
                    },
                )
                .await
                .unwrap();
            for ehr in &seed.ehrs {
                let rows = adapter
                    .query(
                        &compiled
                            .request(
                                &ehr.ehr_id,
                                &"2026-03-31T10:00:00+00:00[UTC]"
                                    .parse::<jiff::ZonedDateTime>()
                                    .unwrap(),
                            )
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    ehr.versions.len(),
                    rows.rows.len(),
                    "the stored query reads every note of the EHR and no other's"
                );
            }
        },
    )
    .await;
}

#[tokio::test]
async fn a_requirement_compiles_against_the_template_the_cdr_serves() {
    if !admitted("a_requirement_compiles_against_the_template_the_cdr_serves") {
        return;
    }
    let cdr = cdr().await.unwrap();
    seeded(&cdr, 1, 0).await;
    let templates = templates(&adapter(&cdr)).await;
    let compile = |path: &str| {
        CompiledRequirement::compile(
            &requirement(path),
            Reader::Retrieve,
            Generation::V1_2,
            &templates,
            "/data_requirements/0",
        )
    };
    assert!(compile(NOTE_TEXT_PATH).is_ok(), "the note's text resolves");
    let refused = compile("/data[at0001]/items[at0009]/value").unwrap_err();
    assert!(
        matches!(refused.fault(), Fault::PathUnresolved(_)),
        "a path the served template does not hold is refused: {refused:?}"
    );
}

#[tokio::test]
async fn a_composition_committed_as_rm_1_1_0_reads_back_unchanged() {
    if !admitted("a_composition_committed_as_rm_1_1_0_reads_back_unchanged") {
        return;
    }
    let cdr = cdr().await.unwrap();
    let seed = seeded(&cdr, 1, 1).await;
    let ehr = &seed.ehrs[0];
    let read = adapter(&cdr)
        .composition(&ehr.ehr_id, &ehr.versions[0])
        .await
        .unwrap()
        .expect("the committed composition");
    let details = read
        .composition()
        .archetype_details
        .as_ref()
        .expect("the root's archetype details");
    assert_eq!(
        RM_VERSION, details.rm_version,
        "the CDR keeps the RM release the composition was committed as"
    );
    assert_eq!(
        Some(TEMPLATE_ID),
        details.template_id.as_ref().map(|id| id.value.as_str())
    );
}

/// The note `index` as a form saves it half way: no composer, language,
/// territory or category, and an entry that names no subject.
#[expect(
    clippy::disallowed_types,
    reason = "a test edits the canonical JSON of a composition"
)]
fn half_filled(index: usize) -> String {
    let mut form: serde_json::Value = serde_json::from_str(&note(index)).unwrap();
    for member in ["composer", "language", "territory", "category"] {
        form.as_object_mut().unwrap().remove(member);
    }
    for entry in form["content"].as_array_mut().unwrap() {
        entry.as_object_mut().unwrap().remove("subject");
    }
    form.to_string()
}

// NOTE: CDS 3.0.0 draft master06, "Candidates, rows and the anchor": a saved draft is passed over for the finished version below it, and a draft alone is no candidate; the CDR's own query finds both.
#[tokio::test]
async fn a_draft_saved_on_the_cdr_is_passed_over_for_the_finished_version() {
    const CASE: &str = "a_draft_saved_on_the_cdr_is_passed_over_for_the_finished_version";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase refuses a half-filled draft (#1506) and a query over every version (#1502).
    deviates_on_ehrbase(&[1506, 1502], CASE, a_draft_is_passed_over()).await;
}

/// The body of the saved draft's case.
async fn a_draft_is_passed_over() {
    let cdr = cdr().await.unwrap();
    let seed = seeded(&cdr, 1, 2).await;
    let ehr = &seed.ehrs[0];
    let seeder = Seeder::new(cdr.base_url()).unwrap();
    let over = seeder
        .draft(&ehr.ehr_id, Some(&ehr.versions[0]), &half_filled(7))
        .await
        .unwrap();
    let alone = seeder
        .draft(&ehr.ehr_id, None, &half_filled(8))
        .await
        .unwrap();
    let adapter = adapter(&cdr);
    let compiled = CompiledRequirement::compile(
        &requirement(NOTE_TEXT_PATH),
        Reader::Retrieve,
        Generation::V1_2,
        &templates(&adapter).await,
        "/data_requirements/0",
    )
    .unwrap();
    adapter
        .register_query(&compiled.stored_query())
        .await
        .unwrap();
    let now: jiff::ZonedDateTime = "2026-03-31T10:00:00+00:00[UTC]".parse().unwrap();
    let rows = adapter
        .query(&compiled.request(&ehr.ehr_id, &now).unwrap())
        .await
        .unwrap();
    assert_eq!(4, rows.rows.len(), "each version that holds the entry");
    let named = versions::named::<CdrError>(&rows).unwrap();
    let found = versions::read(&adapter, &ehr.ehr_id, named).await.unwrap();
    let held = found.held;
    assert!(
        held.iter().all(|version| version.committed.is_some()),
        "the CDR says when it committed each version"
    );
    let mut read: Vec<_> = held
        .iter()
        .map(|version| (version.uid.as_str().to_owned(), version.standing))
        .collect();
    read.sort_by(|a, b| a.0.cmp(&b.0));
    let mut expected = vec![
        (ehr.versions[0].as_str().to_owned(), Standing::Read),
        (over.as_str().to_owned(), Standing::Unfinished),
        (ehr.versions[1].as_str().to_owned(), Standing::Read),
        (alone.as_str().to_owned(), Standing::Unfinished),
    ];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(expected, read);
}

/// An external variable of every note's text, populated by the stored
/// query `name`.
fn notes_variable(name: &str) -> ExternalVariable {
    serde_json::from_str(&format!(
        r#"{{"_type": "EXTERNAL_VARIABLE", "name": "notes", "type": "List<DV_TEXT>",
            "patient_derived": true, "output": "note", "refresh": "on_use",
            "populating_call": {{"_type": "QUERY_CALL", "query_name": "{name}",
              "query_version": "1.0.0"}}}}"#
    ))
    .unwrap()
}

// NOTE: PROC 2.0.0 draft, QUERY_CALL: the stored query runs with ehr_id bound to the EHR the
// value is read against, and a refused query sets no value and names the CDR's status.
#[tokio::test]
async fn an_external_variable_reads_its_stored_query_from_the_cdr() {
    if !admitted("an_external_variable_reads_its_stored_query_from_the_cdr") {
        return;
    }
    deviates_on_ehrbase(
        &[655],
        "an_external_variable_reads_its_stored_query_from_the_cdr",
        async move {
            let cdr = cdr().await.unwrap();
            let seed = seeded(&cdr, 2, 3).await;
            let adapter = adapter(&cdr);
            let query = Query::new("eu.ferrotask.e2e::note_texts", "1.0.0");
            adapter
                .register_query(&StoredQuery::new(
                    query.clone(),
                    format!(
                        "SELECT e{NOTE_TEXT_PATH} AS note FROM EHR h[ehr_id/value=$ehr_id] \
                         CONTAINS COMPOSITION c CONTAINS EVALUATION e[{NOTE_ARCHETYPE}]"
                    ),
                ))
                .await
                .unwrap();
            let execution = HierObjectId::new("6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10").unwrap();
            let now: jiff::ZonedDateTime = "2027-01-04T09:30:00+01:00[Europe/Amsterdam]"
                .parse()
                .unwrap();
            let header = Header::new(&now, Attribution::system());
            let inputs = BTreeMap::new();
            let ehr = &seed.ehrs[0];
            let read = |variable| Read {
                variable,
                work_plan_execution: &execution,
                scope: None,
                ehr: &ehr.ehr_id,
                inputs: &inputs,
                previous: None,
                header: &header,
            };
            let systems = FixtureSystems::default();
            let notes = notes_variable(query.name());
            let populated = populate(&read(&notes), &adapter, &systems).await.unwrap();
            assert_eq!(ValueState::Present, populated.value.state);
            let texts = populated
                .value
                .value
                .as_deref()
                .and_then(|value| value.as_array())
                .expect("a list");
            assert_eq!(
                ehr.versions.len(),
                texts.len(),
                "every note of the EHR and no other's"
            );
            let unregistered = notes_variable("eu.ferrotask.e2e::never_registered");
            let refused = populate(&read(&unregistered), &adapter, &systems)
                .await
                .unwrap_err();
            let PopulateError::Query(failure) = &refused else {
                panic!("the CDR's refusal: {refused:?}");
            };
            assert!(
                failure
                    .status()
                    .is_some_and(|status| status.is_client_error()),
                "the refusal carries the CDR's status: {failure:?}"
            );
        },
    )
    .await;
}

#[tokio::test]
async fn a_seeded_subject_resolves_to_its_ehr_and_an_unknown_one_to_none() {
    if !admitted("a_seeded_subject_resolves_to_its_ehr_and_an_unknown_one_to_none") {
        return;
    }
    deviates_on_ehrbase(
        &[657],
        "a_seeded_subject_resolves_to_its_ehr_and_an_unknown_one_to_none",
        async move {
            let cdr = cdr().await.unwrap();
            let seed = seeded(&cdr, 2, 0).await;
            let adapter = adapter(&cdr);
            for ehr in &seed.ehrs {
                assert_eq!(
                    Some(&ehr.ehr_id),
                    adapter.ehr_of(&ehr.subject).await.unwrap().as_ref(),
                    "the subject resolves to the EHR created for it"
                );
            }
            assert_eq!(
                None,
                adapter.ehr_of(&subject(99)).await.unwrap(),
                "a subject with no EHR resolves to none"
            );
        },
    )
    .await;
}

#[tokio::test]
async fn the_change_feed_and_the_poller_each_see_every_seeded_commit() {
    const CASE: &str = "the_change_feed_and_the_poller_each_see_every_seeded_commit";
    if !admitted(CASE) {
        return;
    }
    let cdr = cdr().await.unwrap();
    if offered(CASE, cdr.grant_change_feed(READER).await).is_none() {
        return;
    }
    let stores = stores().await;
    let adapter = adapter(&cdr);
    let lane = lane(&stores, adapter.clone());
    // The first poll registers the change query and records the database
    // clock, the instant every later poll reads from.
    let first = lane.poll().await.unwrap();
    assert_eq!(0, first.applied, "nothing is committed yet");
    let seed = seeded(&cdr, 2, 3).await;
    let source = ItsRestFeed::new(adapter, ferrotask_cdr::feed::Reader::new(READER).unwrap());
    let round = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(None, round.stopped, "the granted feed is served");
    assert_eq!(
        seed.compositions() + seed.ehrs.len(),
        round.applied,
        "every commit is one feed event: each composition and each EHR's first status"
    );
    assert!(round.acknowledged.is_some(), "the round acknowledges");
    let again = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(0, again.applied, "an acknowledged feed has nothing new");
    let polled = lane.poll().await.unwrap();
    assert_eq!(
        seed.compositions(),
        polled.applied,
        "the change query reads every composition commit"
    );
    assert!(polled.since.is_some(), "the poll position moves");
}

#[tokio::test]
async fn without_a_granted_feed_the_lane_polls_with_aql_and_sees_every_commit() {
    if !admitted("without_a_granted_feed_the_lane_polls_with_aql_and_sees_every_commit") {
        return;
    }
    deviates_on_ehrbase(
        &[654, 655],
        "without_a_granted_feed_the_lane_polls_with_aql_and_sees_every_commit",
        async move {
            let cdr = cdr().await.unwrap();
            let stores = stores().await;
            let lane = reading(&stores, adapter(&cdr)).await;
            // The first tick finds no feed granted to the configured
            // reader, polls, and records the instant every later poll reads
            // from.
            assert!(!lane.tick().await.failed, "the first tick polls");
            let first = ferrotask_store::poll::since(stores.application.pool())
                .await
                .unwrap();
            let seed = seeded(&cdr, 2, 3).await;
            assert!(!lane.tick().await.failed, "the tick polls again");
            let moved = ferrotask_store::poll::since(stores.application.pool())
                .await
                .unwrap();
            assert!(moved > first, "the tick's poll moved the position");
            // Read the window again from the first position: the change
            // query sees every composition committed since.
            ferrotask_store::poll::rewind(stores.application.pool(), first)
                .await
                .unwrap();
            let polled = lane.poll().await.unwrap();
            assert_eq!(
                seed.compositions(),
                polled.applied,
                "the change query reads every composition commit"
            );
        },
    )
    .await;
}

/// A change lane over `adapter` whose `cdr` setting names [`READER`] as its
/// change feed reader, approved by two administrators.
pub(crate) async fn reading(stores: &Stores, adapter: ItsRestCdr) -> ChangeLane<Watches> {
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let settings = service(stores, false);
    let seeded_version = version(&stores.application, Group::Cdr).await;
    let value = format!(r#"{{"change_feed_reader":"{READER}"}}"#);
    let Committed::Proposed { proposal } = settings
        .propose(&admin("a1"), Group::Cdr, seeded_version, &value)
        .await
        .unwrap()
    else {
        panic!("a security change is proposed first");
    };
    settings.approve(&admin("a2"), proposal).await.unwrap();
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    ChangeLane::with_cdr(
        stores.application.clone(),
        cache,
        stores.lane(&stores.application),
        adapter,
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
        crate::access::recorder(&crate::access::memory().0),
    )
}
