// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `OPTIONS` on the base: the ITS-REST 1.1.0 System API's `Options`, held
//! to the route table and to the conformance pass lists, and served with
//! no token.

#![expect(
    clippy::disallowed_types,
    reason = "the OpenAPI document and the manifest are read as JSON, the seams they are published at"
)]

use std::collections::BTreeSet;

use axum::Router;
use axum::routing::{get, options};
use ferrotask_server::api::BASE;
use ferrotask_server::api::system::{CONFORMANCE_PROFILE, manifest};
use http::StatusCode;
use serde_json::Value;

use crate::smart::{guarded, ml_dsa};

/// The repository root.
fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

// NOTE: ITS-REST 1.1.0 System API, "Options": the manifest carries the solution, its version, the vendor, the REST API release and the endpoints, with no member added.
#[test]
fn the_manifest_names_ferrotask_its_running_version_and_its_rest_1_1_0() {
    let manifest = serde_json::to_value(manifest()).unwrap();
    assert_eq!(
        std::collections::BTreeSet::from([
            "conformance_profile",
            "endpoints",
            "restapi_specs_version",
            "solution",
            "solution_version",
            "vendor"
        ]),
        manifest
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        "the manifest carries these members and no other"
    );
    assert_eq!("FerroTASK", manifest["solution"]);
    assert_eq!(env!("CARGO_PKG_VERSION"), manifest["solution_version"]);
    assert_eq!("Cadasto B.V.", manifest["vendor"]);
    assert_eq!("1.1.0", manifest["restapi_specs_version"]);
}

#[test]
fn the_endpoints_are_the_top_level_resources_of_the_route_table() {
    let document: Value = serde_json::from_str(include_str!("../../openapi.json")).unwrap();
    let described: BTreeSet<String> = document["paths"]
        .as_object()
        .unwrap()
        .keys()
        .filter_map(|path| {
            let first = path.trim_start_matches('/').split('/').next()?;
            (!first.is_empty()).then(|| format!("/{first}"))
        })
        .collect();
    let listed: BTreeSet<String> = manifest().endpoints.into_iter().collect();
    assert_eq!(described, listed);
    assert_eq!(listed.len(), manifest().endpoints.len(), "each once");
}

/// The classes of `draft` that `CONFORMANCE_PROFILE` claims.
fn claimed(draft: &str) -> BTreeSet<String> {
    CONFORMANCE_PROFILE
        .split("; ")
        .find_map(|part| part.strip_prefix(draft)?.strip_prefix(": "))
        .unwrap_or_else(|| panic!("the profile names {draft}"))
        .split(' ')
        .map(str::to_owned)
        .collect()
}

/// The case directory of each case on the pass list of `corpus`.
fn passed(corpus: &str) -> BTreeSet<String> {
    let list = std::fs::read_to_string(
        root()
            .join("conformance")
            .join(corpus)
            .join("pass-list.txt"),
    )
    .unwrap();
    list.lines()
        .filter_map(|line| line.strip_prefix("cases/"))
        .map(|case| case.split('/').next().unwrap().to_owned())
        .collect()
}

// NOTE: PROC 2.0.0 draft, "Conformance classes" and its rule tables: D rules show D and L, history rules E and S, worklist rules W, service rules S.
#[test]
fn the_proc_classes_claimed_are_those_its_passing_cases_show_and_the_rest_binding() {
    let mut shown = BTreeSet::new();
    for rule in passed("tp-cases") {
        let classes: &[&str] = match rule.chars().next() {
            Some('D') => &["D", "L"],
            Some('L') => &["L"],
            Some('E') => &["E"],
            Some('H') => &["E", "S"],
            Some('W') => &["W"],
            Some('S') => &["S"],
            _ => panic!("the pass list names the rule {rule} of no class"),
        };
        shown.extend(classes.iter().map(|class| (*class).to_owned()));
    }
    shown.extend(Ci::read().shown(PROC));
    assert_eq!(claimed(PROC), shown);
}

/// The PROC draft's name in the profile.
const PROC: &str = "openehr_proc 2.0.0-draft";

/// The CDS draft's name in the profile.
const CDS: &str = "openehr_cds 3.0.0-draft";

// NOTE: no specification governs this: our own design; the corpora hold no binding case, so each binding class is shown by one nextest suite of this crate's `it` binary.
const BINDINGS: [(&str, &str, &str); 3] = [
    (PROC, "R", "api_e2e"),
    (CDS, "CDS-Hooks", "hooks_e2e"),
    (CDS, "REST", "cds_binding_e2e"),
];

/// What CI's nextest run reads: the `it` binary's module list, each
/// suite's sources, the workflow and the change detector.
struct Ci {
    /// `tests/it/main.rs`.
    binary: String,
    /// The sources of each module, by its name.
    suites: std::collections::BTreeMap<String, String>,
    /// `.github/workflows/ci.yml`.
    workflow: String,
    /// `scripts/checks/affected.sh`.
    affected: String,
}

impl Ci {
    /// The repository as it stands.
    fn read() -> Self {
        let it = root().join("app/ferrotask-server/tests/it");
        let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
        let mut suites = std::collections::BTreeMap::new();
        for (_, _, suite) in BINDINGS {
            let file = it.join(format!("{suite}.rs"));
            let sources = if file.exists() {
                read(file)
            } else {
                let folder = it.join(suite);
                let mut text = String::new();
                for entry in std::fs::read_dir(&folder).into_iter().flatten() {
                    let path = entry.unwrap().path();
                    if path.extension().is_some_and(|extension| extension == "rs") {
                        text.push_str(&read(path));
                    }
                }
                text
            };
            suites.insert(suite.to_owned(), sources);
        }
        Self {
            binary: read(it.join("main.rs")),
            suites,
            workflow: read(root().join(".github/workflows/ci.yml")),
            affected: read(root().join("scripts/checks/affected.sh")),
        }
    }

    /// Whether CI's nextest run reaches `suite` and finds a test in it.
    fn runs(&self, suite: &str) -> bool {
        let declared = self
            .binary
            .lines()
            .any(|line| line.trim() == format!("mod {suite};"));
        let sources = self.suites.get(suite).map_or("", String::as_str);
        let attribute = |line: &str| {
            let line = line.trim();
            line == "#[test]" || line == "#[tokio::test]"
        };
        let tests = sources.lines().filter(|line| attribute(line)).count();
        let ignored = sources
            .lines()
            .filter(|line| line.trim().starts_with("#[ignore"))
            .count();
        // NOTE: no specification governs this: our own design; a suite behind `FERROTASK_E2E` runs only in CI's `e2e` job, over the packages `affected.sh` names.
        let lane = if suite.ends_with("_e2e") {
            self.workflow.contains("FERROTASK_E2E: \"1\"")
                && self
                    .affected
                    .lines()
                    .find_map(|line| line.strip_prefix("readonly E2E_PACKAGES="))
                    .is_some_and(|packages| {
                        packages
                            .trim_matches('"')
                            .split(' ')
                            .any(|package| package == "ferrotask-server")
                    })
        } else {
            true
        };
        declared
            && tests > ignored
            && lane
            && self.workflow.contains("cargo nextest run --workspace")
    }

    /// The binding classes of `draft` whose suite CI runs.
    fn shown(&self, draft: &str) -> BTreeSet<String> {
        BINDINGS
            .iter()
            .filter(|(of, _, suite)| *of == draft && self.runs(suite))
            .map(|(_, class, _)| (*class).to_owned())
            .collect()
    }
}

#[test]
fn each_binding_class_is_shown_by_a_suite_ci_runs() {
    let ci = Ci::read();
    for (draft, class, suite) in BINDINGS {
        assert!(
            ci.runs(suite),
            "{draft} {class}: CI runs no test of {suite}"
        );
    }
}

#[test]
fn a_suite_the_binary_does_not_declare_drops_its_class() {
    let mut ci = Ci::read();
    ci.binary = ci.binary.replace("mod hooks_e2e;", "");
    assert_eq!(
        BTreeSet::from([String::from("REST")]),
        ci.shown(CDS),
        "CDS-Hooks leaves the profile with its suite"
    );
}

#[test]
fn a_suite_with_no_test_drops_its_class() {
    let mut ci = Ci::read();
    ci.suites.insert(
        String::from("cds_binding_e2e"),
        String::from("fn no_test() {}\n"),
    );
    assert_eq!(BTreeSet::from([String::from("CDS-Hooks")]), ci.shown(CDS));
}

#[test]
fn a_suite_whose_tests_are_all_ignored_drops_its_class() {
    let mut ci = Ci::read();
    ci.suites.insert(
        String::from("api_e2e"),
        String::from("#[test]\n#[ignore]\nfn ignored() {}\n"),
    );
    assert!(ci.shown(PROC).is_empty(), "R leaves the profile");
}

#[test]
fn a_container_suite_ci_does_not_run_drops_its_class() {
    let mut ci = Ci::read();
    ci.workflow = ci.workflow.replace("FERROTASK_E2E: \"1\"", "");
    assert!(ci.shown(PROC).is_empty(), "R leaves the profile");
    assert!(ci.shown(CDS).is_empty(), "both CDS bindings leave it");
}

// NOTE: CDS 3.0.0 draft, master13 "Conformance classes": load, request and evaluation cases show Core, the retrieve service Data, the automation cases Automation.
#[test]
fn the_cds_classes_claimed_are_those_its_passing_cases_show_and_the_bindings() {
    let mut shown = BTreeSet::new();
    for suite in passed("cds-cases") {
        let class = match suite.as_str() {
            "invalid" | "valid" | "request" => "Core",
            "service" => "Data",
            "automation" => "Automation",
            _ => panic!("the pass list names the suite {suite} of no class"),
        };
        shown.insert(class.to_owned());
    }
    shown.extend(Ci::read().shown(CDS));
    assert_eq!(claimed(CDS), shown);
}

// NOTE: ITS-REST 1.1.0 System API, "Options": the route declares `security: []`, so it answers without a token.
#[tokio::test]
async fn options_on_the_base_answers_the_manifest_without_a_token() {
    let key = ml_dsa("options-key");
    let routes = Router::new().nest(
        BASE,
        Router::new()
            .route("/", options(ferrotask_server::api::system::options))
            .route(
                "/work_plan_execution",
                get(ferrotask_server::api::system::options),
            ),
    );
    let (app, _claims, _keys) = guarded(routes, &[&key], "", "");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    let response = client
        .request(reqwest::Method::OPTIONS, format!("http://{address}{BASE}"))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::OK, response.status());
    assert_eq!("OPTIONS", response.headers()["allow"]);
    let body: Value = response.json().await.unwrap();
    assert_eq!(serde_json::to_value(manifest()).unwrap(), body);
    let refused = client
        .get(format!("http://{address}{BASE}/work_plan_execution"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        StatusCode::UNAUTHORIZED,
        refused.status(),
        "no other route opens without a token"
    );
}
