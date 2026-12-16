// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Anchor and checkpoint signatures made under rPGP 0.21 verify under the
//! rPGP the workspace pins (`docs/architecture.md` sections 8.5 and 26.4).

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrotask_server::config::keys::AnchorCertificates;
use ferrotask_store::verify::RecordVerifier as _;

/// The certificate and signed records the rPGP 0.21 build wrote.
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rpgp-0-21");

/// A frame and its detached signature, both hex.
#[derive(serde::Deserialize)]
struct Signed {
    frame: String,
    signature: String,
}

fn certificate() -> Certificate {
    Certificate::read(&std::fs::read(format!("{FIXTURES}/anchor.asc")).unwrap()).unwrap()
}

/// The record `kind` signed, as its frame and signature bytes.
fn signed(kind: &str) -> (Vec<u8>, Vec<u8>) {
    let mut records: std::collections::BTreeMap<String, Signed> =
        serde_json::from_slice(&std::fs::read(format!("{FIXTURES}/anchors.json")).unwrap())
            .unwrap();
    let record = records.remove(kind).unwrap();
    (
        hex::decode(record.frame).unwrap(),
        hex::decode(record.signature).unwrap(),
    )
}

/// Returns whether the record `kind` verifies over `frame`.
fn verifies(kind: &str, frame: Option<&[u8]>) -> bool {
    let certificate = certificate();
    let key_id = certificate.fingerprint().as_bytes().to_vec();
    let (signed_frame, signature) = signed(kind);
    AnchorCertificates::new(vec![certificate]).verifies(
        &key_id,
        frame.unwrap_or(&signed_frame),
        &signature,
    )
}

#[test]
fn an_anchor_signed_under_rpgp_0_21_verifies() {
    assert!(verifies("anchor", None));
}

#[test]
fn a_checkpoint_signed_under_rpgp_0_21_verifies() {
    assert!(verifies("checkpoint", None));
}

#[test]
fn an_anchor_signature_made_under_rpgp_0_21_does_not_cover_another_frame() {
    assert!(!verifies("anchor", Some(b"another anchor frame")));
}
