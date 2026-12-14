// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The governance profile's `DEPLOYMENT`: its members by the kind of
//! definition, its retention key and its closed member set.

use ferrotask_engine::governance::Deployment;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;

fn code(terminology: &str, code: &str) -> TerminologyCode {
    TerminologyCode {
        terminology_id: terminology.to_owned(),
        terminology_version: None,
        code_string: code.to_owned(),
        uri: None,
    }
}

#[test]
fn one_code_in_two_terminologies_keys_two_categories() {
    let local = Deployment::new("org.example::plan.v1.0.0", code("local", "lab"));
    let national = Deployment::new(
        "org.example::plan.v1.0.0",
        code("http://example.org/cs", "lab"),
    );
    assert_eq!("local|lab", local.category());
    assert_ne!(local.category(), national.category());
}

#[test]
fn a_module_only_member_is_named_for_a_work_plan() {
    let mut deployment = Deployment::new("org.example::plan.v1.0.0", code("local", "lab"));
    assert_eq!(Vec::<&str>::new(), deployment.module_members());
    deployment.language = Some("nl".to_owned());
    assert_eq!(vec!["/language"], deployment.module_members());
}

#[test]
fn a_member_the_profile_does_not_declare_is_refused() {
    let read = serde_json::from_str::<Deployment>(
        r#"{"_type": "DEPLOYMENT", "definition": "org.example::plan.v1.0.0",
            "data_category": {"terminology_id": "local", "code_string": "lab"},
            "confirming_role": "nurse"}"#,
    );
    assert!(read.is_err(), "{read:?}");
}
