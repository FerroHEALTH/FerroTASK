// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Arbitrary bytes into the PROC 2.0.0 definition reader, then the
//! definition rules D1 to D5 over what it reads, with no other definition
//! or module loaded and the engine's EL check. A refusal is the correct
//! answer; a panic is the bug.

#![no_main]

use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_tp::rules::{Ports, check};
use ferrotask_tp::source::{DefinitionSource, ModuleSource};
use ferrotask_tp::trust::Keyring;
use libfuzzer_sys::fuzz_target;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

/// No definition and no module is loaded beside the one read.
struct Nothing;

impl DefinitionSource for Nothing {
    fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
        None
    }
}

impl ModuleSource for Nothing {
    fn module(&self, _id: &str) -> Option<&DecisionModule> {
        None
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(definition) = ferrotask_tp::read::read(data) else {
        return;
    };
    let _refusals = check(
        &definition,
        Ports {
            definitions: &Nothing,
            modules: &Nothing,
            expressions: &ProcExpressions,
            keyring: &Keyring::default(),
        },
    );
});
