// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Journal entries and fork records signed under rPGP 0.21 verify under
//! the rPGP the workspace pins (`docs/architecture.md` sections 8.5 and 26.4).

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrotask_store::journal::replay::{Below, Keyring, Refusal, verify};
use ferrotask_store::journal::{EntryType, SigningRole};
use ferrotask_store::sink::record::JournalRecord;
use sha2::{Digest as _, Sha256};

/// The certificates and records the rPGP 0.21 build wrote.
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rpgp-0-21");

fn certificate(role: &str) -> Certificate {
    Certificate::read(&std::fs::read(format!("{FIXTURES}/{role}.asc")).unwrap()).unwrap()
}

fn keyring() -> Keyring {
    Keyring::new(
        certificate("application"),
        certificate("privacy"),
        certificate("signer"),
    )
}

/// The application's `setting` entry and the signer's fork record after it.
fn records() -> [JournalRecord; 2] {
    serde_json::from_slice(&std::fs::read(format!("{FIXTURES}/journal.json")).unwrap()).unwrap()
}

#[test]
fn a_journal_entry_signed_under_rpgp_0_21_verifies() {
    let [entry, _] = records();
    let verified = verify(&entry, Below::First, &keyring()).unwrap();
    assert_eq!(
        (SigningRole::Application, EntryType::Setting),
        (verified.role, verified.kind)
    );
}

#[test]
fn a_fork_record_signed_under_rpgp_0_21_verifies() {
    let [entry, fork] = records();
    let verified = verify(&fork, Below::Hash(entry.entry_hash), &keyring()).unwrap();
    assert_eq!(
        (SigningRole::Signer, EntryType::ForkRecord),
        (verified.role, verified.kind)
    );
}

#[test]
fn a_signature_made_under_rpgp_0_21_does_not_cover_a_changed_frame() {
    let [entry, mut fork] = records();
    let at = fork
        .entry
        .windows(12)
        .position(|window| window == b"\"fork_seq\":2")
        .unwrap();
    fork.entry[at + 11] = b'3';
    fork.entry_hash = Sha256::digest(&fork.entry).into();
    assert!(matches!(
        verify(&fork, Below::Hash(entry.entry_hash), &keyring()),
        Err(Refusal::Signature)
    ));
}
