// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The walk from a composition's latest version down to the one read (CDS
//! 3.0.0 draft master06, "Candidates, rows and the anchor").

use ferrotask_engine::cdr::{EhrId, LifecycleCode, StoredVersion, VersionContent, VersionUid};
use ferrotask_engine::retrieve::versions::{Deletion, Found, VersionsError, read, stamp};
use ferrotask_testkit::cdr::{FixtureCdr, FixtureError};
use serde_json::value::RawValue;

const EHR: &str = "2f1c3c1e-6c0c-4b0e-9d53-7f1a7f3e9f10";

fn uid(n: u32) -> VersionUid {
    VersionUid::new(format!(
        "8e7f6a5b-1c2d-4e3f-9a8b-7c6d5e4f3a2b::ferrotask::{n}"
    ))
}

/// Version `n` in the state `code`, above the version `below`.
fn version(n: u32, code: &str, below: Option<u32>, content: VersionContent) -> StoredVersion {
    StoredVersion {
        uid: uid(n),
        state: LifecycleCode::of(Some(code)),
        preceding: below.map(uid),
        committed: None,
        content,
    }
}

/// A draft's content, which holds nothing yet.
fn partial() -> VersionContent {
    VersionContent::Partial(RawValue::from_string("{}".to_owned()).unwrap())
}

/// Reads the composition whose first version a query named, held as
/// `versions`.
async fn walked(versions: Vec<StoredVersion>) -> Result<Found, VersionsError<FixtureError>> {
    let ehr = EhrId::new(EHR);
    let cdr = versions
        .into_iter()
        .fold(FixtureCdr::default(), |cdr, version| {
            cdr.with_version(ehr.clone(), version)
        });
    read(&cdr, &ehr, vec![uid(1)]).await
}

#[tokio::test]
async fn a_composition_the_query_named_and_the_cdr_does_not_give_is_an_error() {
    assert!(matches!(
        walked(Vec::new()).await,
        Err(VersionsError::Missing)
    ));
}

#[tokio::test]
async fn a_predecessor_the_cdr_does_not_give_is_an_error() {
    let draft = version(2, "553", Some(1), partial());
    assert!(matches!(
        walked(vec![draft]).await,
        Err(VersionsError::Missing)
    ));
}

#[tokio::test]
async fn a_version_that_is_not_deleted_and_holds_nothing_is_an_error() {
    for code in ["532", "553", "801", "800"] {
        let empty = version(1, code, None, VersionContent::Nothing);
        assert!(
            matches!(walked(vec![empty]).await, Err(VersionsError::Missing)),
            "{code}"
        );
    }
}

#[tokio::test]
async fn a_deleted_version_ends_the_search_and_is_named_with_the_version_below_it() {
    let committed = Some("2026-12-31T09:00:00Z".parse().unwrap());
    let deleted = StoredVersion {
        committed,
        ..version(2, "523", Some(1), VersionContent::Nothing)
    };
    let found = walked(vec![version(1, "532", None, partial()), deleted])
        .await
        .unwrap();
    assert!(found.held.is_empty());
    assert_eq!(
        vec![Deletion {
            uid: uid(2),
            committed,
            preceding: Some(uid(1)),
        }],
        found.deleted
    );
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "an entry is its canonical ITS-JSON"
)]
fn a_stamp_is_a_module_and_a_key_that_ferrotask_wrote() {
    let entry = |namespace: &str| {
        serde_json::json!({
            "guideline_id": {"namespace": "ferrotask", "id": {"value": "m::1f"}},
            "workflow_id": {"namespace": namespace, "id": {"value": "k::o::score::1"}}
        })
    };
    let stamped = stamp(&entry("ferrotask")).unwrap();
    assert_eq!(
        ("m::1f", "k::o::score::1"),
        (stamped.module.as_str(), stamped.key.as_str())
    );
    assert_eq!(None, stamp(&entry("another-system")));
    assert_eq!(None, stamp(&serde_json::json!({})));
}
