// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The walk from a composition's latest version down to the one read (CDS
//! 3.0.0 draft master06, "Candidates, rows and the anchor").

use ferrotask_engine::cdr::{EhrId, LifecycleCode, StoredVersion, VersionContent, VersionUid};
use ferrotask_engine::retrieve::versions::{Held, VersionsError, read};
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
        content,
    }
}

/// A draft's content, which holds nothing yet.
fn partial() -> VersionContent {
    VersionContent::Partial(RawValue::from_string("{}".to_owned()).unwrap())
}

/// Reads the composition whose first version a query named, held as
/// `versions`.
async fn walked(versions: Vec<StoredVersion>) -> Result<Vec<Held>, VersionsError<FixtureError>> {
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
async fn a_deleted_version_ends_the_search_with_nothing() {
    let deleted = version(1, "523", None, VersionContent::Nothing);
    assert!(walked(vec![deleted]).await.unwrap().is_empty());
}
