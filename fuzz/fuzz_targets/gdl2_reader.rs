// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Arbitrary bytes into the GDL2 JSON reader. A refusal is the correct
//! answer; a panic, an abort or a hang is the bug.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(json) = std::str::from_utf8(data) else {
        return;
    };
    let _read = ferrotask_gdl2::read::read_guideline(json);
});
