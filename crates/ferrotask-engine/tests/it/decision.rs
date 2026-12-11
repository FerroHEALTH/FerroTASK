// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use ferrotask_engine::decision::digest::{DigestKey, KeyRing};
use ferrotask_engine::decision::{
    Actor, ArtefactRef, Automation, AutomationClass, Cause, DecisionRecord, EntryRef, Outcome,
    Output, OutputValue, Reason, RuleOutcome, Snapshots,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// An invented EHR id, never a real one.
const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

fn ring() -> KeyRing {
    KeyRing::new(DigestKey::new("digest-2026-12", b"test-key-0123456789abcdef0123456789").unwrap())
}

fn entry(version: &str) -> EntryRef {
    EntryRef {
        ehr_id: EHR.to_owned(),
        composition_version_uid: format!("{version}::ferroehr.test::1"),
        path: "/data[at0001]/events[at0002]/data[at0003]/items[at0024]".to_owned(),
    }
}

fn record() -> DecisionRecord {
    DecisionRecord::new(
        ArtefactRef {
            id: "CKID_U25_EGFR".to_owned(),
            version_label: "v0.1.0".to_owned(),
            content_hash: "0".repeat(64),
        },
        Timestamp::from_second(1_765_270_800)
            .unwrap()
            .to_zoned_datetime(TimeZone::UTC),
        Automation {
            class: AutomationClass::A2a,
            grant: None,
        },
        Actor::Person {
            subject: "practitioner-test-1".to_owned(),
        },
    )
}

#[test]
fn the_record_carries_every_field_of_section_8_4() {
    let mut record = record();
    record.read(
        "gt0005",
        entry("a1"),
        br#"{"magnitude":1.2,"units":"mg/dL"}"#,
        &ring(),
        Snapshots::Off,
    );
    record.rules.push(RuleOutcome {
        rule: "gt0010".to_owned(),
        outcome: Outcome::Unknown,
        reason: Reason::Unknown {
            assertion: 0,
            inputs: vec!["gt0005".to_owned()],
            cause: Cause::Binding {
                binding: "gt0004".to_owned(),
            },
        },
    });
    record.outputs.push(Output {
        element: "gt0014".to_owned(),
        path: "/data[at0001]/events[at0002]/data[at0003]/items[at0004]".to_owned(),
        value: OutputValue::Unknown {
            because_of: Cause::Binding {
                binding: "gt0021".to_owned(),
            },
        },
    });
    let json = serde_json::to_string(&record).unwrap();
    for field in [
        "artefact",
        "content_hash",
        "engine_version",
        "instant",
        "inputs",
        "composition_version_uid",
        "digest",
        "algorithm",
        "key_id",
        "rules",
        "outcome",
        "reason",
        "outputs",
        "because_of",
        "automation",
        "actor",
    ] {
        assert!(
            json.contains(&format!("\"{field}\"")),
            "{field} is recorded: {json}"
        );
    }
    assert!(
        json.contains(r#""algorithm":"hmac-sha-256""#),
        "each digest names its algorithm: {json}"
    );
    assert_eq!(
        env!("CARGO_PKG_VERSION"),
        record.engine_version,
        "the engine version"
    );
    let back: DecisionRecord = serde_json::from_str(&json).unwrap();
    assert_eq!(record, back, "the record reads back");
}

#[test]
fn an_input_keeps_a_keyed_digest_and_no_value_by_default() {
    let mut record = record();
    let value = br#"{"magnitude":171,"units":"cm"}"#;
    record.read("gt0025", entry("b1"), value, &ring(), Snapshots::default());
    let input = &record.inputs[0];
    assert_eq!("digest-2026-12", input.digest.key_id(), "the key id");
    assert_eq!(None, input.snapshot, "no snapshot unless turned on");
    assert_eq!(
        Ok(true),
        ring().verify(value, &input.digest),
        "the digest proves the value"
    );
    let json = serde_json::to_string(&record).unwrap();
    assert!(!json.contains("171"), "no value in the record: {json}");
    record.read("gt0025", entry("b2"), value, &ring(), Snapshots::On);
    assert_eq!(
        Some(value.to_vec()),
        record.inputs[1].snapshot,
        "the opt-in keeps the canonical JSON"
    );
}

#[test]
fn debug_names_no_subject_identifier_and_no_snapshot() {
    let mut record = record();
    record.read("gt0025", entry("c1"), b"171", &ring(), Snapshots::On);
    let rendered = format!("{record:?}");
    for hidden in [EHR, "c1::ferroehr.test::1", "practitioner-test-1", "171"] {
        assert!(
            !rendered.contains(hidden),
            "{hidden} is not rendered: {rendered}"
        );
    }
}
