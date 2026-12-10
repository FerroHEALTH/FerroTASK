// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The GDL2 corpus runner: the pass list it holds, every failure tied to its
//! issue, the literal forms of the case files (Q10), the runner's
//! terminology mapping, and the evaluation stage on a corpus case file.

use std::future::Future;
use std::path::Path;

use ferrotask_engine::terminology::mapping::SystemMapping;
use ferrotask_testkit::conformance::{Corpus, record};
use ferrotask_testkit::gdl2_corpus::{Literal, Patched, mapping, run, run_case_file};

const SPECS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/specs");

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn conformance_the_gdl2_corpora_hold_their_pass_list() {
    let patched = Patched::apply().unwrap();
    let cases = block_on(run(&patched)).unwrap();
    assert_eq!(cases.len(), 694 + 25, "every case file and guideline");
    let outcome = record(Corpus::Gdl2, &cases).unwrap();
    let uncited: Vec<_> = cases
        .iter()
        .filter_map(|case| case.failure().map(|reason| (case.path(), reason)))
        .filter(|(_, reason)| {
            reason
                .rsplit_once("(#")
                .is_none_or(|(_, n)| n.trim_end_matches(')').parse::<u32>().is_err())
        })
        .collect();
    assert!(uncited.is_empty(), "failures with no issue: {uncited:#?}");
    let unjudged: Vec<_> = cases
        .iter()
        .filter_map(|case| case.failure().map(|reason| (case.path(), reason)))
        .filter(|(path, reason)| {
            reason.ends_with("(#52)") && !path.ends_with("/DAS28-ESR_Calculation.v1.gdl2.json")
        })
        .collect();
    assert!(
        unjudged.is_empty(),
        "failures adjudicated against no issue but the runner's own: {unjudged:#?}"
    );
    assert!(
        outcome.regressed.is_empty(),
        "listed passes regressed: {:?}",
        outcome.regressed
    );
}

#[test]
fn the_literal_forms_of_a_case_file_read() {
    assert_eq!(
        Literal::read("0|local::at0027|No (+0)|"),
        Literal::Ordinal {
            value: 0,
            terminology: "local".to_owned(),
            code: "at0027".to_owned(),
            text: "No (+0)".to_owned(),
        }
    );
    assert_eq!(
        Literal::read("local::at0036|Prolonged DAPT not recommended|"),
        Literal::Coded {
            terminology: "local".to_owned(),
            code: "at0036".to_owned(),
            text: "Prolonged DAPT not recommended".to_owned(),
        }
    );
    assert_eq!(
        Literal::read("76,a"),
        Literal::Quantity {
            magnitude: 76.0,
            units: "a".to_owned(),
        }
    );
    assert_eq!(
        Literal::read("120,mm[Hg]"),
        Literal::Quantity {
            magnitude: 120.0,
            units: "mm[Hg]".to_owned(),
        }
    );
    assert_eq!(Literal::read("-2"), Literal::Number("-2".to_owned()));
    assert_eq!(Literal::read("true"), Literal::Boolean(true));
    assert_eq!(
        Literal::read("1950-01-01T00:00:00Z"),
        Literal::Text("1950-01-01T00:00:00Z".to_owned())
    );
}

#[test]
fn the_runner_maps_npu_and_the_shipped_defaults_do_not() {
    assert_eq!(SystemMapping::shipped().system("NPU"), None);
    assert_eq!(
        mapping().unwrap().system("NPU"),
        Some("urn:oid:1.2.208.176.2.1")
    );
}

/// The NICE NG143 guideline, every binding moved into the corpus's NG143
/// OPT, written to `dir`.
fn ng143(dir: &Path) -> std::path::PathBuf {
    let text =
        std::fs::read_to_string(Path::new(SPECS).join(
            "gdl-guideline-models/guidelines/NICE_NG143_Traffic_Light_Assessment.v0.gdl2.json",
        ))
        .unwrap();
    let key = "\"template_id\": \"";
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(key) {
        let (head, tail) = rest.split_at(at + key.len());
        out.push_str(head);
        out.push_str("NG143 Traffic Light");
        rest = tail.split_at(tail.find('"').unwrap()).1;
    }
    out.push_str(rest);
    let path = dir.join("NICE_NG143_Traffic_Light_Assessment.v0.gdl2.json");
    std::fs::write(&path, out).unwrap();
    path
}

#[test]
fn a_case_file_evaluates_against_its_expected_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let guideline = ng143(dir.path());
    let templates = Path::new(SPECS).join("gdl-guideline-models/templates");
    let cases = Path::new(SPECS)
        .join("gdl-guideline-models/guidelines/NICE_NG143_Traffic_Light_Assessment.v0.test.yml");
    let outcome = block_on(run_case_file(&cases, &guideline, &templates));
    assert_eq!(outcome, Ok(()));
}
