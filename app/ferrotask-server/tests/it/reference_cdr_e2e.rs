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

use std::sync::Arc;
use std::time::Duration;

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cdr::feed::{ItsRestFeed, Reader as FeedReader};
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_engine::change::FeedDomain;
use ferrotask_engine::retrieve::compile::{CompiledRequirement, Fault, Reader};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_server::change::ChangeLane;
use ferrotask_server::deploy::{Deployer, Request};
use ferrotask_server::settings::Group;
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::service::Committed;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::watch::Watches;
use ferrotask_store::seal::{LookupKey, LookupKeys};
use ferrotask_testkit::containers::{Cdr, CdrKind, cdr};
use ferrotask_testkit::seed::{
    NOTE_ARCHETYPE, NOTE_TEXT_PATH, Plan, RM_VERSION, Seeded, Seeder, TEMPLATE_ID, subject,
};
use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_its::rest::client::{Credentials, RetryPolicy};
use openehr_rm::Generation;
use serde_json::value::RawValue;

use crate::deploy_e2e::approve;
use crate::settings_e2e::{
    Stores, admin, admitted, deviates_on_ehrbase, runs_against, service, stores, version,
};

const ARTEFACT: [u8; 32] = [0xa7; 32];
const TEMPLATE_HASH: [u8; 32] = [0xb7; 32];

/// The reader the change feed is granted to.
pub(crate) const READER: &str = "ferrotask";

/// The adapter over the started CDR, its authentication off.
pub(crate) fn adapter(cdr: &Cdr) -> ItsRestCdr {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(30))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(cdr.base_url()).unwrap();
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

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

pub(crate) fn lane(stores: &Stores, adapter: ItsRestCdr) -> ChangeLane<Watches> {
    ChangeLane::with_cdr(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        stores.lane(&stores.application),
        adapter,
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
    )
}

#[tokio::test]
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
            approve(&stores, &ARTEFACT, &TEMPLATE_HASH, "approved").await;
            let deployer: Deployer<ItsRestCdr> = Deployer::new(
                stores.application.clone(),
                stores.lane(&stores.application),
                Vec::new(),
            );
            let queries = [compiled.stored_query(&ARTEFACT)];
            let settings =
                RawValue::from_string(r#"{"hooks":["patient-view"]}"#.to_owned()).unwrap();
            deployer
                .deploy(
                    &adapter,
                    &Request {
                        deployment: None,
                        artefact_hash: ARTEFACT,
                        template_hashes: vec![TEMPLATE_HASH],
                        stored_queries: &queries,
                        settings: &settings,
                        set_by: "deployer",
                    },
                )
                .await
                .unwrap();
            for ehr in &seed.ehrs {
                let rows = adapter
                    .query(&compiled.request(&ARTEFACT, &ehr.ehr_id))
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
    if !admitted("the_change_feed_and_the_poller_each_see_every_seeded_commit")
        || !runs_against(
            CdrKind::Reference,
            "the_change_feed_and_the_poller_each_see_every_seeded_commit",
        )
    {
        return;
    }
    let cdr = cdr().await.unwrap();
    cdr.grant_change_feed(READER).await.unwrap();
    let stores = stores().await;
    let adapter = adapter(&cdr);
    let lane = lane(&stores, adapter.clone());
    // The first poll registers the change query and records the database
    // clock, the instant every later poll reads from.
    let first = lane.poll().await.unwrap();
    assert_eq!(0, first.applied, "nothing is committed yet");
    let seed = seeded(&cdr, 2, 3).await;
    let source = ItsRestFeed::new(adapter, FeedReader::new(READER).unwrap());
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
    )
}
