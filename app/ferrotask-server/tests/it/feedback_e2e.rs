// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! CDS Hooks 2.0.1 Feedback against the store and the reference CDR
//! (`docs/architecture.md` sections 10.5 and 11.2): an item joins the
//! decision record of the card it answers, sealed into its chain; an
//! accepted suggestion offers each of its actions once on the worklist of
//! the clinician the card went to, and commits nothing and activates
//! nothing; an item for a card issued to another client, or never issued,
//! is refused and logged; and each card's outcomes are recorded against
//! the artefact that issued it. Each case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "the CDS Hooks wire speaks JSON")]

use std::sync::atomic::AtomicUsize;
use std::sync::{OnceLock, PoisonError};

use ferrotask_engine::worklist::Viewer;
use ferrotask_server::worklist::{self, Compartment, Query};
use ferrotask_store::hook::offers;
use ferrotask_testkit::containers::cdr;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::hooks_e2e::{Bed, CLINICIAN, SERVICE, USER, cards};
use crate::hooks_module::ACTION;
use crate::reference_cdr_e2e::{adapter, seeded};
use crate::settings_e2e::{admitted, deviates_on_ehrbase};
use crate::smart::Captured;
use crate::user_mapping_e2e::Exchange;
use crate::worklist_e2e::{Answers, no_filter};

/// Every warning the process logs from the first case that asks, which
/// the refusal case reads its own lines from.
fn logs() -> &'static Captured {
    static LOGS: OnceLock<Captured> = OnceLock::new();
    LOGS.get_or_init(|| {
        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(captured.clone())
            .finish();
        // NOTE: the suite installs no other global subscriber; a refused install leaves the lines unread and the case fails loud.
        let _installed = tracing::subscriber::set_global_default(subscriber);
        captured
    })
}

impl Bed {
    /// Posts `feedback` to `service` through client `index`.
    async fn feedback(&self, index: usize, service: &str, feedback: &Value) -> reqwest::Response {
        let route = format!("/cds-services/{service}/feedback");
        reqwest::Client::new()
            .post(format!("{}{route}", self.base))
            .bearer_auth(self.jwt(index, &route))
            .json(&json!({ "feedback": feedback }))
            .send()
            .await
            .unwrap()
    }

    /// Calls the service for `patient` through client 0 and returns its
    /// card.
    async fn card(&self, patient: &str) -> Value {
        let answered = cards(
            self.call(0, patient, Some(USER), &Uuid::new_v4().to_string())
                .await,
        )
        .await;
        assert_eq!(1, answered.len(), "{answered:?}");
        answered[0].clone()
    }
}

/// An `accepted` item for `card`'s first suggestion.
fn accepted(card: &Value) -> Value {
    json!([{
        "card": card["uuid"],
        "outcome": "accepted",
        "acceptedSuggestions": [{"id": card["suggestions"][0]["uuid"]}],
        "outcomeTimestamp": "2026-12-12T10:05:31Z"
    }])
}

/// The offers on the clinician's worklist in `compartment`.
async fn worklist_offers(bed: &Bed, compartment: Compartment<'_>) -> usize {
    let me = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let answers = Answers {
        holds: true,
        asked: AtomicUsize::new(0),
    };
    let page = worklist::query(
        bed.stores.application.pool(),
        &crate::worklist_e2e::ReadsAll,
        &answers,
        Query {
            filter: &no_filter(),
            viewer: Viewer {
                party: &me,
                roles: &[],
            },
            offset: 0,
            limit: 10,
            subject: CLINICIAN,
            kek: &crate::worklist_e2e::kek(),
            compartment,
            count: false,
        },
    )
    .await
    .unwrap();
    for offer in &page.offers {
        assert_eq!(ACTION, offer.action_name);
    }
    page.offers.len()
}

/// Checks the offer is on the clinician's worklist, and in a compartment
/// only in that of its own EHR, whose key is `key_id`.
async fn offered_by_compartment(bed: &Bed, key_id: Uuid) {
    let own: Vec<u8> = sqlx::query_scalar("SELECT ehr_index FROM subject_key WHERE key_id = $1")
        .bind(key_id)
        .fetch_one(bed.stores.application.pool())
        .await
        .unwrap();
    let (own, other) = ([own], [vec![0x5a; 32]]);
    for (compartment, shown) in [
        (Compartment::Every, 1),
        (Compartment::Ehr(Some(&own)), 1),
        (Compartment::Ehr(Some(&other)), 0),
        (Compartment::Ehr(None), 0),
    ] {
        assert_eq!(
            shown,
            worklist_offers(bed, compartment).await,
            "the offer is on the clinician's worklist, and in a compartment only of its own EHR"
        );
    }
}

async fn executions(bed: &Bed) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM work_plan_execution")
        .fetch_one(bed.stores.application.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn an_accepted_suggestion_joins_the_record_and_offers_each_action_once_and_commits_nothing() {
    if !admitted(
        "an_accepted_suggestion_joins_the_record_and_offers_each_action_once_and_commits_nothing",
    ) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(
        &[655, 657],
        "an_accepted_suggestion_joins_the_record_and_offers_each_action_once_and_commits_nothing",
        async move {
        let cdr = cdr().await.unwrap();
        let seed = seeded(&cdr, 1, 2).await;
        let bed = Bed::new(adapter(&cdr), true, Exchange).await;
        let patient = seed.ehrs[0].subject.id().to_owned();
        let card = bed.card(&patient).await;
        let uuid = Uuid::parse_str(card["uuid"].as_str().unwrap()).unwrap();
        let kept = ferrotask_store::hook::card(bed.stores.application.pool(), uuid)
            .await
            .unwrap()
            .unwrap();
        let reads = bed.records.records().len();
        let before = executions(&bed).await;
        for attempt in ["first", "repeated"] {
            let answered = bed.feedback(0, SERVICE, &accepted(&card)).await;
            assert_eq!(reqwest::StatusCode::OK, answered.status(), "{attempt}");
            let offered = offers(bed.stores.application.pool(), CLINICIAN)
                .await
                .unwrap();
            assert_eq!(
                1,
                offered.len(),
                "one offer per action, after the {attempt} acceptance"
            );
            assert_eq!(ACTION, offered[0].action_name);
            assert_eq!(kept.decision_uid, offered[0].decision_uid);
        }
        let chain = ferrotask_store::history::rows(bed.stores.application.pool(), kept.decision_uid)
            .await
            .unwrap();
        let kinds: Vec<&str> = chain.iter().map(|row| row.event_kind.as_str()).collect();
        assert_eq!(
            vec!["decision_record", "cds_feedback", "cds_feedback"],
            kinds,
            "every item joins the card's decision record"
        );
        assert!(
            chain
                .iter()
                .all(|row| row.key_id == chain[0].key_id && row.key_id.is_some()),
            "sealed under the record's own key"
        );
        assert_eq!(
            reads,
            bed.records.records().len(),
            "feedback reads and commits nothing on the CDR"
        );
        assert_eq!(before, executions(&bed).await, "feedback activates no plan");
        let key_id = chain[0].key_id.unwrap();
        offered_by_compartment(&bed, key_id).await;
        let overridden = bed.card(&patient).await;
        let answered = bed
            .feedback(
                0,
                SERVICE,
                &json!([{
                    "card": overridden["uuid"],
                    "outcome": "overridden",
                    "overrideReason": {"reason": {"system": "http://example.org/reasons", "code": "declined"}, "userComment": "Not now"},
                    "outcomeTimestamp": "2026-12-12T10:06:00Z"
                }]),
            )
            .await;
        assert_eq!(reqwest::StatusCode::OK, answered.status());
        let recorded: (i64, i64, i64) = sqlx::query_as(
            "SELECT count(*), \
             count(*) FILTER (WHERE EXISTS (SELECT FROM hook_feedback item \
               WHERE item.card_uuid = card.card_uuid AND item.outcome = 'accepted')), \
             count(*) FILTER (WHERE EXISTS (SELECT FROM hook_feedback item \
               WHERE item.card_uuid = card.card_uuid AND item.outcome = 'overridden')) \
             FROM hook_card card WHERE card.artefact_hash = $1",
        )
        .bind(bed.artefact.as_slice())
        .fetch_one(bed.stores.application.pool())
        .await
        .unwrap();
        assert_eq!(
            (2, 1, 1),
            recorded,
            "two cards issued, one accepted and one overridden, each counted once"
        );
        },
    )
    .await;
}

#[tokio::test]
async fn an_item_for_a_card_of_another_client_or_never_issued_is_refused_and_logged() {
    if !admitted("an_item_for_a_card_of_another_client_or_never_issued_is_refused_and_logged") {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(
        &[655, 657],
        "an_item_for_a_card_of_another_client_or_never_issued_is_refused_and_logged",
        async move {
            let logs = logs();
            let cdr = cdr().await.unwrap();
            let seed = seeded(&cdr, 1, 1).await;
            let bed = Bed::new(adapter(&cdr), true, Exchange).await;
            let card = bed.card(seed.ehrs[0].subject.id()).await;
            let elsewhere = bed.feedback(1, SERVICE, &accepted(&card)).await;
            assert_eq!(
                reqwest::StatusCode::BAD_REQUEST,
                elsewhere.status(),
                "another client"
            );
            let mut never = accepted(&card);
            never[0]["card"] = Uuid::new_v4().to_string().into();
            let unknown = bed.feedback(0, SERVICE, &never).await;
            assert_eq!(
                reqwest::StatusCode::BAD_REQUEST,
                unknown.status(),
                "never issued"
            );
            let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM hook_feedback")
                .fetch_one(bed.stores.application.pool())
                .await
                .unwrap();
            assert_eq!(0, recorded, "no refused item is recorded");
            assert!(
                offers(bed.stores.application.pool(), CLINICIAN)
                    .await
                    .unwrap()
                    .is_empty(),
                "a refused acceptance offers nothing"
            );
            let lines = String::from_utf8(
                logs.0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone(),
            )
            .unwrap();
            for reason in [
                "the item names a card issued to another CDS client",
                "the item names a card FerroTASK never issued",
            ] {
                assert!(lines.contains(reason), "logged: {reason}");
            }
        },
    )
    .await;
}
