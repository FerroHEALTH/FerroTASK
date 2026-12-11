// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The history rules of the PROC 2.0.0 draft's Conformance chapter on the
//! store's chain: an event of every class appended at its sequence number
//! (H2), sealed where it names a subject, the segments of 10,000 events
//! linked and closed once (H3), and no clinical value in any event (H5),
//! each checked by the verify step `ferrotask verify` runs.

use ferrotask_store::history::{self, EventTarget, HistoryError, SEGMENT_EVENTS};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::Store;
use ferrotask_store::verify::{self, Finding, RecordVerifier, SegmentFault};
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::json;
use uuid::Uuid;

use crate::events::{self, id};
use crate::support::{admitted, login_as, migrated, run};

const EXECUTION: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0e01);
const ITEM: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0e02);
const EHR: &str = "8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b";

/// A verifier that holds no key: the runs here write no signed record.
struct NoKeys;

impl RecordVerifier for NoKeys {
    fn verifies(&self, _: &[u8], _: &[u8], _: &[u8]) -> bool {
        false
    }
}

/// The findings of the verify step over `store`, with an empty sink.
async fn findings(store: &Store) -> Vec<Finding> {
    let directory = tempfile::tempdir().unwrap();
    let sink = Sink::File(FileSink::new(directory.path()));
    verify::verify(store.pool(), &sink, &NoKeys)
        .await
        .unwrap()
        .findings
}

fn target(subject: Option<&SubjectKey>) -> EventTarget<'_> {
    EventTarget {
        instance_id: EXECUTION,
        data_category: "default",
        subject,
    }
}

/// One event of each concrete class, the creation first.
fn every_class(sequence: i64) -> ExecutionEvent {
    let item = || id(ITEM);
    let (class, fields) = match sequence {
        1 => return events::created(sequence, EXECUTION, EHR, None),
        2 => (
            "TASK_PLAN_EXECUTION_CREATED_EVENT",
            json!({"target": item(), "to_status": "planned", "plan_id": "main", "execution_number": 1}),
        ),
        3 => (
            "ITEM_EXECUTION_CREATED_EVENT",
            json!({"item_execution": item(), "item_id": "t1", "execution_number": 1,
                "to_state": "planned", "plan_execution": item(), "is_group": false,
                "discretionary": false}),
        ),
        4 => return events::moved(sequence, ITEM, "planned", "enable", "available"),
        5 => (
            "ALLOCATION_EVENT",
            json!({"target": item(), "kind": "released"}),
        ),
        6 => (
            "DISPATCH_EVENT",
            json!({"task_execution": item(), "correlation_id": "c-1", "kind": "sent"}),
        ),
        7 => (
            "DECISION_EVENT",
            json!({"module": {"_type": "MODULE_ID", "value": "org.example::sepsis_screen.v1.2.0"},
                "bound_variables": ["risk"]}),
        ),
        8 => return events::context(sequence, "lactate"),
        9 => (
            "STRUCTURE_EVENT",
            json!({"kind": "timer_fired", "item_id": "t1"}),
        ),
        10 => (
            "EXECUTION_UPDATED_EVENT",
            json!({"target": id(EXECUTION),
                "timeline_origin": {"_type": "Iso8601_date_time", "value": "2027-01-05T08:00:00Z"}}),
        ),
        _ => return events::status(sequence, EXECUTION, "planned", "active", None),
    };
    events::event(class, sequence, &fields)
}

#[tokio::test]
async fn each_event_class_is_appended_at_its_sequence_and_sealed_where_it_names_a_subject() {
    if !admitted("each_event_class_is_appended_at_its_sequence_and_sealed_where_it_names_a_subject")
    {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = SubjectKey::generate().unwrap();
    let mut tx = application.pool().begin().await.unwrap();
    for _ in 0..11 {
        history::append_event(&mut tx, target(Some(&key)), every_class)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    let rows = history::rows(application.pool(), EXECUTION).await.unwrap();
    assert_eq!(
        (1..=11).collect::<Vec<i64>>(),
        rows.iter().map(|row| row.seq).collect::<Vec<_>>(),
        "the sequence starts at 1 with no gap (H2)"
    );
    let mut kinds: Vec<&str> = rows.iter().map(|row| row.event_kind.as_str()).collect();
    kinds.sort_unstable();
    let mut classes = history::EVENT_KINDS.to_vec();
    classes.sort_unstable();
    assert_eq!(classes, kinds, "one event of every class");
    for row in &rows {
        let sealed = row.key_id.is_some();
        let body = if sealed {
            key.open(history::BODY_COLUMN, "aes-256-gcm", &row.body)
                .unwrap()
                .to_vec()
        } else {
            row.body.clone()
        };
        let event = history::decode(&row.event_kind, &body).unwrap().unwrap();
        assert_eq!(row.seq, history::sequence(&event));
        assert_eq!(
            history::names_a_subject(&event),
            sealed,
            "{}",
            row.event_kind
        );
        assert_eq!(every_class(row.seq), event);
    }
    assert_eq!(Some(key.key_id()), rows[0].key_id);
    assert_eq!(Vec::<Finding>::new(), findings(&owner).await);
}

#[tokio::test]
async fn an_event_is_refused_unsealed_or_built_for_another_sequence() {
    if !admitted("an_event_is_refused_unsealed_or_built_for_another_sequence") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut tx = application.pool().begin().await.unwrap();
    let unsealed = history::append_event(&mut tx, target(None), |sequence| {
        events::created(sequence, EXECUTION, EHR, None)
    })
    .await;
    assert!(matches!(unsealed, Err(HistoryError::Unsealed)));
    tx.rollback().await.unwrap();
    let mut tx = application.pool().begin().await.unwrap();
    let misnumbered = history::append_event(&mut tx, target(None), |sequence| {
        events::context(sequence + 4, "lactate")
    })
    .await;
    assert!(matches!(
        misnumbered,
        Err(HistoryError::Sequence {
            expected: 1,
            found: 5
        })
    ));
    tx.rollback().await.unwrap();
    assert_eq!(
        Vec::<history::Row>::new(),
        history::rows(owner.pool(), EXECUTION).await.unwrap()
    );
}

#[tokio::test]
async fn segments_hold_ten_thousand_events_link_and_never_change_once_closed() {
    if !admitted("segments_hold_ten_thousand_events_link_and_never_change_once_closed") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut tx = application.pool().begin().await.unwrap();
    for _ in 0..25_000 {
        history::append_event(&mut tx, target(None), |sequence| {
            events::context(sequence, "lactate")
        })
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    let segments = history::segments(owner.pool(), EXECUTION).await.unwrap();
    assert_eq!(3, segments.len(), "25,000 events fill three segments (H3)");
    let ranges: Vec<(i64, Option<i64>)> = segments
        .iter()
        .map(|segment| (segment.first_sequence, segment.last_sequence))
        .collect();
    assert_eq!(
        vec![
            (1, Some(SEGMENT_EVENTS)),
            (10_001, Some(20_000)),
            (20_001, None)
        ],
        ranges
    );
    assert_eq!(None, segments[0].previous_segment);
    assert_eq!(Some(segments[0].uid.clone()), segments[1].previous_segment);
    assert_eq!(Some(segments[1].uid.clone()), segments[2].previous_segment);
    assert_eq!(Vec::<Finding>::new(), findings(&owner).await);

    // A closed segment never changes, whoever asks.
    let first = segments[0].uid.value().to_owned();
    assert!(
        run(
            &owner,
            format!("UPDATE history_segment SET last_seq = 9000 WHERE segment_id = '{first}'"),
        )
        .await
        .is_err()
    );

    // The work plan execution's end closes the open segment for good.
    let mut tx = application.pool().begin().await.unwrap();
    history::append_event(&mut tx, target(None), |sequence| {
        events::status(sequence, EXECUTION, "active", "completed", None)
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let ended: (Option<i64>, bool) = sqlx::query_as(
        "SELECT last_seq, ends_execution FROM history_segment \
         WHERE instance_id = $1 AND first_seq = 20001",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!((Some(25_001), true), ended);
    assert_eq!(Vec::<Finding>::new(), findings(&owner).await);

    // A segment removed from the record is found by the verify step.
    run(
        &owner,
        format!(
            "DELETE FROM history_segment WHERE instance_id = '{EXECUTION}' AND first_seq = 10001"
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        vec![Finding::Segments {
            instance_id: EXECUTION,
            fault: SegmentFault::Link {
                first_sequence: 20_001
            }
        }],
        findings(&owner).await
    );
}

#[tokio::test]
async fn no_event_holds_a_clinical_value() {
    if !admitted("no_event_holds_a_clinical_value") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = SubjectKey::generate().unwrap();
    // The run's context values are these test values; the events name the
    // variables that hold them and never the values (H5).
    let values = ["4.2 mmol/l", "38.9 Cel"];
    let mut tx = application.pool().begin().await.unwrap();
    history::append_event(&mut tx, target(Some(&key)), |sequence| {
        events::created(sequence, EXECUTION, EHR, None)
    })
    .await
    .unwrap();
    for variable in ["lactate", "temperature"] {
        history::append_event(&mut tx, target(Some(&key)), |sequence| {
            events::context(sequence, variable)
        })
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    let rows = history::rows(owner.pool(), EXECUTION).await.unwrap();
    for row in &rows {
        let stored = String::from_utf8_lossy(&row.body);
        for value in values {
            assert!(!stored.contains(value), "row {} holds {value}", row.seq);
        }
        assert!(
            !stored.contains(EHR),
            "row {} names the EHR in the clear",
            row.seq
        );
    }
}
