// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `ferrotask artefact sign` command: its output, its refusal and its
//! usage error.

use ferrohealth_openpgp_pq::certificate::encode_all;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrotask_server::artefact::Sets;
use ferrotask_testkit::seed::TEMPLATE;
use tempfile::TempDir;

use super::{APPROVER, SIGNER, configured, digest, module, templates, work_plan};

/// Runs `ferrotask artefact sign` with `args` and no configuration file.
fn run_sign(args: &[&std::ffi::OsStr]) -> std::process::Output {
    std::process::Command::new(crate::support::BINARY)
        .args(["artefact", "sign"])
        .args(args)
        .env_remove("RUST_LOG")
        .env_remove("FERROTASK_CONFIG")
        .output()
        .unwrap()
}

#[test]
fn the_command_writes_the_published_module_to_standard_output() {
    let dir = TempDir::new().unwrap();
    let generated = Key::generate(&["Case publication signer"]).unwrap();
    let key = dir.path().join("signer.asc");
    std::fs::write(
        &key,
        encode(&[generated.signed().clone()], Encoding::Armored).unwrap(),
    )
    .unwrap();
    let certificate = encode_all(&[generated.certificate().clone()], Encoding::Armored).unwrap();
    let input = dir.path().join("module.json");
    std::fs::write(&input, module().to_string()).unwrap();
    let opt = dir.path().join("seed.opt");
    std::fs::write(&opt, TEMPLATE).unwrap();
    let digest = digest(&module());
    let output = run_sign(&[
        "--format".as_ref(),
        "openpgp".as_ref(),
        "--key".as_ref(),
        key.as_os_str(),
        "--signer".as_ref(),
        SIGNER.as_ref(),
        "--approver".as_ref(),
        APPROVER.as_ref(),
        "--digest".as_ref(),
        digest.as_ref(),
        "--template".as_ref(),
        opt.as_os_str(),
        input.as_os_str(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(0), output.status.code(), "{stderr}");
    let published = String::from_utf8(output.stdout).unwrap();
    let trust = String::from_utf8(certificate).unwrap();
    let mut server = Sets::new(&templates(), configured(&dir, &trust)).unwrap();
    let finding = server.load(&published);
    assert!(finding.loaded(), "{finding}");
}

#[test]
fn the_command_refuses_another_digest_and_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let generated = Key::generate(&["Case publication signer"]).unwrap();
    let key = dir.path().join("signer.asc");
    std::fs::write(
        &key,
        encode(&[generated.signed().clone()], Encoding::Armored).unwrap(),
    )
    .unwrap();
    let input = dir.path().join("plan.json");
    std::fs::write(&input, work_plan().to_string()).unwrap();
    let given = "0".repeat(64);
    let output = run_sign(&[
        "--format".as_ref(),
        "openpgp".as_ref(),
        "--key".as_ref(),
        key.as_os_str(),
        "--signer".as_ref(),
        SIGNER.as_ref(),
        "--approver".as_ref(),
        APPROVER.as_ref(),
        "--digest".as_ref(),
        given.as_ref(),
        input.as_os_str(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(1), output.status.code(), "{stderr}");
    assert_eq!(String::new(), String::from_utf8(output.stdout).unwrap());
    assert!(stderr.contains("is not signed"), "{stderr}");
    assert!(!stderr.contains("BEGIN PGP"), "{stderr}");
}

#[test]
fn a_jws_key_with_no_key_id_is_a_usage_error() {
    let output = run_sign(&[
        "--format".as_ref(),
        "jws".as_ref(),
        "--key".as_ref(),
        "key.pem".as_ref(),
        "--signer".as_ref(),
        SIGNER.as_ref(),
        "--approver".as_ref(),
        APPROVER.as_ref(),
        "--digest".as_ref(),
        "00".as_ref(),
        "plan.json".as_ref(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(2), output.status.code(), "{stderr}");
    assert!(stderr.contains("--key-id"), "{stderr}");
}
