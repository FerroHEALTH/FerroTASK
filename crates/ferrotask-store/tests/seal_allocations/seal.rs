// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Sealing and opening a record allocate only their output.

use ferrotask_store::seal::{Column, Kek, SEAL_ALGORITHM};
use uuid::Uuid;

/// The most allocations sealing a record may make: its output alone.
const SEAL: u64 = 2;

/// The most allocations opening a record may make: its plaintext alone.
const OPEN: u64 = 1;

/// The times each operation is measured; the fewest allocations of them
/// are its own, since another thread of the process can only add some.
const REPEATS: usize = 5;

/// The allocations made so far.
fn blocks() -> u64 {
    dhat::HeapStats::get().total_blocks
}

/// The fewest allocations `operation` made over [`REPEATS`] runs, with what
/// its last run returned.
fn fewest<T>(mut operation: impl FnMut() -> T) -> (u64, T) {
    let mut fewest = u64::MAX;
    let mut last = None;
    for _ in 0..REPEATS {
        let before = blocks();
        let value = operation();
        fewest = fewest.min(blocks() - before);
        last = Some(value);
    }
    (fewest, last.unwrap())
}

#[test]
fn sealing_and_opening_a_record_allocate_only_their_output() {
    let key = Kek::new("kek-suite", &[0x4b; 32])
        .unwrap()
        .generate_key()
        .unwrap();
    let column = Column::row("item_execution.record", Uuid::from_u128(0x5ea1));
    let _profiler = dhat::Profiler::builder().testing().build();
    let (sealing, sealed) = fewest(|| key.seal(column, b"{\"_type\":\"TASK_EXECUTION\"}").unwrap());
    let (opening, opened) = fewest(|| key.open(column, SEAL_ALGORITHM, &sealed).unwrap());
    assert_eq!(
        b"{\"_type\":\"TASK_EXECUTION\"}".as_slice(),
        opened.as_slice()
    );
    assert!(
        sealing <= SEAL && opening <= OPEN,
        "a seal made {sealing} allocations and an open {opening}"
    );
}
