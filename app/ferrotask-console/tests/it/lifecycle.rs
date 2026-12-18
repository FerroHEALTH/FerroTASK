// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An artefact's lifecycle in the definitions area (docs/architecture.md
//! section 12): the moves each state offers, `set_lifecycle_state` under
//! `If-Match`, a new version under the identifier its state requires
//! (PROC 2.0.0 draft, "Versioning"; CDS 3.0.0 draft, "Lifecycle"), and the
//! upload of the version a trusted signer published, each refusal drawn
//! with its code.

use ferrotask_operator_api::artefact::{
    ApprovalRecord, ApprovalState, Artefact, Described, Handled, Handling, LoadReport,
};
use ferrotask_operator_api::artefact_change::LifecycleMove;
use ferrotask_operator_api::paths::REST;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;
use wiremock::matchers::{
    body_json, body_json_string, body_string_contains, header, method, path, query_param,
};
use wiremock::{Mock, ResponseTemplate};

use crate::governance::json;
use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, bearer, coded_problem};

/// The namespace and concept of the synthetic decision module.
pub(crate) const MODULE_BASE: &str = "org.example::synthetic_module.v";

/// The namespace and concept of the synthetic work plan.
pub(crate) const PLAN_BASE: &str = "org.example::openEHR-PROC-WORK_PLAN.synthetic_plan.v";

/// The synthetic content hash.
pub(crate) const HASH: &str = "5e7a0c11";

/// One synthetic artefact as a test mounts it.
pub(crate) struct Fixture {
    /// A module or a work plan.
    pub(crate) kind: ArtefactKind,
    /// Its version label.
    pub(crate) label: &'static str,
    /// Its lifecycle state, as its tag names it; no tag when `None`.
    pub(crate) state: Option<&'static str>,
    /// Its approval state.
    pub(crate) approval: ApprovalState,
    /// Its approval records.
    pub(crate) records: Vec<ApprovalRecord>,
}

impl Fixture {
    /// A decision module in `state`, with its approval state.
    pub(crate) fn module(
        label: &'static str,
        state: &'static str,
        approval: ApprovalState,
    ) -> Self {
        Self {
            kind: ArtefactKind::Cds,
            label,
            state: Some(state),
            approval,
            records: Vec::new(),
        }
    }

    /// The complete identifier.
    pub(crate) fn id(&self) -> String {
        let base = match self.kind {
            ArtefactKind::Cds => MODULE_BASE,
            ArtefactKind::Tp => PLAN_BASE,
        };
        format!("{base}{}", self.label)
    }

    /// The console's address of the artefact.
    pub(crate) fn page(&self) -> String {
        format!("/definitions/{}", encoded(&self.id()))
    }

    /// The console's address of the tab `tab` of the artefact's page.
    pub(crate) fn tab(&self, tab: &str) -> String {
        format!("{}/{tab}", self.page())
    }

    /// The console's address of the change `action` on the artefact.
    pub(crate) fn change(&self, action: &str) -> String {
        format!("{}/{action}", self.page())
    }

    /// The server's address of the artefact, its identifier one path segment.
    pub(crate) fn route(&self) -> String {
        format!("{REST}/definition/{}", encoded(&self.id()))
    }

    /// The draft's JSON of the artefact.
    fn definition(&self) -> String {
        let state = self.state.unwrap_or("development");
        match self.kind {
            ArtefactKind::Cds => format!(
                r#"{{"_type":"DECISION_MODULE","id":{{"_type":"MODULE_ID","value":"{}"}},"description":{{"_type":"RESOURCE_DESCRIPTION","lifecycle_state":"{state}"}}}}"#,
                self.id()
            ),
            ArtefactKind::Tp => format!(
                r#"{{"_type":"WORK_PLAN","definition_id":{{"_type":"DEFINITION_ID","value":"{}"}},"description":{{"_type":"RESOURCE_DESCRIPTION","lifecycle_state":"{state}"}}}}"#,
                self.id()
            ),
        }
    }

    /// Mounts every read of the artefact's page.
    pub(crate) async fn mount(&self, console: &Console) {
        let route = self.route();
        Mock::given(method("GET"))
            .and(path(format!("{route}/approval")))
            .respond_with(ResponseTemplate::new(200).set_body_string(json(&self.records)))
            .mount(&console.ferrotask)
            .await;
        Mock::given(method("GET"))
            .and(path(route.clone()))
            .and(query_param("view", "load_report"))
            .respond_with(ResponseTemplate::new(200).set_body_string(json(&report())))
            .mount(&console.ferrotask)
            .await;
        let described = Described {
            artefact: Artefact {
                content_hash: String::from(HASH),
                kind: self.kind,
                declared_id: self.id(),
                version_label: String::from(self.label),
                authors: vec![String::from("Synthetic Author")],
                approval_state: self.approval,
                uploaded_at: String::from("2026-12-01T09:00:00Z"),
            },
            definition: serde_json::value::RawValue::from_string(self.definition())
                .expect("the fixture is JSON"),
        };
        Mock::given(method("GET"))
            .and(path(format!("{REST}/definition")))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(json(&vec![&described.artefact])),
            )
            .mount(&console.ferrotask)
            .await;
        let mut answer = ResponseTemplate::new(200).set_body_string(json(&described));
        if let Some(state) = self.state {
            answer = answer.insert_header("etag", self.tag(state).as_str());
        }
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(answer)
            .mount(&console.ferrotask)
            .await;
    }

    /// The artefact's entity tag in `state`.
    pub(crate) fn tag(&self, state: &str) -> String {
        format!("\"{}::{HASH}:{state}\"", self.id())
    }
}

/// `text` percent-encoded as one path segment, as the console names it.
pub(crate) fn encoded(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// The synthetic load report: a score output A2b may take, an order output
/// and a dispatch to a configured operation.
pub(crate) fn report() -> LoadReport {
    LoadReport {
        outputs: vec![
            Handled {
                path: String::from("/outputs/0"),
                output: Some(String::from("synthetic_score")),
                class: Some(String::from("score")),
                operation: None,
                handling: Handling::Grantable,
            },
            Handled {
                path: String::from("/outputs/1"),
                output: Some(String::from("synthetic_order")),
                class: Some(String::from("order")),
                operation: None,
                handling: Handling::Attended,
            },
        ],
        dispatches: vec![Handled {
            path: String::from("/items/0"),
            output: None,
            class: Some(String::from("logistics")),
            operation: Some(String::from("synthetic_service/notify")),
            handling: Handling::Logistics,
        }],
        a2b: vec![String::from("score")],
        refusals: Vec::new(),
        moves: Vec::new(),
    }
}

/// The location `response` redirects to.
pub(crate) fn location(response: &http::Response<()>) -> &str {
    crate::support::header(response, "location")
}

#[tokio::test]
async fn a_release_candidate_draws_its_state_its_digest_and_the_moves_it_offers() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    artefact.mount(&console).await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console.get(&artefact.page(), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("Release candidate"), "the state is drawn");
    assert!(
        body.contains("aria-current=\"step\""),
        "the current step is marked"
    );
    assert!(body.contains(HASH), "the digest a signer checks is drawn");
    assert!(body.contains("Reject this version"));
    assert!(body.contains("Load as development version"));
    assert!(
        body.contains("value=\"1.0.0-beta.1\""),
        "the new label is offered"
    );
    assert!(body.contains("Load the published version"));
    assert!(!body.contains("Deprecate this version"));
}

#[tokio::test]
async fn each_state_offers_only_the_moves_the_drafts_admit() {
    let cases: [(&str, &str, &[&str], &[&str]); 4] = [
        (
            "1.0.0-alpha.1",
            "development",
            &["Reject this version", "Load as release candidate"],
            &["Deprecate this version", "Load the published version"],
        ),
        (
            "1.0.0",
            "published",
            &["Deprecate this version"],
            &["Reject this version", "Load as release candidate"],
        ),
        (
            "1.0.0",
            "deprecated",
            &["No lifecycle move is made from this state."],
            &["Reject this version", "Deprecate this version"],
        ),
        (
            "1.0.0-rc.1",
            "rejected",
            &["No lifecycle move is made from this state."],
            &["Reject this version", "Load the published version"],
        ),
    ];
    for (label, state, offered, withheld) in cases {
        let console = Console::start().await;
        let artefact = Fixture::module(label, state, ApprovalState::Draft);
        artefact.mount(&console).await;
        let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
        let (response, body) = console.get(&artefact.page(), &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{state}");
        for words in offered {
            assert!(body.contains(words), "{state} offers {words}");
        }
        for words in withheld {
            assert!(!body.contains(words), "{state} withholds {words}");
        }
    }
}

#[tokio::test]
async fn an_artefact_whose_state_does_not_read_offers_no_move() {
    let console = Console::start().await;
    let mut artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    artefact.state = None;
    artefact.mount(&console).await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console.get(&artefact.page(), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("The lifecycle state could not be read"));
    assert!(!body.contains("Reject this version"));
}

#[tokio::test]
async fn rejecting_a_version_moves_it_under_if_match_on_its_tag() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    artefact.mount(&console).await;
    let tag = artefact.tag("release_candidate");
    Mock::given(method("PUT"))
        .and(path(format!("{}/lifecycle_state", artefact.route())))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(header("if-match", tag.as_str()))
        .and(body_json(LifecycleMove {
            lifecycle_state: String::from("rejected"),
        }))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            &artefact.change("lifecycle"),
            &cookie,
            &[("state", "rejected"), ("tag", &tag)],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("{}?done=moved", artefact.page()),
        location(&response)
    );
}

#[tokio::test]
async fn a_move_the_draft_refuses_is_shown_with_its_code() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0", "published", ApprovalState::Approved);
    artefact.mount(&console).await;
    Mock::given(method("PUT"))
        .and(path(format!("{}/lifecycle_state", artefact.route())))
        .respond_with(coded_problem(409, &["P-STATE"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("lifecycle"),
            &cookie,
            &[("state", "rejected"), ("tag", &artefact.tag("published"))],
        )
        .await;
    assert_eq!(StatusCode::CONFLICT, response.status());
    assert!(body.contains("P-STATE"), "the refusal's code is drawn");
    assert!(body.contains("The lifecycle move is refused."));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_move_on_a_changed_artefact_answers_the_stale_flash() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0", "published", ApprovalState::Approved);
    artefact.mount(&console).await;
    Mock::given(method("PUT"))
        .and(path(format!("{}/lifecycle_state", artefact.route())))
        .respond_with(coded_problem(412, &["P-STALE"]))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            &artefact.change("lifecycle"),
            &cookie,
            &[("state", "deprecated"), ("tag", &artefact.tag("published"))],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("{}?done=stale", artefact.page()),
        location(&response)
    );
}

#[tokio::test]
async fn a_move_by_a_person_without_the_role_is_the_forbidden_page() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0", "published", ApprovalState::Approved);
    artefact.mount(&console).await;
    Mock::given(method("PUT"))
        .and(path(format!("{}/lifecycle_state", artefact.route())))
        .respond_with(coded_problem(403, &["P-FORBIDDEN"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("lifecycle"),
            &cookie,
            &[("state", "deprecated"), ("tag", &artefact.tag("published"))],
        )
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert!(body.contains("You may not see this page"));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_move_to_a_state_no_form_offers_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    artefact.mount(&console).await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("lifecycle"),
            &cookie,
            &[
                ("state", "published"),
                ("tag", &artefact.tag("release_candidate")),
            ],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("This lifecycle move is not offered."));
}

#[tokio::test]
async fn a_release_candidate_is_loaded_as_a_new_version_under_its_identifier() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-alpha.1", "development", ApprovalState::Draft);
    artefact.mount(&console).await;
    let new_id = format!("{MODULE_BASE}1.0.0-rc.1");
    Mock::given(method("POST"))
        .and(path(format!("{REST}/definition")))
        .and(header("prefer", "return=identifier"))
        .and(body_json_string(format!(
            r#"{{"_type":"DECISION_MODULE","id":{{"_type":"MODULE_ID","value":"{new_id}"}},"description":{{"_type":"RESOURCE_DESCRIPTION","lifecycle_state":"release_candidate"}}}}"#
        )))
        .respond_with(
            ResponseTemplate::new(201).set_body_string(format!(r#"{{"uid":"{new_id}"}}"#)),
        )
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            &artefact.change("version"),
            &cookie,
            &[("state", "release_candidate"), ("version", "1.0.0-rc.1")],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("/definitions/{}?done=loaded", encoded(&new_id)),
        location(&response)
    );
}

#[tokio::test]
async fn a_new_version_the_server_refuses_keeps_its_label_and_shows_the_code() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-alpha.1", "development", ApprovalState::Draft);
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/definition")))
        .respond_with(coded_problem(409, &["P-IDENTIFIER"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("version"),
            &cookie,
            &[("state", "release_candidate"), ("version", "1.0.0-rc.7")],
        )
        .await;
    assert_eq!(StatusCode::CONFLICT, response.status());
    assert!(body.contains("P-IDENTIFIER"));
    assert!(
        body.contains("value=\"1.0.0-rc.7\""),
        "the posted label is kept"
    );
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_version_label_that_is_no_word_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-alpha.1", "development", ApprovalState::Draft);
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/definition")))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("version"),
            &cookie,
            &[("state", "release_candidate"), ("version", "1.0 rc")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Give the version label as one word"));
}

/// A synthetic published version as a signer would upload it.
fn signed(id: &str) -> String {
    format!(
        r#"{{"_type":"DECISION_MODULE","id":{{"_type":"MODULE_ID","value":"{id}"}},"description":{{"_type":"RESOURCE_DESCRIPTION","lifecycle_state":"published"}},"authentication":{{"digest":"{HASH}"}}}}"#
    )
}

#[tokio::test]
async fn a_signed_published_version_is_loaded_and_opened() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    artefact.mount(&console).await;
    let published = format!("{MODULE_BASE}1.0.0");
    Mock::given(method("POST"))
        .and(path(format!("{REST}/definition")))
        .and(body_string_contains("\"published\""))
        .respond_with(
            ResponseTemplate::new(201).set_body_string(format!(r#"{{"uid":"{published}"}}"#)),
        )
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Signer One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            &artefact.change("publication"),
            &cookie,
            &[("published-text", &signed(&published))],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("/definitions/{}?done=loaded", encoded(&published)),
        location(&response)
    );
}

#[tokio::test]
async fn a_published_version_with_no_signature_or_approval_is_refused_with_its_codes() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/definition")))
        .respond_with(coded_problem(422, &["D9", "L-SIGNATURE"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Signer One", FIRST_TOKEN).await;
    let unsigned = format!(
        r#"{{"_type":"DECISION_MODULE","id":{{"value":"{MODULE_BASE}1.0.0"}},"description":{{"lifecycle_state":"published"}}}}"#
    );
    let (response, body) = console
        .post(
            &artefact.change("publication"),
            &cookie,
            &[("published-text", &unsigned)],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("D9"), "rule D9 is named");
    assert!(body.contains("L-SIGNATURE"), "the signature check is named");
    assert!(body.contains("The published version is not loaded."));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_publication_that_is_no_json_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/definition")))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Signer One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("publication"),
            &cookie,
            &[("published-text", "not a document")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("The value is not JSON."));
    assert!(body.contains("not a document"), "the posted text is kept");
}
