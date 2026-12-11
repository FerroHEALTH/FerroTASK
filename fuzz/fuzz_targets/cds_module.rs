// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Arbitrary bytes into the CDS 3.0.0 module reader of `openehr-cds`, then
//! the load-time compile of every data requirement the module declares,
//! against no deployed template. A refusal is the correct answer; a panic is
//! the bug.

#![no_main]

use ferrotask_engine::retrieve::compile::{CompiledRequirement, Reader};
use ferrotask_engine::retrieve::templates::Templates;
use libfuzzer_sys::fuzz_target;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_rm::Generation;

fuzz_target!(|data: &[u8]| {
    let Ok(module) = serde_json::from_slice::<DecisionModule>(data) else {
        return;
    };
    let rm = if module.rm_release == "1.1.0" {
        Generation::V1_1
    } else {
        Generation::V1_2
    };
    let requirements = module.data_requirements.unwrap_or_default();
    let _compiled = CompiledRequirement::compile_all(
        &requirements,
        Reader::Retrieve,
        rm,
        &Templates::default(),
        "/data_requirements",
    );
});
