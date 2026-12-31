// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The walk from a composition's latest version down to the one read (CDS
//! 3.0.0 draft master06, "Candidates, rows and the anchor").

use ferrotask_engine::cdr::{
    CompositionVersion, EhrId, LifecycleCode, StoredVersion, VersionContent, VersionUid,
};
use ferrotask_engine::retrieve::compile::{CompiledRequirement, Reader};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_engine::retrieve::versions::{Held, VersionsError, read, rows};
use ferrotask_testkit::cdr::{FixtureCdr, FixtureError};
use ferrotask_testkit::seed::{NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE, TEMPLATE_ID, note};
use openehr_rm::Generation;
use serde_json::json;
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

/// How many rows a plan's re-read has of one composition with a note about
/// each of `subjects`.
#[expect(
    clippy::disallowed_types,
    reason = "the case's composition and subjects are canonical ITS-JSON"
)]
async fn read_again(subjects: &[serde_json::Value]) -> usize {
    let mut composition: serde_json::Value = serde_json::from_str(&note(1)).unwrap();
    let entry = composition["content"][0].clone();
    composition["content"] = subjects
        .iter()
        .map(|subject| {
            let mut entry = entry.clone();
            entry["subject"] = subject.clone();
            entry
        })
        .collect();
    let content = VersionContent::Composition(CompositionVersion::new(
        serde_json::from_value(composition).unwrap(),
    ));
    let held = walked(vec![version(1, "532", None, content)])
        .await
        .unwrap();
    let requirement = CompiledRequirement::compile(
        &super::requirement(&format!(
            r#"{{"_type": "DATA_REQUIREMENT", "name": "notes",
                "archetype_id": "{NOTE_ARCHETYPE}", "template_id": "{TEMPLATE_ID}",
                "elements": [{{"_type": "ELEMENT_BINDING", "name": "text",
                  "path": "{NOTE_TEXT_PATH}", "rm_type": "DV_TEXT"}}],
                "cardinality": "many"}}"#
        )),
        Reader::Retrieve,
        Generation::V1_2,
        &Templates::new([openehr_its::opt14::from_xml(TEMPLATE).unwrap()]).unwrap(),
        "/r",
    )
    .unwrap();
    rows(&requirement, &held).unwrap().rows.len()
}

/// The mother of the EHR's subject.
#[expect(
    clippy::disallowed_types,
    reason = "the case's composition and subjects are canonical ITS-JSON"
)]
fn mother() -> serde_json::Value {
    json!({
        "_type": "PARTY_RELATED",
        "relationship": {
            "_type": "DV_CODED_TEXT",
            "value": "mother",
            "defining_code": {
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
                "code_string": "10"
            }
        }
    })
}

// NOTE: RM EHR IM, ENTRY.subject: an entry about the mother is PARTY_RELATED, and the CDS 3.0.0 draft, master06, reads the entries about the EHR's subject alone.
#[tokio::test]
async fn a_plan_reads_no_row_of_the_mother_s_entry_when_the_patient_has_none() {
    assert_eq!(0, read_again(&[mother()]).await);
}

#[tokio::test]
async fn a_plan_reads_the_patient_s_own_entry_beside_the_mother_s() {
    let own = json!({"_type": "PARTY_SELF"});
    assert_eq!(1, read_again(&[mother(), own]).await);
}
