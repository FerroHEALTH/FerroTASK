// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every time a signed frame names is RFC 3339 in UTC with six fractional
//! digits, and a verifier reading a frame refuses an integer and any other
//! spelling (`docs/architecture.md` section 8.5). No container is needed.

use ferrotask_store::anchor::{AnchorFrame, CheckpointFrame};
use ferrotask_store::restore::{EpochFields, LostFields, RestoreFrame};
use ferrotask_store::signed_time::SignedTime;
use serde::de::DeserializeOwned;

/// The time every frame here names, and its one form.
const MICROS: i64 = 1_765_324_800_000_100;
const FORM: &str = r#""2025-12-10T00:00:00.000100Z""#;

fn time() -> SignedTime {
    SignedTime::from_microsecond(MICROS).unwrap()
}

/// Asserts that `frame`, signed as `bytes`, names its times in the one form
/// and reads back, and that every other spelling of one time is refused.
fn one_form<T: DeserializeOwned + PartialEq + std::fmt::Debug>(frame: &T, bytes: &[u8]) {
    let text = std::str::from_utf8(bytes).unwrap();
    assert!(text.contains(FORM), "{text}");
    assert_eq!(frame, &serde_json::from_str::<T>(text).unwrap());
    for other in [
        "1765324800000100",
        r#""2025-12-10T00:00:00.0001Z""#,
        r#""2025-12-10T00:00:00Z""#,
        r#""2025-12-10T01:00:00.000100+01:00""#,
        r#""2025-12-10T00:00:00.000100000Z""#,
    ] {
        let changed = text.replacen(FORM, other, 1);
        assert!(
            serde_json::from_str::<T>(&changed).is_err(),
            "{other} in {changed}"
        );
    }
}

#[test]
fn an_anchor_names_its_time_in_the_one_form() {
    let frame = AnchorFrame {
        kind: "history_anchor".to_owned(),
        instance_id: "0194c0de-0000-7000-8000-000000000001".to_owned(),
        first_seq: 1,
        last_seq: 4,
        head_hash: "ab".repeat(32),
        anchored_at: time(),
        hash_algorithm: "sha-256".to_owned(),
    };
    one_form(&frame, &frame.bytes().unwrap());
}

#[test]
fn a_checkpoint_names_its_time_in_the_one_form() {
    let frame = CheckpointFrame {
        kind: "head_checkpoint".to_owned(),
        signed_at: time(),
        leaf_count: 2,
        merkle_root: "cd".repeat(32),
        previous_root: None,
        hash_algorithm: "sha-256".to_owned(),
    };
    one_form(&frame, &frame.bytes().unwrap());
}

#[test]
fn a_restore_epoch_names_each_time_in_the_one_form() {
    let at = SignedTime::from_microsecond(MICROS + 1).unwrap();
    let frame = RestoreFrame::RestoreEpoch(EpochFields {
        signed_at: at,
        restore_point: time(),
        restored_at: at,
        restored_root: "ef".repeat(32),
        behind_root: None,
        superseded_roots: Vec::new(),
        previous_head: "01".repeat(32),
        hash_algorithm: "sha-256".to_owned(),
    });
    one_form(&frame, &frame.bytes().unwrap());
    let text = String::from_utf8(frame.bytes().unwrap()).unwrap();
    assert!(
        text.contains(r#""signed_at":"2025-12-10T00:00:00.000101Z""#)
            && text.contains(r#""restored_at":"2025-12-10T00:00:00.000101Z""#),
        "{text}"
    );
}

#[test]
fn a_lost_instance_record_names_its_time_in_the_one_form() {
    let frame = RestoreFrame::LostInstances(LostFields {
        signed_at: time(),
        lost_instances: vec!["0194c0de-0000-7000-8000-000000000002".to_owned()],
        merkle_root: "23".repeat(32),
        previous_head: "45".repeat(32),
        hash_algorithm: "sha-256".to_owned(),
    });
    one_form(&frame, &frame.bytes().unwrap());
}
