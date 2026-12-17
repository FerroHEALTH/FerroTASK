// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask_server::publication::sign` over each artefact kind and key
//! format, the loads it makes and every refusal of its input.

use aws_lc_rs::signature::{
    ML_DSA_44_SIGNING, ML_DSA_65_SIGNING, ML_DSA_87_SIGNING, PqdsaSigningAlgorithm,
};
use ferrotask_server::artefact::{Finding, Sets};
use ferrotask_server::publication::{SignError, sign};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{
    APPROVER, AUTHOR, assert_published, configured, description, digest, jws, module, openpgp,
    publication, round_trip, sets, task_definition, templates, work_plan,
};

// NOTE: PROC 2.0.0 draft, "Approval and publication": a published definition loads when its signature verifies under a trusted key.
#[tokio::test]
async fn a_work_plan_signed_with_an_openpgp_key_loads_as_published() {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    let (published, finding) = round_trip(&dir, &work_plan(), &key).await;
    assert!(finding.loaded(), "{finding}");
    assert_published(
        &work_plan(),
        &published,
        "definition_id",
        "org.example.content::openEHR-PROC-WORK_PLAN.ward_round.v1.0.0",
    );
    let form: Value = serde_json::from_str(&published).unwrap();
    assert_eq!("openpgp", form["authentication"]["signatures"][0]["format"]);
}

#[tokio::test]
async fn a_task_definition_signed_with_each_ml_dsa_jws_key_loads_as_published() {
    let parameters: [(&'static PqdsaSigningAlgorithm, &str); 3] = [
        (&ML_DSA_44_SIGNING, "ML-DSA-44"),
        (&ML_DSA_65_SIGNING, "ML-DSA-65"),
        (&ML_DSA_87_SIGNING, "ML-DSA-87"),
    ];
    for (parameters, alg) in parameters {
        let dir = TempDir::new().unwrap();
        let key = jws(&dir, parameters, alg);
        let (published, finding) = round_trip(&dir, &task_definition(), &key).await;
        assert!(finding.loaded(), "{alg}: {finding}");
        assert_published(
            &task_definition(),
            &published,
            "definition_id",
            "org.example.content::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.2.0",
        );
    }
}

// NOTE: CDS 3.0.0 draft master12, "Digests and signatures": a published module loads when one signature verifies under a trusted key.
#[tokio::test]
async fn a_decision_module_signed_with_either_format_loads_as_published() {
    let dir = TempDir::new().unwrap();
    for key in [openpgp(&dir), jws(&dir, &ML_DSA_65_SIGNING, "ML-DSA-65")] {
        let (published, finding) = round_trip(&dir, &module(), &key).await;
        assert!(
            matches!(&finding, Finding::Module { id } if id == "org.example.content::case_note_card.v1.0.0"),
            "{finding}"
        );
        assert_published(
            &module(),
            &published,
            "id",
            "org.example.content::case_note_card.v1.0.0",
        );
    }
}

// NOTE: PROC 2.0.0 draft, "Approval and publication": the digest covers the content, so a byte changed after signing refuses the load.
#[tokio::test]
async fn a_byte_changed_after_signing_refuses_the_load() {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    let (published, _) = round_trip(&dir, &work_plan(), &key).await;
    let changed = published.replacen("Ward round", "Ward rounds", 1);
    let mut server = Sets::new(&templates(), configured(&dir, &key.trust)).unwrap();
    assert!(!server.load(&changed).loaded(), "a changed plan is refused");
    let key = jws(&dir, &ML_DSA_65_SIGNING, "ML-DSA-65");
    let (published, _) = round_trip(&dir, &module(), &key).await;
    let changed = published.replacen("Seeded notes", "Seeded note", 1);
    let mut server = Sets::new(&templates(), configured(&dir, &key.trust)).unwrap();
    assert!(
        !server.load(&changed).loaded(),
        "a changed module is refused"
    );
}

#[tokio::test]
async fn another_key_than_the_trusted_one_refuses_the_load() {
    let dir = TempDir::new().unwrap();
    let signing = openpgp(&dir);
    let other = openpgp(&dir);
    let digest = digest(&work_plan());
    let published = sign(
        &mut sets(),
        &work_plan().to_string(),
        &signing.key,
        &publication(&digest),
    )
    .await
    .unwrap();
    let mut server = Sets::new(&templates(), configured(&dir, &other.trust)).unwrap();
    assert!(!server.load(&published).loaded());
}

/// Signs `artefact` with a fresh `OpenPGP` key under `publication` and
/// returns the refusal.
async fn refused(artefact: &Value, digest: &str, approver: &str) -> SignError {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    let mut publication = publication(digest);
    publication.approver = approver;
    sign(&mut sets(), &artefact.to_string(), &key.key, &publication)
        .await
        .unwrap_err()
}

#[tokio::test]
async fn an_input_in_development_is_refused() {
    let mut definition = task_definition();
    definition["definition_id"]["value"] =
        "org.example.content::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.2.0-beta.1".into();
    definition["description"] = description("development");
    let digest = digest(&definition);
    assert!(matches!(
        refused(&definition, &digest, APPROVER).await,
        SignError::NotReleaseCandidate(Some(state)) if state == "development"
    ));
}

#[tokio::test]
async fn an_input_already_published_is_refused() {
    let mut definition = task_definition();
    definition["definition_id"]["value"] =
        "org.example.content::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.2.0".into();
    definition["description"] = description("published");
    let error = refused(&definition, &"0".repeat(64), APPROVER).await;
    assert!(
        matches!(error, SignError::DefinitionRefused(_)),
        "a published input with no authentication does not load: {error}"
    );
}

#[tokio::test]
async fn an_input_with_no_lifecycle_state_is_refused() {
    let mut definition = task_definition();
    definition
        .as_object_mut()
        .unwrap()
        .remove("description")
        .unwrap();
    let digest = digest(&definition);
    assert!(matches!(
        refused(&definition, &digest, APPROVER).await,
        SignError::NotReleaseCandidate(None)
    ));
}

#[tokio::test]
async fn an_input_whose_digest_is_not_the_one_given_is_refused() {
    let given = "0".repeat(64);
    match refused(&work_plan(), &given, APPROVER).await {
        SignError::Digest {
            given: named,
            found,
        } => {
            assert_eq!(given, named);
            assert_eq!(digest(&work_plan()), found);
        }
        other => panic!("expected the digest refusal, got {other}"),
    }
}

// NOTE: docs/architecture.md section 10.2: the approver of a published artefact is no author its description names.
#[tokio::test]
async fn an_approver_the_description_names_as_author_is_refused() {
    let digest = digest(&work_plan());
    assert!(matches!(
        refused(&work_plan(), &digest, AUTHOR).await,
        SignError::ApproverIsAuthor
    ));
    let mut plan = work_plan();
    plan["description"]["other_contributors"] = json!(["Case contributor"]);
    let digest = self::digest(&plan);
    assert!(matches!(
        refused(&plan, &digest, "Case contributor").await,
        SignError::ApproverIsAuthor
    ));
}

#[tokio::test]
async fn an_empty_approver_is_refused() {
    let digest = digest(&work_plan());
    assert!(matches!(
        refused(&work_plan(), &digest, "").await,
        SignError::NoApprover
    ));
}

// NOTE: CDS 3.0.0 draft master03, `Inv_published_complete`: a published module carries at least one test case.
#[tokio::test]
async fn a_module_with_no_test_case_is_refused() {
    let mut module = module();
    module
        .as_object_mut()
        .unwrap()
        .remove("test_cases")
        .unwrap();
    let digest = digest(&module);
    assert!(matches!(
        refused(&module, &digest, APPROVER).await,
        SignError::NoTestCase
    ));
}

// NOTE: CDS 3.0.0 draft master03, "Approval and publication": a module's test cases SHALL pass before it is published.
#[tokio::test]
async fn a_module_with_a_failing_test_case_is_refused() {
    let mut module = module();
    module["test_cases"][0]["expected_status"] = "failed".into();
    let digest = digest(&module);
    match refused(&module, &digest, APPROVER).await {
        SignError::TestCasesFail(cases) => assert_eq!(vec!["no_notes".to_owned()], cases),
        other => panic!("expected the failing case, got {other}"),
    }
}

#[tokio::test]
async fn an_input_that_is_no_artefact_is_refused() {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    let at = publication("");
    assert!(matches!(
        sign(&mut sets(), "[]", &key.key, &at).await,
        Err(SignError::NoClass(Some(_)))
    ));
    assert!(matches!(
        sign(&mut sets(), r#"{"_type":"COMPOSITION"}"#, &key.key, &at).await,
        Err(SignError::UnknownClass(class)) if class == "COMPOSITION"
    ));
}
