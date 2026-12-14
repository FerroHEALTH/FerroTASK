// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Sealing and opening a record allocate only their output.

use ferrotask_store::seal::{Column, Kek, SEAL_ALGORITHM};
use uuid::Uuid;

/// The most allocations sealing a record may make: its output alone.
const SEAL: u64 = 2;

/// The most allocations opening a record may make: its plaintext alone.
const OPEN: u64 = 1;

/// The allocations made so far.
fn blocks() -> u64 {
    dhat::HeapStats::get().total_blocks
}

#[test]
fn sealing_and_opening_a_record_allocate_only_their_output() {
    let key = Kek::new("kek-suite", &[0x4b; 32])
        .unwrap()
        .generate_key()
        .unwrap();
    let column = Column::row("item_execution.record", Uuid::from_u128(0x5ea1));
    let _profiler = dhat::Profiler::builder().testing().build();
    let before = blocks();
    let sealed = key.seal(column, b"{\"_type\":\"TASK_EXECUTION\"}").unwrap();
    let sealing = blocks() - before;
    let before = blocks();
    let opened = key.open(column, SEAL_ALGORITHM, &sealed).unwrap();
    let opening = blocks() - before;
    assert_eq!(
        b"{\"_type\":\"TASK_EXECUTION\"}".as_slice(),
        opened.as_slice()
    );
    assert!(
        sealing <= SEAL && opening <= OPEN,
        "a seal made {sealing} allocations and an open {opening}"
    );
}
