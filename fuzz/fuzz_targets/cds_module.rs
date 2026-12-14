// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Arbitrary bytes into FerroTASK's CDS 3.0.0 module loader,
//! `ferrotask_cds::set::ModuleSet::load`, with an empty load context: no
//! trusted key, no served template and no loaded definition, so the input
//! reaches every load check of the CDS draft's conformance chapter. A
//! refusal is the correct answer; a panic is the bug.

#![no_main]

use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::Keyring;
use ferrotask_tp::library::Library;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let keyring = Keyring::default();
    let artefacts = Artefacts::default();
    let definitions = Library::default();
    let context = LoadContext {
        keyring: &keyring,
        artefacts: &artefacts,
        definitions: &definitions,
    };
    let _loaded = ModuleSet::default().load(text, &context);
});
