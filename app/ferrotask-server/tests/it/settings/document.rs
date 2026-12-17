// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A settings document and the bootstrap file, which takes no operational key.

use std::collections::BTreeMap;

use ferrotask_operator_api::settings::Group;
use ferrotask_server::config::Config;
use ferrotask_server::settings::document::{DocumentError, read};

use super::CONTEXT;

#[test]
fn a_settings_document_is_read_in_the_store_schema() {
    let snapshot = read(
        r#"{"schema_version":1,"settings":{"locale":{"time_zone":"Europe/Amsterdam"},"journal":{"publish_interval_seconds":5}}}"#,
        &CONTEXT,
    )
    .unwrap();
    assert_eq!(
        Some("Europe/Amsterdam"),
        snapshot.groups().locale.time_zone.as_deref(),
        "a set group"
    );
    assert!(
        snapshot.defaults().contains(&Group::Cdr),
        "a missing group at its default"
    );
    assert!(
        !snapshot.defaults().contains(&Group::Journal),
        "a changed group is not"
    );
    assert!(
        matches!(
            read(r#"{"schema_version":2,"settings":{}}"#, &CONTEXT),
            Err(DocumentError::Version(2))
        ),
        "another schema"
    );
    assert!(
        matches!(
            read(
                r#"{"schema_version":1,"settings":{"limits":{"per_cds_client":0}}}"#,
                &CONTEXT
            ),
            Err(DocumentError::Invalid(_))
        ),
        "an invalid group"
    );
    assert!(
        matches!(
            read(r#"{"schema_version":1,"settings":{"colour":{}}}"#, &CONTEXT),
            Err(DocumentError::Shape { .. })
        ),
        "an unknown group"
    );
}

#[test]
fn an_old_bootstrap_file_is_refused_by_each_unknown_key() {
    for (text, key) in [
        ("[terminology]\ntranslate = true\n", "terminology"),
        (
            "[decision_record]\nvalue_snapshots = true\n",
            "decision_record",
        ),
        ("[automation]\nunattended_clinical = false\n", "automation"),
        ("[retention]\nfloor_days = 30\n", "retention"),
    ] {
        let refused = Config::from_sources(Some(text), &BTreeMap::new()).unwrap_err();
        assert!(
            refused.to_string().contains(key),
            "{key} is named: {refused}"
        );
    }
}

#[test]
fn the_decision_record_takes_no_digest_key() {
    for text in [
        "[keys]\ncurrent_digest = \"d1\"\n",
        "[[keys.digest]]\nid = \"d1\"\nsecret = \"test-key-0123456789abcdef0123456789\"\n",
    ] {
        let refused = Config::from_sources(Some(text), &BTreeMap::new()).unwrap_err();
        assert!(
            refused.to_string().contains("digest"),
            "an unknown key is named: {refused}"
        );
    }
}
