// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a person commits under their own token at the reference CDR with
//! authentication on, which knows them as a `PERSON` and writes the
//! committer itself (FerroEHR book, "Who is the committer"; #1505). The case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the CDR's provisioning body and version are JSON on the wire"
)]

use ferrotask_cdr::commit::compose::Origin;
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cdr::commit::point::{self, Outcome};
use ferrotask_engine::cdr::CdrPort as _;
use ferrotask_server::api::onward::actor;
use ferrotask_testkit::containers::{Cdr, CdrOptions, cdr_with};
use ferrotask_testkit::issuer::{AUDIENCE, ISSUER, TestIssuer};
use ferrotask_testkit::seed::{Plan, Seeder};
use serde_json::{Value, json};

use crate::commit_e2e::{EXECUTION, template_shaped};
use crate::reference_cdr_auth_e2e::adapter;
use crate::settings_e2e::{admitted, offered};

/// The client that provisions the invented person, and the server that acts
/// for them.
const SETUP: &str = "ferrotask-setup";
const SERVER: &str = "ferrotask";

/// The invented person, by the subject of their token.
const PERSON: &str = "example-nurse";

/// The issuer their login identifier carries at the CDR, and the terminology
/// of the one role they hold.
const LOGINS: &str = "urn:ferrotask:e2e:login";
const ROLES: &str = "urn:ferrotask:e2e:role";

/// Provisions [`PERSON`] at `cdr` as a professional `PERSON` bound to their
/// login (RFC 7644 §3.3).
async fn provisioned(cdr: &Cdr, issuer: &TestIssuer) {
    let root = cdr.base_url().split("/ferroehr/").next().unwrap();
    let extension = "urn:ietf:params:scim:schemas:extension:ferrohealth:2.0:User";
    let answer = reqwest::Client::new()
        .post(format!("{root}/scim/v2/Users"))
        .bearer_auth(issuer.token(SETUP, "ferroehr/scim", &[], None).unwrap())
        .header("Content-Type", "application/scim+json")
        .body(
            json!({
                "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User", extension],
                "userName": PERSON,
                "name": {"formatted": "Example Nurse"},
                "roles": [{"value": "NURSE"}],
                extension: {"loginIdentifier": PERSON}
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    let status = answer.status();
    let body = answer.text().await.unwrap();
    assert_eq!(reqwest::StatusCode::CREATED, status, "{body}");
}

// NOTE: FerroEHR book, "Who is the committer": of a person it knows the CDR takes a stated committer only when that states nothing its own does not.
#[tokio::test]
async fn a_person_the_cdr_knows_commits_under_the_issuer_and_subject_of_their_token() {
    const CASE: &str = "a_person_the_cdr_knows_commits_under_the_issuer_and_subject_of_their_token";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions::default()).await.unwrap();
    let granted = cdr.grant_provisioning(ISSUER, SETUP, LOGINS, ROLES).await;
    if offered(CASE, granted).is_none() {
        return;
    }
    let seeded = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 0,
            concurrency: 1,
        })
        .await
        .unwrap();
    let ehr = seeded.ehrs[0].ehr_id.clone();
    let open = crate::reference_cdr_e2e::adapter(&cdr);
    open.register_query(&point::key_query()).await.unwrap();
    let (template, flat) = template_shaped(&open, |mut example| {
        example["composer"] = json!({"_type": "PARTY_IDENTIFIED", "name": "Example Nurse"});
        example
    })
    .await;
    let issuer = TestIssuer::new().unwrap();
    let binding = format!(
        "[auth.issuer.e2e.party]\nidentifier_issuer = \"{LOGINS}\"\nidentifier_type = \"login\"\n\n[auth.scim]\n"
    );
    cdr.restart_authenticated(&issuer, &binding, None)
        .await
        .unwrap();
    provisioned(&cdr, &issuer).await;

    let token = issuer
        .person_token(
            PERSON,
            SERVER,
            "user/composition-*.cr user/aql-*.rs",
            "http://eidas.europa.eu/LoA/substantial",
            &[AUDIENCE],
            jiff::Timestamp::now().as_second() + 600,
        )
        .unwrap();
    let (person, _endpoint) = adapter(&cdr, token.clone()).await;
    let key = CommitKey::new(EXECUTION, "/definition/tasks/1", "follow-up", 0).unwrap();
    let composition = template
        .compose(
            &flat,
            &key,
            &Origin::Task,
            "2026-12-11T09:30:00Z".parse().unwrap(),
        )
        .unwrap();
    let outcome = point::attempt(
        person.cdr(),
        point::Attempt {
            ehr: &ehr,
            key: &key,
            composition: serde_json::value::to_raw_value(&composition).unwrap(),
            committer: &actor(Some(ISSUER), PERSON),
            description: None,
        },
    )
    .await
    .unwrap();
    let Outcome::Committed { version, .. } = outcome else {
        panic!("the person's commit is written: {outcome:?}");
    };

    let object = version.as_str().split("::").next().unwrap();
    let read: Value = reqwest::Client::new()
        .get(format!(
            "{}/ehr/{}/versioned_composition/{object}/version/{}",
            cdr.base_url(),
            ehr.as_str(),
            version.as_str()
        ))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        Some("Example Nurse"),
        read["commit_audit"]["committer"]["name"].as_str(),
        "the record names the person: {read}"
    );
}
