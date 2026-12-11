// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The lookup keys and the key-encryption key of `[keys]`
//! (`docs/architecture.md` sections 8.5, 25.9 and 26.5): each 256 bits
//! written as 64 hexadecimal digits, a shorter one refused, and a production
//! secret read from its file alone.

use std::collections::BTreeMap;

use ferrotask_server::config::Config;
use ferrotask_server::config::error::Error;
use ferrotask_store::seal::SealError;

use crate::support::file;

const KEY: &str = "4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b";

fn resolve(
    profile: &str,
    keys: &str,
) -> Result<ferrotask_server::config::keys::KeySettings, Error> {
    let config = Config::from_sources(
        Some(&format!("profile = \"{profile}\"\n[keys]\n{keys}")),
        &BTreeMap::new(),
    )
    .unwrap();
    config.keys.resolve(config.profile)
}

#[test]
fn the_lookup_keys_and_the_key_encryption_key_resolve_from_their_files() {
    let secret = file(&format!("{KEY}\n"));
    let path = secret.path().display();
    let keys = resolve(
        "production",
        &format!(
            "[keys.kek]\nid = \"kek-1\"\nsecret_file = \"{path}\"\n\
             [[keys.lookup]]\nid = \"lookup-a\"\nsecret_file = \"{path}\"\n\
             [[keys.lookup]]\nid = \"lookup-b\"\nsecret_file = \"{path}\"\n"
        ),
    )
    .unwrap();
    assert_eq!(
        Some("kek-1"),
        keys.kek.as_deref().map(ferrotask_store::seal::Kek::id)
    );
    assert_eq!(
        2,
        keys.lookup.indexes("ehr").len(),
        "both lookup keys are retained"
    );
}

#[test]
fn a_key_shorter_than_256_bits_is_refused() {
    let refused = resolve(
        "development",
        &format!(
            "[keys.kek]\nid = \"kek-1\"\nsecret = \"{}\"\n",
            "4b".repeat(31)
        ),
    )
    .unwrap_err();
    assert!(
        matches!(&refused, Error::SymmetricKey { key, source: SealError::KeyLength { found: 31, .. } } if key == "keys.kek"),
        "{refused:?}"
    );
    let refused = resolve(
        "development",
        "[[keys.lookup]]\nid = \"lookup-a\"\nsecret = \"0011\"\n",
    )
    .unwrap_err();
    assert!(
        matches!(&refused, Error::SymmetricKey { key, .. } if key == "keys.lookup.0"),
        "{refused:?}"
    );
}

#[test]
fn a_key_that_is_not_hexadecimal_set_inline_in_production_or_used_twice_is_refused() {
    let refused = resolve(
        "development",
        "[keys.kek]\nid = \"kek-1\"\nsecret = \"not hexadecimal\"\n",
    )
    .unwrap_err();
    assert!(
        matches!(&refused, Error::Value { key, .. } if key == "keys.kek.secret"),
        "{refused:?}"
    );
    let refused = resolve(
        "production",
        &format!("[keys.kek]\nid = \"kek-1\"\nsecret = \"{KEY}\"\n"),
    )
    .unwrap_err();
    assert!(
        matches!(&refused, Error::InlineSecret { key } if key == "keys.kek.secret"),
        "{refused:?}"
    );
    let refused = resolve(
        "development",
        &format!(
            "[[keys.lookup]]\nid = \"a\"\nsecret = \"{KEY}\"\n[[keys.lookup]]\nid = \"a\"\nsecret = \"{KEY}\"\n"
        ),
    )
    .unwrap_err();
    assert!(
        matches!(&refused, Error::SymmetricKey { key, source: SealError::DuplicateId { .. } } if key == "keys.lookup"),
        "{refused:?}"
    );
}
