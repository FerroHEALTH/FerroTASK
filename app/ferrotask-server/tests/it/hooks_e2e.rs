// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's CDS Service against the store and a CDR
//! (`docs/architecture.md` sections 11.2, 11.3 and 11.5; CDS Hooks 2.0.1).
//!
//! A published decision module deployed for `patient-view` is listed by
//! discovery and answers a hook call with its card, rendered by the CDS
//! 3.0.0 draft's table (master09) and kept with its decision record, the
//! calling client's `iss`, the hook instance and the mapped user. Every CDR
//! call's access record names the CDS client and the hook instance, and a
//! user calling through two clients is exchanged a token per client. A
//! patient with no EHR completes with no card, a halted artefact answers
//! `503` with no `Retry-After`, and each CDR answer of the status table
//! answers its own status. Each case says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the CDS Hooks wire and the stub servers speak JSON"
)]

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use ehds_logging::record::Acting;
use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrohealth_smart::sender::replay::MemoryReplayStore;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::onward::CdrOnward;
use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_server::deploy::{Deployer, Request};
use ferrotask_server::hooks::catalog::StoreCatalog;
use ferrotask_server::hooks::{Hooks, Parts, router};
use ferrotask_server::settings::Group;
use ferrotask_server::settings::migrate::run as migrate;
use ferrotask_server::settings::schema::CdsClient;
use ferrotask_server::settings::service::Committed;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::smart::cds::{CdsTrust, Clients};
use ferrotask_server::smart::user::CdsUsers;
use ferrotask_server::user_mapping::UserMappings;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_testkit::containers::cdr;
use ferrotask_testkit::issuer::{AUDIENCE as ISSUED_AUDIENCE, TestIssuer};
use ferrotask_testkit::seed::{SUBJECT_NAMESPACE, TEMPLATE_ID};
use ferrotask_testkit::statements;
use ferrotask_testkit::timed::{P99_SAMPLES, p99, timed_enabled};
use ferrotask_tp::source::DefinitionSource;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde_json::{Value, json};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request as Posted, Respond, ResponseTemplate};

use crate::access::{Memory, memory};
use crate::cds_trust::{Claims, ClientKey, EPD, key_set};
use crate::deploy_e2e::run;
use crate::hooks_module::{CARD, MODULE_ID, SUGGESTION, signed};
use crate::reference_cdr_e2e::{adapter, seeded};
use crate::settings_e2e::{Stores, admin, admitted, deviates_on_ehrbase, offered, service, stores};
use crate::user_mapping_e2e::{AUDIENCE, Exchange, exchanges, onward_to};

/// The second CDS client.
pub(crate) const EPD_B: &str = "https://epd-b.example";

/// The user both clients name.
pub(crate) const USER: &str = "Practitioner/123";

/// The CDR subject the user is mapped to.
pub(crate) const CLINICIAN: &str = "cdr-clinician-1";

/// The service the deployment binds.
pub(crate) const SERVICE: &str = "notes";

/// The scope ceiling of a hook's exchanged token: the compositions and the
/// stored queries of every template (SMART on openEHR, Resource Scopes).
const READS: &str = "user/composition-*.r user/aql-*.s";

/// The public base URL every client JWT names.
const PUBLIC: &str = "https://task.ferrotask.test";

/// The trusted clients of a case.
struct Listed(Vec<CdsClient>);

impl Clients for Listed {
    fn clients(&self) -> Vec<CdsClient> {
        self.0.clone()
    }
}

/// No Task Planning definition: the module activates no plan.
struct NoPlans;

impl DefinitionSource for NoPlans {
    fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
        None
    }
}

fn lookup() -> Arc<LookupKeys> {
    Arc::new(LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap())
}

fn kek() -> Arc<Kek> {
    Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap())
}

/// Proposes `value` for `group` and approves it by a second administrator
/// when it waits for one.
pub(crate) async fn set(stores: &Stores, group: Group, value: &str) {
    let settings = service(stores, false);
    let version = crate::settings_e2e::version(&stores.application, group).await;
    match settings
        .propose(&admin("a1"), group, version, value)
        .await
        .unwrap()
    {
        Committed::Proposed { proposal } => {
            settings.approve(&admin("a2"), proposal).await.unwrap();
        }
        Committed::Approved { .. } => {}
        other => panic!("the {group:?} value is not taken: {other:?}"),
    }
}

/// Maps `user` of `client` to `subject`, by two administrators.
async fn map(mappings: &UserMappings, client: &str, user: &str, subject: &str) {
    let proposed = mappings
        .propose(&admin("admin-a"), None, client, user, subject)
        .await
        .unwrap();
    mappings
        .approve(&admin("admin-b"), proposed.mapping_id)
        .await
        .unwrap();
}

/// Stores the module `text` with the OPT `template` it compiled against,
/// approved, and returns its content hash and the template's.
pub(crate) async fn uploaded(
    stores: &Stores,
    (text, declared_id): (&str, &str),
    keyring: &Keyring,
    template: &[u8],
) -> ([u8; 32], [u8; 32]) {
    let artefacts = Artefacts::new([template.to_vec()]).unwrap();
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &NoPlans,
    };
    let module = ModuleSet::default().load(text, &context).unwrap();
    let hash = module.content_hash();
    let template_hash: [u8; 32] =
        hex::decode(ferrotask_cds::canonical::DigestAlgorithm::Sha256.hex(template))
            .unwrap()
            .try_into()
            .unwrap();
    let (artefact, opt) = (hex::encode(hash), hex::encode(template_hash));
    let canonical = hex::encode(text.as_bytes());
    let parsed: Value = serde_json::from_str(text).unwrap();
    let classes: serde_json::Map<String, Value> = ["outputs", "actions"]
        .into_iter()
        .flat_map(|list| parsed[list].as_array().cloned().unwrap_or_default())
        .map(|item| {
            (
                item["name"].as_str().unwrap().to_owned(),
                item["action_class"].clone(),
            )
        })
        .collect();
    let classes = Value::Object(classes).to_string().replace('\'', "''");
    let opt_bytes = hex::encode(template);
    run(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{artefact}', 'hex'), 'cds', '{declared_id}', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'));
             INSERT INTO template (content_hash, template_id, content) VALUES (decode('{opt}', 'hex'), '{TEMPLATE_ID}', decode('{opt_bytes}', 'hex'));
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{artefact}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{classes}', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{opt}', 'hex')])"
        ),
    )
    .await;
    (hash, template_hash)
}

/// Migrated stores with the seed's subject namespace and locale, and the
/// bytes `cdr` serves for the seed's template, the seed's own when it
/// serves none.
pub(crate) async fn prepared(cdr: &ItsRestCdr) -> (Stores, Vec<u8>) {
    let stores = stores().await;
    migrate(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    set(
        &stores,
        Group::Cdr,
        &format!(r#"{{"subject_namespace":"{SUBJECT_NAMESPACE}"}}"#),
    )
    .await;
    set(
        &stores,
        Group::Locale,
        r#"{"default_language":"en","time_zone":"Europe/Amsterdam","territory":"NL"}"#,
    )
    .await;
    let served = match cdr
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
    {
        Ok(Template::Adl14(xml)) => xml.into_bytes(),
        _ => ferrotask_testkit::seed::TEMPLATE.as_bytes().to_vec(),
    };
    (stores, served)
}

/// The deployment settings that bind the module to `patient-view`.
pub(crate) fn binding() -> Box<serde_json::value::RawValue> {
    serde_json::value::RawValue::from_string(
        json!({
            "triggers": [{"_type": "TRIGGER_BINDING", "kind": "cds_hook", "hook": "patient-view", "service_id": SERVICE}],
            "data_category": "notes"
        })
        .to_string(),
    )
    .unwrap()
}

/// A CDS Service served on a local port, with what a case reads back.
pub(crate) struct Bed {
    /// The base URL it serves at.
    pub(crate) base: String,
    /// The stores.
    pub(crate) stores: Stores,
    /// The access records its CDR calls wrote.
    pub(crate) records: Arc<Memory>,
    /// The token endpoint and the clients' key sets.
    pub(crate) authorization: MockServer,
    /// Each client's key.
    pub(crate) keys: [ClientKey; 2],
    /// Each client's key set.
    key_sets: [MockServer; 2],
    /// The onward lane, whose cache a case may empty.
    pub(crate) onward: CdrOnward,
    /// The module's content hash.
    pub(crate) artefact: [u8; 32],
    /// The settings the service reads, which a case refreshes after a
    /// change.
    pub(crate) cache: Arc<SettingsCache>,
    /// The keys the deployed module's signature verifies under.
    pub(crate) keyring: Keyring,
}

impl Bed {
    /// Builds the service over `cdr`, which serves the seed's template, the
    /// module deployed through `deploy` when it registers on a CDR.
    pub(crate) async fn new(
        cdr: ItsRestCdr,
        deploy: bool,
        exchange: impl Respond + 'static,
    ) -> Self {
        Self::to(cdr, deploy, exchange, AUDIENCE).await
    }

    /// Builds the service as [`Bed::new`] does, its exchanged tokens for
    /// the CDR `audience` names.
    pub(crate) async fn to(
        cdr: ItsRestCdr,
        deploy: bool,
        exchange: impl Respond + 'static,
        audience: &str,
    ) -> Self {
        let (stores, served) = prepared(&cdr).await;
        let module = signed(&served, |_| {});
        let (artefact, template) =
            uploaded(&stores, (&module.text, MODULE_ID), &module.keyring, &served).await;
        Self::deploy(
            &stores,
            &cdr,
            (artefact, template),
            (deploy, binding()),
            &module,
        )
        .await;
        let authorization = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(exchange)
            .mount(&authorization)
            .await;
        let onward = onward_to(&authorization.uri(), audience, READS);
        let mappings = UserMappings::new(
            stores.application.clone(),
            stores.lane(&stores.application),
            Some(onward.clone()),
        );
        map(&mappings, EPD, USER, CLINICIAN).await;
        map(&mappings, EPD_B, USER, CLINICIAN).await;
        let keys = [
            ClientKey::new(&rcgen::PKCS_ML_DSA_65, Algorithm::MlDsa65, "epd-a-1"),
            ClientKey::new(&rcgen::PKCS_ML_DSA_65, Algorithm::MlDsa65, "epd-b-1"),
        ];
        let key_sets = [
            key_set(&[&keys[0].public]).await,
            key_set(&[&keys[1].public]).await,
        ];
        let trusted = |iss: &str, set: &MockServer| CdsClient {
            iss: iss.to_owned(),
            jku: vec![format!("{}/jwks", set.uri())],
            jwks_uri: None,
            clock_tolerance_seconds: 30,
            language: None,
            algorithms: None,
        };
        let clients = Listed(vec![
            trusted(EPD, &key_sets[0]),
            trusted(EPD_B, &key_sets[1]),
        ]);
        let cache = SettingsCache::new(stores.application.clone());
        cache.refresh().await;
        let (log, records) = memory();
        let hooks = Hooks::new(Parts {
            trust: Arc::new(CdsTrust::new(
                Some(PUBLIC.to_owned()),
                Arc::new(clients),
                Arc::new(MemoryReplayStore::with_capacity(256)),
            )),
            users: CdsUsers::new(mappings, Some(onward.clone())),
            catalog: Arc::new(StoreCatalog::new(
                stores.application.clone(),
                module.keyring.clone(),
            )),
            cdr,
            log,
            settings: Arc::clone(&cache),
            store: stores.application.clone(),
            lookup: lookup(),
            kek: kek(),
            tzdb_version: "2026f".to_owned(),
            limiter: ferrotask_server::limits::Limiter::new(cache.clone()),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = router(Arc::new(hooks));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            stores,
            records,
            authorization,
            keys,
            key_sets,
            onward,
            artefact,
            cache,
            keyring: module.keyring,
        }
    }

    /// Deploys the module: through the deployer, which registers its
    /// stored query on `cdr`, or as a row when the CDR is a stub.
    pub(crate) async fn deploy(
        stores: &Stores,
        cdr: &ItsRestCdr,
        (artefact, template): ([u8; 32], [u8; 32]),
        (register, settings): (bool, Box<serde_json::value::RawValue>),
        module: &crate::hooks_module::Signed,
    ) {
        if register {
            let loaded = {
                let mut conn = stores.application.pool().acquire().await.unwrap();
                let opt: Vec<u8> = sqlx::query_scalar("SELECT content FROM template LIMIT 1")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap();
                let artefacts = Artefacts::new([opt]).unwrap();
                ModuleSet::default()
                    .load(
                        &module.text,
                        &LoadContext {
                            keyring: &module.keyring,
                            artefacts: &artefacts,
                            definitions: &NoPlans,
                        },
                    )
                    .unwrap()
            };
            let queries: Vec<_> = loaded
                .requirements()
                .iter()
                .map(|requirement| requirement.stored_query(&artefact))
                .collect();
            Deployer::new(stores.application.clone(), stores.lane(&stores.application))
                .deploy(
                    cdr,
                    &Request {
                        deployment: None,
                        artefact_hash: artefact,
                        template_hashes: vec![template],
                        stored_queries: &queries,
                        watches: &[],
                        settings: &settings,
                        set_by: "deployer",
                    },
                )
                .await
                .unwrap();
        } else {
            run(
                &stores.owner,
                format!(
                    "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
                     VALUES ('{}', 1, decode('{}', 'hex'), '{}', 'deployer', decode(repeat('ee', 32), 'hex'))",
                    Uuid::new_v4(),
                    hex::encode(artefact),
                    settings.get()
                ),
            )
            .await;
        }
    }

    /// The JWT of client `index` (0 or 1) for the endpoint `aud`.
    pub(crate) fn jwt(&self, index: usize, aud: &str) -> String {
        let iss = [EPD, EPD_B][index];
        let kid = ["epd-a-1", "epd-b-1"][index];
        self.keys[index].jwt(
            Some(kid),
            Some("JWT"),
            Some(&format!("{}/jwks", self.key_sets[index].uri())),
            &Claims {
                iss: iss.to_owned(),
                ..Claims::now(&format!("{PUBLIC}{aud}"))
            },
        )
    }

    /// Posts a `patient-view` call for `patient` through client `index`,
    /// with the hook instance `instance`.
    pub(crate) async fn call(
        &self,
        index: usize,
        patient: &str,
        user: Option<&str>,
        instance: &str,
    ) -> reqwest::Response {
        let route = format!("/cds-services/{SERVICE}");
        let mut context = json!({"patientId": patient});
        if let Some(user) = user {
            context["userId"] = user.into();
        }
        reqwest::Client::new()
            .post(format!("{}{route}", self.base))
            .bearer_auth(self.jwt(index, &route))
            .json(&json!({"hook": "patient-view", "hookInstance": instance, "context": context}))
            .send()
            .await
            .unwrap()
    }
}

/// Returns the `cards` of a `200` answer.
pub(crate) async fn cards(response: reqwest::Response) -> Vec<Value> {
    assert_eq!(reqwest::StatusCode::OK, response.status());
    let body: Value = response.json().await.unwrap();
    assert!(body.get("systemActions").is_none(), "{body}");
    body["cards"].as_array().unwrap().clone()
}

/// Asserts that `card`, answered to [`EPD`] for the hook instance
/// `instance`, is kept beside its decision record with its suggestion.
async fn assert_kept(bed: &Bed, card: &Value, instance: &str) {
    let uuid = Uuid::parse_str(card["uuid"].as_str().unwrap()).unwrap();
    let kept = ferrotask_store::hook::card(bed.stores.application.pool(), uuid)
        .await
        .unwrap()
        .expect("the card is kept beside its decision record");
    assert_eq!(
        (EPD, instance, CLINICIAN, CARD, SERVICE),
        (
            kept.client_iss.as_str(),
            kept.hook_instance.as_str(),
            kept.cdr_subject.as_str(),
            kept.card_name.as_str(),
            kept.service_id.as_str()
        )
    );
    assert_eq!(bed.artefact.to_vec(), kept.artefact_hash);
    assert_eq!(
        vec![(
            Uuid::parse_str(card["suggestions"][0]["uuid"].as_str().unwrap()).unwrap(),
            SUGGESTION.to_owned()
        )],
        kept.suggestions
    );
    assert_eq!(
        uuid,
        Uuid::new_v5(&kept.decision_uid, CARD.as_bytes()),
        "a version 5 UUID in the namespace of the result's uid"
    );
}

/// Asserts that every access record so far names [`EPD`], the mapped user
/// acted for and the hook instance `instance`.
fn assert_recorded(bed: &Bed, instance: &str) {
    let records = bed.records.records();
    assert!(!records.is_empty(), "every CDR call is recorded");
    for record in &records {
        assert_eq!(Some(EPD), record.accessor.client_id.as_deref());
        assert_eq!(CLINICIAN, record.accessor.subject);
        assert_eq!(Some(Acting::Delegated), record.accessor.acting);
        assert_eq!(
            Some(instance),
            record
                .request
                .correlation
                .as_ref()
                .map(|c| c.value.as_str()),
            "the access record names the hook instance"
        );
    }
}

#[tokio::test]
async fn a_hook_call_answers_its_card_kept_with_the_client_the_hook_instance_and_the_user() {
    if !admitted("a_hook_call_answers_its_card_kept_with_the_client_the_hook_instance_and_the_user")
    {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], "a_hook_call_answers_its_card_kept_with_the_client_the_hook_instance_and_the_user", async move {
        let cdr = cdr().await.unwrap();
        let seed = seeded(&cdr, 1, 2).await;
        let bed = Bed::new(adapter(&cdr), true, Exchange).await;
        let listed: Value = reqwest::Client::new()
            .get(format!("{}/cds-services", bed.base))
            .bearer_auth(bed.jwt(0, "/cds-services"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            json!({"services": [{"hook": "patient-view", "title": "Notes", "description": "Show a card when the end-to-end seed's EHR holds a note, for tests only.", "id": SERVICE}]}),
            listed
        );
        let patient = seed.ehrs[0].subject.id().to_owned();
        let instance = Uuid::new_v4().to_string();
        let answered = cards(bed.call(0, &patient, Some(USER), &instance).await).await;
        assert_eq!(1, answered.len(), "{answered:?}");
        let card = &answered[0];
        assert_eq!("The record holds notes", card["summary"]);
        assert_eq!(r"The record holds 2 notes\.", card["detail"]);
        assert_eq!("FerroTASK test content", card["source"]["label"]);
        assert_eq!("at-most-one", card["selectionBehavior"]);
        assert!(card["suggestions"][0].get("actions").is_none(), "{card}");
        assert_kept(&bed, card, &instance).await;
        crate::hook_trigger::assert_same_as_trigger(&bed, &adapter(&cdr), card, &instance).await;
        assert_recorded(&bed, &instance);
        // NOTE: docs/architecture.md section 11.2: a token minted for one client never serves another.
        let exchanged = exchanges(&bed.authorization).await;
        let other = Uuid::new_v4().to_string();
        cards(bed.call(1, &patient, Some(USER), &other).await).await;
        assert_eq!(
            exchanged + 1,
            exchanges(&bed.authorization).await,
            "the second client's call is exchanged a token of its own"
        );
        let through_b: Vec<_> = bed
            .records
            .records()
            .into_iter()
            .filter(|record| {
                record
                    .request
                    .correlation
                    .as_ref()
                    .map(|c| c.value.as_str())
                    == Some(other.as_str())
            })
            .collect();
        assert!(!through_b.is_empty());
        assert!(
            through_b
                .iter()
                .all(|record| record.accessor.client_id.as_deref() == Some(EPD_B)),
            "each call's record names the client that called"
        );
        let none = cards(
            bed.call(
                0,
                "no-such-subject",
                Some(USER),
                &Uuid::new_v4().to_string(),
            )
            .await,
        )
        .await;
        assert!(
            none.is_empty(),
            "a patient with no EHR completes with no card"
        );
    })
    .await;
}

#[tokio::test]
async fn a_call_that_cannot_be_answered_gets_its_status_and_no_card_list() {
    if !admitted("a_call_that_cannot_be_answered_gets_its_status_and_no_card_list") {
        return;
    }
    let cdr = MockServer::start().await;
    let bed = Bed::new(stub_adapter(&cdr), false, Exchange).await;
    let unauthenticated = reqwest::Client::new()
        .post(format!("{}/cds-services/{SERVICE}", bed.base))
        .json(&json!({"hook": "patient-view", "hookInstance": "x", "context": {}}))
        .send()
        .await
        .unwrap();
    assert_eq!(reqwest::StatusCode::UNAUTHORIZED, unauthenticated.status());
    let unknown = reqwest::Client::new()
        .post(format!("{}/cds-services/other", bed.base))
        .bearer_auth(bed.jwt(0, "/cds-services/other"))
        .json(&json!({"hook": "patient-view", "hookInstance": "x", "context": {}}))
        .send()
        .await
        .unwrap();
    assert_eq!(reqwest::StatusCode::NOT_FOUND, unknown.status());
    for (user, case) in [
        (None, "no userId"),
        (Some("Practitioner/999"), "an unmapped user"),
    ] {
        let refused = bed.call(0, "p-1", user, "x").await;
        assert_eq!(reqwest::StatusCode::FORBIDDEN, refused.status(), "{case}");
    }
    let rows = [
        (ResponseTemplate::new(403), reqwest::StatusCode::FORBIDDEN, false),
        (
            ResponseTemplate::new(401).insert_header(
                "WWW-Authenticate",
                r#"Bearer error="insufficient_user_authentication", acr_values="http://eidas.europa.eu/LoA/substantial""#,
            ),
            reqwest::StatusCode::FORBIDDEN,
            false,
        ),
        (ResponseTemplate::new(503), reqwest::StatusCode::SERVICE_UNAVAILABLE, true),
    ];
    for (answer, status, retry) in rows {
        cdr.reset().await;
        Mock::given(method("GET"))
            .and(path("/ehr"))
            .respond_with(answer)
            .mount(&cdr)
            .await;
        let answered = bed
            .call(0, "p-1", Some(USER), &Uuid::new_v4().to_string())
            .await;
        assert_eq!(status, answered.status());
        assert_eq!(
            retry,
            answered.headers().contains_key("retry-after"),
            "{status}"
        );
        let body: Value = answered.json().await.unwrap();
        assert!(body.get("cards").is_none(), "no card list: {body}");
    }
    cdr.reset().await;
    Mock::given(method("GET"))
        .and(path("/ehr"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&cdr)
        .await;
    let absent = cards(
        bed.call(0, "p-1", Some(USER), &Uuid::new_v4().to_string())
            .await,
    )
    .await;
    assert!(absent.is_empty(), "a CDR 404 for the patient is absence");
    run(
        &bed.stores.owner,
        format!(
            "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
             VALUES ('artefact', decode('{}', 'hex'), true, 'approver', 'recall', decode(repeat('ee', 32), 'hex'))",
            hex::encode(bed.artefact)
        ),
    )
    .await;
    let halted = bed.call(0, "p-1", Some(USER), "x").await;
    assert_eq!(reqwest::StatusCode::SERVICE_UNAVAILABLE, halted.status());
    assert!(
        !halted.headers().contains_key("retry-after"),
        "a halt waits on an operator"
    );
}

/// The adapter of a CDR stub at `server`, which serves no template.
fn stub_adapter(server: &MockServer) -> ItsRestCdr {
    let url = url::Url::parse(&server.uri()).unwrap();
    switchable(Arc::new(std::sync::Mutex::new(url)))
}

/// The adapter of the CDR whose base URL `at` holds when each call is made.
fn switchable(at: Arc<std::sync::Mutex<url::Url>>) -> ItsRestCdr {
    let config = ferrotask_cdr::adapter::Config::new(
        ferrotask_cdr::adapter::client_tls(rustls::RootCertStore::empty()).unwrap(),
    )
    .with_timeout(Duration::from_secs(5))
    .with_retry(openehr_its::rest::client::RetryPolicy {
        max_attempts: 1,
        initial_backoff: Duration::from_millis(1),
        max_backoff: Duration::from_millis(1),
    });
    ItsRestCdr::new(
        &config,
        move || Some(at.lock().unwrap().clone()),
        openehr_its::rest::client::Credentials::bearer("unchecked"),
    )
    .unwrap()
}

// NOTE: docs/architecture.md sections 11.2 and 16: CI holds a cold call's statements and round trips; the perf gate's idle runner holds its p99 400 ms.
#[tokio::test]
async fn a_cold_call_runs_the_same_statements_exchange_and_cdr_calls_each_time() {
    if !admitted("a_cold_call_runs_the_same_statements_exchange_and_cdr_calls_each_time") {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(
        &[655],
        "a_cold_call_runs_the_same_statements_exchange_and_cdr_calls_each_time",
        async move {
            let cdr = cdr().await.unwrap();
            let seed = seeded(&cdr, 1, 3).await;
            let bed = Bed::new(adapter(&cdr), true, Exchange).await;
            let patient = seed.ehrs[0].subject.id().to_owned();
            cards(
                bed.call(0, &patient, Some(USER), &Uuid::new_v4().to_string())
                    .await,
            )
            .await;
            let mut counted_calls = Vec::new();
            for _ in 0..3 {
                bed.onward.forget(CLINICIAN);
                let exchanged = exchanges(&bed.authorization).await;
                let called = bed.records.records().len();
                statements::reset(bed.stores.owner.pool()).await.unwrap();
                let answered = bed
                    .call(0, &patient, Some(USER), &Uuid::new_v4().to_string())
                    .await;
                assert_eq!(1, cards(answered).await.len());
                counted_calls.push((
                    statements::count(bed.stores.owner.pool(), "task_app")
                        .await
                        .unwrap(),
                    exchanges(&bed.authorization).await - exchanged,
                    bed.records.records().len() - called,
                ));
            }
            assert!(
                counted_calls
                    .iter()
                    .all(|counts| *counts == counted_calls[0]),
                "every cold call counts alike: {counted_calls:?}"
            );
            let (counted, exchanged, called) = counted_calls[0];
            assert_eq!(1, exchanged, "a cold call pays one token exchange");
            statements::within("cds_hook_call", counted).unwrap();
            statements::within("cds_hook_cdr_calls", i64::try_from(called).unwrap()).unwrap();
        },
    )
    .await;
}

// NOTE: docs/architecture.md sections 11.2 and 16: a cold call, which signs an assertion and
// pays a token exchange, plus its evaluation, stays within p99 400 ms at the service.
#[tokio::test]
async fn a_cold_exchange_and_an_evaluation_stay_within_400_ms_at_p99() {
    if !admitted("a_cold_exchange_and_an_evaluation_stay_within_400_ms_at_p99") || !timed_enabled()
    {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(
        &[655],
        "a_cold_exchange_and_an_evaluation_stay_within_400_ms_at_p99",
        async move {
            let cdr = cdr().await.unwrap();
            let seed = seeded(&cdr, 1, 3).await;
            let bed = Bed::new(adapter(&cdr), true, Exchange).await;
            let patient = seed.ehrs[0].subject.id().to_owned();
            cards(
                bed.call(0, &patient, Some(USER), &Uuid::new_v4().to_string())
                    .await,
            )
            .await;
            let mut took = Vec::with_capacity(P99_SAMPLES);
            for _ in 0..P99_SAMPLES {
                bed.onward.forget(CLINICIAN);
                let exchanged = exchanges(&bed.authorization).await;
                let started = std::time::Instant::now();
                let answered = bed
                    .call(0, &patient, Some(USER), &Uuid::new_v4().to_string())
                    .await;
                assert_eq!(1, cards(answered).await.len());
                took.push(started.elapsed());
                assert_eq!(
                    exchanged + 1,
                    exchanges(&bed.authorization).await,
                    "a cold exchange"
                );
            }
            let p99 = p99(&took).unwrap();
            assert!(
                p99 <= Duration::from_millis(400),
                "p99 {p99:?} over the 400 ms budget"
            );
        },
    )
    .await;
}

/// The user whose own login is below the CDR's assurance minimum.
const LOW_USER: &str = "Practitioner/456";

/// The CDR subject [`LOW_USER`] is mapped to.
const LOW_CLINICIAN: &str = "cdr-clinician-low";

/// An authorization server that issues a person's token signed by the
/// testkit's issuer, its `acr` the assurance of the person's own login
/// (`docs/architecture.md` section 11.3, FerroSMART #1192).
struct Issuing(Arc<TestIssuer>);

impl Respond for Issuing {
    fn respond(&self, request: &Posted) -> ResponseTemplate {
        let form: Vec<(String, String)> = url::form_urlencoded::parse(&request.body)
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        let field = |name: &str| {
            form.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .unwrap()
        };
        let assertion = field("subject_token");
        let payload = assertion.split('.').nth(1).unwrap();
        let claims: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .unwrap(),
        )
        .unwrap();
        let subject = claims["sub"].as_str().unwrap();
        let acr = if subject == LOW_CLINICIAN {
            "http://eidas.europa.eu/LoA/low"
        } else {
            "http://eidas.europa.eu/LoA/substantial"
        };
        let exp = claims["exp"].as_i64().unwrap();
        let token = self
            .0
            .person_token(
                subject,
                "ferrotask",
                &field("scope"),
                acr,
                &[ISSUED_AUDIENCE],
                exp,
            )
            .unwrap();
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": token,
            "issued_token_type": "urn:ietf:params:oauth:token-type:access_token",
            "token_type": "Bearer",
            "expires_in": exp - claims["iat"].as_i64().unwrap(),
        }))
    }
}

/// The assurance minimum of the reference CDR (FerroEHR book,
/// `installation/config-authz.md`, `[authz.assurance]`).
const ASSURANCE: &str = r#"[authz.assurance]
minimum = "substantial"

[authz.assurance.levels]
"http://eidas.europa.eu/LoA/substantial" = "substantial"
"http://eidas.europa.eu/LoA/low" = "low"
"#;

// NOTE: docs/architecture.md section 11.3: the exchanged token carries the acr of the clinician's
// own login, and a login below the CDR's minimum answers the hook 403.
#[tokio::test]
async fn a_login_that_meets_the_assurance_minimum_gets_cards_and_one_below_it_gets_403() {
    const CASE: &str =
        "a_login_that_meets_the_assurance_minimum_gets_cards_and_one_below_it_gets_403";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr().await.unwrap();
    let seed = seeded(&cdr, 1, 2).await;
    let at = Arc::new(std::sync::Mutex::new(
        url::Url::parse(cdr.base_url()).unwrap(),
    ));
    let issuer = Arc::new(TestIssuer::new().unwrap());
    let bed = Bed::to(
        switchable(Arc::clone(&at)),
        true,
        Issuing(Arc::clone(&issuer)),
        ISSUED_AUDIENCE,
    )
    .await;
    let mappings = UserMappings::new(
        bed.stores.application.clone(),
        bed.stores.lane(&bed.stores.application),
        None,
    );
    map(&mappings, EPD, LOW_USER, LOW_CLINICIAN).await;
    if offered(
        CASE,
        cdr.restart_authenticated(&issuer, ASSURANCE, None).await,
    )
    .is_none()
    {
        return;
    }
    *at.lock().unwrap() = url::Url::parse(cdr.base_url()).unwrap();
    let patient = seed.ehrs[0].subject.id().to_owned();
    let met = cards(
        bed.call(0, &patient, Some(USER), &Uuid::new_v4().to_string())
            .await,
    )
    .await;
    assert_eq!(1, met.len(), "a login at the minimum gets the card");
    let below = bed
        .call(0, &patient, Some(LOW_USER), &Uuid::new_v4().to_string())
        .await;
    assert_eq!(reqwest::StatusCode::FORBIDDEN, below.status());
    assert!(!below.headers().contains_key("retry-after"));
}

// NOTE: docs/architecture.md sections 11.2 and 25.6: a call over its client's concurrency limit
// answers 503 with Retry-After, and the permit goes back when the call in flight ends.
#[tokio::test]
async fn a_call_over_its_clients_concurrency_limit_answers_503_with_retry_after() {
    if !admitted("a_call_over_its_clients_concurrency_limit_answers_503_with_retry_after") {
        return;
    }
    let cdr = MockServer::start().await;
    let bed = Bed::new(stub_adapter(&cdr), false, Exchange).await;
    set(
        &bed.stores,
        Group::Limits,
        r#"{"per_cds_client":1,"per_api_client":8}"#,
    )
    .await;
    bed.cache.refresh().await;
    Mock::given(method("GET"))
        .and(path("/ehr"))
        .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_millis(1500)))
        .mount(&cdr)
        .await;
    let instance = Uuid::new_v4().to_string();
    let first = bed.call(0, "p-1", Some(USER), &instance);
    let second = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        bed.call(0, "p-1", Some(USER), &Uuid::new_v4().to_string())
            .await
    };
    let (first, second) = tokio::join!(first, second);
    assert!(
        cards(first).await.is_empty(),
        "the call in flight is answered"
    );
    assert_eq!(reqwest::StatusCode::SERVICE_UNAVAILABLE, second.status());
    assert!(second.headers().contains_key("retry-after"), "Retry-After");
    let body: Value = second.json().await.unwrap();
    assert!(body.get("cards").is_none(), "no card list: {body}");
    let after = bed
        .call(0, "p-1", Some(USER), &Uuid::new_v4().to_string())
        .await;
    assert!(cards(after).await.is_empty(), "the permit went back");
}
