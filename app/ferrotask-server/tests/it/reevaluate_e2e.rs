// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The re-evaluation of a deployed A2b module against the reference CDR
//! (`docs/architecture.md` sections 10.1 and 11.3): a new task execution
//! marks the seed's EHR, the module is evaluated under the service
//! identity, its `score` output becomes a commit point the commit lane
//! writes as a new note, the result is kept as the subject's decision
//! record with the act's `UNATTENDED_ACT_RECORD` in its chain naming the
//! committed version, and the mark is done. Each case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the deployment settings and the kept result are JSON"
)]

use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort, EhrId, VersionUid};
use ferrotask_server::audit::AccessLog;
use ferrotask_server::audit::cdr::{Recorded, Recorder};
use ferrotask_server::authority::Authority;
use ferrotask_server::cdr::background_cdr;
use ferrotask_server::commit::{Committer, UNAUTHORISED};
use ferrotask_server::declaration::{CdrDeclaration, Declaration};
use ferrotask_server::hooks::catalog::StoreCatalog;
use ferrotask_server::reevaluate::{Drained, Parts, Reevaluator};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::{decision, history, subject};
use ferrotask_testkit::containers::{CdrOptions, cdr, cdr_with};
use ferrotask_testkit::issuer::{ISSUER, TestIssuer};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::{ORIGIN, memory};
use crate::deploy_e2e::run_sql;
use crate::executing::{approve_setting, executing, kek, lookup, switch};
use crate::hooks_e2e::{Bed, deployment, prepared};
use crate::hooks_module::uploaded;
use crate::hooks_module::{SCORE_MODULE_ID, SCORE_OUTPUT, SCORE_TEXT, Signed, a2b, signed};
use crate::poll_identity_e2e::granting;
use crate::reference_cdr_e2e::{adapter, seeded};
use crate::settings_e2e::{Stores, admitted, deviates_on_ehrbase, offered};
use crate::support::read_settings;

const CLIENT: &str = "ferrotask-service";

/// Deploys the module `change` makes on `port` with its grant, the module's and the
/// deployment's ceilings at `unattended_derived` and the switch on, and
/// returns the stores, the module and its content hash.
pub(crate) async fn deployed(
    port: &ItsRestCdr,
    change: impl FnOnce(&mut Value),
) -> (Stores, Signed, [u8; 32]) {
    let (stores, served) = prepared(port).await;
    let module = signed(&served, change);
    let (artefact, template) = uploaded(
        &stores,
        (&module.text, SCORE_MODULE_ID),
        &module.keyring,
        &served,
    )
    .await;
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO automation_grant (artefact_hash, state, actions, outputs, approver, reason, risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, journal_entry, template_hashes) \
             VALUES (decode('{}', 'hex'), 'enabled', ARRAY['score'], ARRAY['{}'], 'clinician-b', 'ok', 'risk-1', 'law', 'substantial_public_interest', 'measures-1', 'dpia-1', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{}', 'hex')])",
            hex::encode(artefact),
            SCORE_OUTPUT,
            hex::encode(template)
        ),
    )
    .await;
    let deployment = deployment(
        SCORE_MODULE_ID,
        &json!({"automation_ceiling": "unattended_derived"}),
    );
    Bed::deploy(&stores, port, &deployment, &module).await;
    switch(&stores, true).await;
    (stores, module, artefact)
}

/// The recorder of the service identity's CDR calls into `log`.
fn recorder(log: AccessLog) -> Recorder {
    Recorder::new(log, ferrotask_server::audit::system(CLIENT), || {
        Some(url::Url::parse(ORIGIN).unwrap())
    })
}

/// The commit lane over `stores` under [`CLIENT`], writing to `port`, its
/// CDR calls recorded in `log`.
pub(crate) fn committer(
    stores: &Stores,
    log: AccessLog,
    port: ItsRestCdr,
) -> Committer<Recorded<ItsRestCdr>> {
    Committer::new(
        stores.application.clone(),
        recorder(log).wrap(port),
        CLIENT,
        Arc::new(kek()),
        Backoff::default(),
    )
    .with_authority(Authority::new(CdrDeclaration::new(Declaration::Declared)))
}

/// The re-evaluation over `stores` under [`CLIENT`], reading `port`, its
/// CDR calls recorded in `log`.
pub(crate) async fn reevaluator(
    stores: &Stores,
    port: ItsRestCdr,
    keyring: Keyring,
    log: AccessLog,
) -> Reevaluator {
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let recorder = recorder(log);
    let kek = Arc::new(kek());
    Reevaluator::new(Parts {
        store: stores.application.clone(),
        settings: cache,
        catalog: Arc::new(StoreCatalog::new(stores.application.clone(), keyring)),
        cdr: recorder.wrap(port),
        client_id: CLIENT.to_owned(),
        kek,
        authority: Authority::new(CdrDeclaration::new(Declaration::Declared)),
        tzdb_version: "2026f".to_owned(),
    })
}

#[tokio::test]
async fn a_new_task_of_a_marked_subject_gets_the_a2b_score_with_its_act_record() {
    const CASE: &str = "a_new_task_of_a_marked_subject_gets_the_a2b_score_with_its_act_record";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, async move {
        let cdr = cdr().await.unwrap();
        let seed = seeded(&cdr, 1, 2).await;
        let (stores, module, _) = Box::pin(deployed(&adapter(&cdr), a2b)).await;
        let ehr = seed.ehrs[0].ehr_id.as_str();
        let key = subject::key_for(stores.application.pool(), ehr, &lookup(), &kek())
            .await
            .unwrap();
        Box::pin(executing(&stores, ehr, &key)).await;
        let (log, records) = memory();
        let reevaluator = reevaluator(&stores, adapter(&cdr), module.keyring, log.clone()).await;
        let now = "2026-12-11T10:00:00+00:00[UTC]".parse().unwrap();
        assert_eq!(
            Drained {
                evaluated: 1,
                proposed: 0,
                intended: 1,
                left: 0,
                full: false
            },
            reevaluator.drain(&now).await.unwrap(),
            "the task's mark evaluates the module once and intends its score"
        );
        let attempted = committer(&stores, log, adapter(&cdr)).pass().await.unwrap();
        assert_eq!(1, attempted.len(), "{attempted:?}");
        assert!(attempted[0].result.is_ok(), "{attempted:?}");
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM reevaluation")
            .fetch_one(stores.application.pool())
            .await
            .unwrap();
        assert_eq!(0, left, "the mark is done");
        assert!(
            !records.records().is_empty(),
            "every CDR read is recorded under the service identity"
        );
        let kept: Uuid = sqlx::query_scalar(
            "SELECT instance_id FROM history WHERE event_kind = 'decision_record'",
        )
        .fetch_one(stores.application.pool())
        .await
        .unwrap();
        let version = assert_act(&stores, &key, kept).await;
        let held = adapter(&cdr)
            .composition(&EhrId::new(ehr), &VersionUid::new(version))
            .await
            .unwrap()
            .unwrap();
        let held = serde_json::to_string(held.composition()).unwrap();
        assert!(held.contains(SCORE_TEXT), "the score is the note's text");
        assert!(
            held.contains(SCORE_MODULE_ID),
            "the module is in guideline_id"
        );
    })
    .await;
}

#[tokio::test]
async fn a_cdr_that_judges_scopes_answers_the_re_evaluation_under_the_scope_it_asks_for() {
    const CASE: &str =
        "a_cdr_that_judges_scopes_answers_the_re_evaluation_under_the_scope_it_asks_for";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions::default()).await.unwrap();
    if offered(CASE, cdr.grant_system_queries(ISSUER, CLIENT).await).is_none() {
        return;
    }
    let seed = seeded(&cdr, 1, 2).await;
    let (stores, module, _) = Box::pin(deployed(&adapter(&cdr), a2b)).await;
    let ehr = seed.ehrs[0].ehr_id.as_str();
    let key = subject::key_for(stores.application.pool(), ehr, &lookup(), &kek())
        .await
        .unwrap();
    Box::pin(executing(&stores, ehr, &key)).await;
    let issuer = TestIssuer::new().unwrap();
    cdr.restart_authenticated(&issuer, "", None).await.unwrap();
    approve_setting(
        &stores,
        "cdr",
        &format!(r#"{{"base_url":"{}"}}"#, cdr.base_url()),
    )
    .await;
    let (_authorization, identity) = granting(issuer, CLIENT).await;
    let port = background_cdr(
        &identity,
        &read_settings(&stores.application).await,
        &stores.application,
    )
    .unwrap()
    .into_cdr();
    let reevaluator = reevaluator(&stores, port, module.keyring, memory().0).await;
    let now = "2026-12-11T10:00:00+00:00[UTC]".parse().unwrap();
    assert_eq!(
        Drained {
            evaluated: 1,
            proposed: 0,
            intended: 1,
            left: 0,
            full: false
        },
        reevaluator.drain(&now).await.unwrap(),
        "the module reads its data and intends its score"
    );
}

/// The unattended act records in the history of `instance`, each opened
/// under `key`.
async fn unattended_acts(stores: &Stores, key: &SubjectKey, instance: Uuid) -> Vec<Value> {
    history::rows(stores.application.pool(), instance)
        .await
        .unwrap()
        .iter()
        .filter(|row| row.event_kind == decision::UNATTENDED_ACT)
        .map(|row| {
            let body = key
                .open(
                    history::BODY_COLUMN,
                    row.seal_algorithm.as_deref().unwrap(),
                    &row.body,
                )
                .unwrap();
            serde_json::from_slice(&body).unwrap()
        })
        .collect()
}

/// Asserts the decision record `uid` kept under `key` names [`CLIENT`],
/// records no refusal of the score and carries the act record of the score
/// committed, and returns its committed version.
async fn assert_act(stores: &Stores, key: &SubjectKey, uid: Uuid) -> String {
    let kept: Value = serde_json::from_slice(
        &decision::read(stores.application.pool(), key, uid)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(CLIENT, kept["requested_by"], "{kept}");
    assert!(
        kept["messages"]
            .as_array()
            .is_none_or(|messages| messages.iter().all(|m| m["subject"] != SCORE_OUTPUT)),
        "{kept}"
    );
    let acts = unattended_acts(stores, key, uid).await;
    assert_eq!(1, acts.len(), "one act record: {acts:?}");
    let committed = &acts[0];
    assert_eq!(CLIENT, committed["actor"], "{committed}");
    assert_eq!("clinician-b", committed["authorised_by"], "{committed}");
    assert!(
        committed["authorisation"]
            .as_str()
            .is_some_and(|grant| grant.starts_with("ferrotask.eu::automation_grant.")),
        "{committed}"
    );
    assert_eq!(SCORE_OUTPUT, committed["output"], "{committed}");
    assert_eq!(SCORE_TEXT, committed["value"], "{committed}");
    committed["committed_version"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("a commit names its version: {committed}"))
        .to_owned()
}

// NOTE: docs/architecture.md section 10.3: a score's authorisation is checked again at its write.
#[tokio::test]
async fn a_score_whose_switch_is_turned_off_before_its_write_is_held_and_never_written() {
    const CASE: &str =
        "a_score_whose_switch_is_turned_off_before_its_write_is_held_and_never_written";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, async move {
        let cdr = cdr().await.unwrap();
        let seed = seeded(&cdr, 1, 2).await;
        let (stores, module, _) = Box::pin(deployed(&adapter(&cdr), a2b)).await;
        let ehr = seed.ehrs[0].ehr_id.as_str();
        let key = subject::key_for(stores.application.pool(), ehr, &lookup(), &kek())
            .await
            .unwrap();
        Box::pin(executing(&stores, ehr, &key)).await;
        let (log, _records) = memory();
        let reevaluator = reevaluator(&stores, adapter(&cdr), module.keyring, log.clone()).await;
        let now = "2026-12-11T10:00:00+00:00[UTC]".parse().unwrap();
        assert_eq!(1, reevaluator.drain(&now).await.unwrap().intended);
        switch(&stores, false).await;
        let attempted = committer(&stores, log, adapter(&cdr)).pass().await.unwrap();
        assert_eq!(1, attempted.len(), "{attempted:?}");
        let (state, class, decision): (String, Option<String>, Uuid) =
            sqlx::query_as("SELECT commit_state, refusal_class, decision_uid FROM commit_point")
                .fetch_one(stores.application.pool())
                .await
                .unwrap();
        assert_eq!(
            ("held", Some(UNAUTHORISED)),
            (state.as_str(), class.as_deref()),
            "the point waits for an operator"
        );
        assert_eq!(
            Vec::<Value>::new(),
            unattended_acts(&stores, &key, decision).await,
            "no act joins the chain"
        );
    })
    .await;
}
