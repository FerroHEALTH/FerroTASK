// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The body case.

use ferrotask_cdr::adapter::contribution;
use ferrotask_engine::cdr::Commit;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::value::RawValue;

/// The fixture composition, 1.4 KB of canonical JSON.
const STORED: &str = include_str!(
    "../../../../tools/ferrotask-testkit/fixtures/cdr/compositions/7d44b88c-4199-4bad-97dc-d78268e01398/8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1.json"
);

/// The rounds the count is averaged over.
const ROUNDS: u64 = 200;

/// The most allocations one attempt's body may make (26 measured;
/// 83 while the attempt decoded, cloned and encoded the composition).
const ALLOCATIONS: u64 = 30;

/// One attempt's body from the stored bytes, as the commit lane makes it.
fn body(stored: &[u8], committer: &PartyProxy) -> Vec<u8> {
    let composition: Box<RawValue> = serde_json::from_slice(stored).unwrap();
    let commit = Commit {
        compositions: vec![composition],
        committer: committer.clone(),
        description: Some("decision record dr-1, artefact 00ff".to_owned()),
    };
    serde_json::to_vec(&contribution(&commit)).unwrap()
}

#[test]
fn an_attempt_s_body_stays_within_its_allocations() {
    let committer: PartyProxy = serde_json::from_str(r#"{"_type":"PARTY_SELF"}"#).unwrap();
    let stored = STORED.as_bytes();
    let _profiler = dhat::Profiler::builder().testing().build();
    let warm = body(stored, &committer);
    assert!(
        std::str::from_utf8(&warm).unwrap().contains(STORED.trim()),
        "the body carries the stored bytes"
    );
    let before = dhat::HeapStats::get().total_blocks;
    for _ in 0..ROUNDS {
        drop(body(std::hint::black_box(stored), &committer));
    }
    let made = dhat::HeapStats::get().total_blocks - before;
    eprintln!("{ROUNDS} attempts' bodies made {made} allocations");
    assert!(
        made <= ALLOCATIONS * ROUNDS,
        "{ROUNDS} attempts' bodies made {made} allocations"
    );
}
