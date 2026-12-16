// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A key `ferrotask keys publication-key` makes, through `MadeKey` and
//! through the command.

use ferrotask_server::publication::{MadeKey, PublicationKey};
use serde_json::Value;
use tempfile::TempDir;

use super::{CaseKey, SIGNER, module, round_trip, work_plan};

/// A key `keys publication-key` makes in `format`, written to `dir`, read
/// back as `artefact sign` reads it.
fn made(dir: &TempDir, format: ferrotask_server::cli::SignatureFormat) -> CaseKey {
    let made = MadeKey::new(format, SIGNER).unwrap();
    let path = dir.path().join("made.key");
    std::fs::write(&path, made.secret()).unwrap();
    let key = match format {
        ferrotask_server::cli::SignatureFormat::Openpgp => {
            PublicationKey::openpgp(&path, None).unwrap()
        }
        ferrotask_server::cli::SignatureFormat::Jws => {
            PublicationKey::jws(&path, made.key_id().to_owned()).unwrap()
        }
    };
    CaseKey {
        key,
        trust: made.public().to_owned(),
    }
}

#[tokio::test]
async fn a_made_key_of_each_format_signs_an_artefact_its_public_file_verifies() {
    for format in [
        ferrotask_server::cli::SignatureFormat::Openpgp,
        ferrotask_server::cli::SignatureFormat::Jws,
    ] {
        let dir = TempDir::new().unwrap();
        let key = made(&dir, format);
        let (_, finding) = round_trip(&dir, &work_plan(), &key).await;
        assert!(finding.loaded(), "{format:?}: {finding}");
        let (_, finding) = round_trip(&dir, &module(), &key).await;
        assert!(finding.loaded(), "{format:?}: {finding}");
    }
}

#[test]
fn a_made_jws_key_is_named_by_its_thumbprint_in_its_public_key() {
    let made = MadeKey::new(ferrotask_server::cli::SignatureFormat::Jws, SIGNER).unwrap();
    let public: Value = serde_json::from_str(made.public()).unwrap();
    assert_eq!(made.key_id(), public["kid"]);
    assert_eq!("ML-DSA-65", public["alg"]);
    assert!(
        public.get("priv").is_none(),
        "the public file holds no private part"
    );
}

#[test]
fn the_made_key_debug_form_names_its_key_id_alone() {
    let made = MadeKey::new(ferrotask_server::cli::SignatureFormat::Openpgp, SIGNER).unwrap();
    let rendered = format!("{made:?}");
    assert!(rendered.contains(made.key_id()));
    assert!(!rendered.contains("BEGIN PGP"), "{rendered}");
}

/// Runs `ferrotask keys publication-key` with `args` and no configuration.
fn run_make(args: &[&std::ffi::OsStr]) -> std::process::Output {
    std::process::Command::new(crate::support::BINARY)
        .args(["keys", "publication-key"])
        .args(args)
        .env_remove("RUST_LOG")
        .env_remove("FERROTASK_CONFIG")
        .output()
        .unwrap()
}

#[test]
fn the_key_command_writes_two_new_files_and_prints_no_key_text() {
    let dir = TempDir::new().unwrap();
    let secret = dir.path().join("signer.pem");
    let public = dir.path().join("signer.jwk.json");
    let args = [
        "--format".as_ref(),
        "jws".as_ref(),
        "--signer".as_ref(),
        SIGNER.as_ref(),
        "--secret".as_ref(),
        secret.as_os_str(),
        "--public".as_ref(),
        public.as_os_str(),
    ];
    let output = run_make(&args);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(0), output.status.code(), "{stderr}");
    let jwk: Value = serde_json::from_str(&std::fs::read_to_string(&public).unwrap()).unwrap();
    let kid = jwk["kid"].as_str().unwrap();
    assert_eq!(format!("ferrotask: key id {kid}\n"), stdout);
    assert!(PublicationKey::jws(&secret, kid.to_owned()).is_ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&secret).unwrap().permissions().mode();
        assert_eq!(0o600, mode & 0o777, "the secret file is its owner's alone");
    }
    let again = run_make(&args);
    let stderr = String::from_utf8(again.stderr).unwrap();
    assert_eq!(
        Some(1),
        again.status.code(),
        "an existing file is refused: {stderr}"
    );
    assert!(!stderr.contains("PRIVATE KEY"), "{stderr}");
}
