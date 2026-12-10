// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::terminology::compile::{
    BoundCode, CompiledBindings, LoadError, Refusal, TermBindings, compile,
};
use ferrotask_engine::terminology::evaluate::{
    Answer, Missing, Note, Operation, Selection, Tally, Tested, Truth, Unknown, condition, is_a,
    predicate, select,
};
use ferrotask_engine::terminology::mapping::{SystemEntry, SystemMapping};
use ferrotask_testkit::terminology::{Call, Failing, FixtureError, FixtureTerminology};

/// A test-only URI for NPU, which the FHIR R4 registry does not name.
const NPU: &str = "urn:oid:1.2.208.176.2.1";
const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";

/// The term bindings of the `CKID_U25_EGFR.v0.1.0` guideline.
const CKID: &str = r#"{"ontology":{"term_bindings":{"NPU":{"bindings":{"gt0052":{"codes":["NPU::NPU01796"]},"gt0053":{"codes":["NPU::NPU23745"]}}}}}}"#;

/// The term bindings of the `QRISK2-2015_risk_calculation.v2` example that
/// the cases reach, `gt3003` and `gt3005`.
const QRISK2: &str = r#"{"ontology":{"term_bindings":{"READ2":{"bindings":{"gt3003":{"codes":["READ2::G5730"]},"gt3005":{"codes":["READ2::C10E"]}}},"ICD-10":{"bindings":{"gt3003":{"codes":["ICD-10::I48"]},"gt3005":{"codes":["ICD-10::E10"]}}},"ICD-10-UK":{"bindings":{"gt3003":{"codes":["ICD-10-UK::I48"]},"gt3005":{"codes":["ICD-10-UK::E10"]}}},"ICD-10-SE":{"bindings":{"gt3003":{"codes":["ICD-10-SE::I48"]},"gt3005":{"codes":["ICD-10-SE::E10"]}}},"CIE-10-CM-ES":{"bindings":{"gt3003":{"codes":["CIE-10-CM-ES::I48"]},"gt3005":{"codes":["CIE-10-CM-ES::E10"]}}},"SNOMED-CT":{"bindings":{"gt3003":{"codes":["SNOMED-CT::49436004"]},"gt3005":{"codes":["SNOMED-CT::46635009"]}}}}}}"#;

#[derive(serde::Deserialize)]
struct Guideline {
    ontology: Ontology,
}

#[derive(serde::Deserialize)]
struct Ontology {
    term_bindings: BTreeMap<String, TerminologyBindings>,
}

#[derive(serde::Deserialize)]
struct TerminologyBindings {
    bindings: BTreeMap<String, Codes>,
}

#[derive(serde::Deserialize)]
struct Codes {
    codes: Vec<String>,
}

/// Reads the term bindings of a guideline's JSON, each code list with its
/// JSON path.
fn read_bindings(json: &str) -> TermBindings {
    let guideline: Guideline = serde_json::from_str(json).unwrap();
    let mut bindings = TermBindings::new();
    for (terminology_id, set) in guideline.ontology.term_bindings {
        for (gt, codes) in set.bindings {
            let path = format!("/ontology/term_bindings/{terminology_id}/bindings/{gt}/codes");
            bindings = bindings.with(terminology_id.clone(), gt, codes.codes, path);
        }
    }
    bindings
}

fn reached(gts: &[&str]) -> BTreeSet<String> {
    gts.iter().map(|gt| (*gt).to_owned()).collect()
}

fn npu_mapping() -> SystemMapping {
    SystemMapping::deployed(
        Some("test-npu"),
        BTreeMap::from([("NPU".to_owned(), SystemEntry::new(NPU))]),
    )
    .unwrap()
}

fn coded<'a>(terminology_id: &'a str, code: &'a str) -> Tested<'a> {
    Tested::Coded {
        terminology_id,
        code,
    }
}

/// Compiles `bindings` for `gts` and fails the test on a refusal.
async fn compiled(
    bindings: &TermBindings,
    gts: &[&str],
    mapping: &SystemMapping,
    translate: bool,
    port: &FixtureTerminology,
) -> CompiledBindings {
    compile(bindings, &reached(gts), mapping, translate, port)
        .await
        .unwrap()
}

/// The `CKID_U25_EGFR.v0.1.0` analyte bindings with NPU configured.
async fn ckid(port: &FixtureTerminology) -> CompiledBindings {
    let bindings = read_bindings(CKID);
    compiled(
        &bindings,
        &["gt0052", "gt0053"],
        &npu_mapping(),
        false,
        port,
    )
    .await
}

fn one_code(terminology_id: &str, gt: &str, code: &str) -> TermBindings {
    TermBindings::new().with(
        terminology_id,
        gt,
        vec![code.to_owned()],
        format!("/terminology/term_bindings/{terminology_id}/bindings/{gt}/codes"),
    )
}

// ---- load ----------------------------------------------------------------

#[tokio::test]
async fn an_unmapped_terminology_id_an_is_a_reaches_is_refused_at_load() {
    let bindings = read_bindings(CKID);
    let port = FixtureTerminology::new();
    let error = compile(
        &bindings,
        &reached(&["gt0052"]),
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await
    .unwrap_err();
    let LoadError::Refused(refusals) = error else {
        panic!("a refusal, not {error:?}");
    };
    assert_eq!(
        vec![Refusal::UnmappedTerminology {
            terminology_id: "NPU".to_owned(),
            path: "/ontology/term_bindings/NPU/bindings/gt0052/codes".to_owned(),
        }],
        refusals,
        "NPU is named with its JSON path"
    );
    assert!(port.calls().is_empty(), "nothing is asked of the server");
}

#[tokio::test]
async fn a_terminology_id_no_is_a_reaches_needs_no_mapping() {
    let bindings = read_bindings(CKID);
    let port = FixtureTerminology::new();
    let compiled = compiled(
        &bindings,
        &["gt0099"],
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await;
    assert_eq!(
        None,
        compiled.systems_of("gt0052"),
        "nothing compiled for an unreached gt-code"
    );
}

#[tokio::test]
async fn an_unknown_value_set_uri_is_refused_at_load() {
    let url = "http://example.org/fhir/ValueSet/unknown";
    let bindings = one_code("SNOMED-CT", "gt0020", url);
    let port = FixtureTerminology::new();
    let error = compile(
        &bindings,
        &reached(&["gt0020"]),
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, LoadError::Refused(r) if r == &[Refusal::UnknownValueSet {
            url: url.to_owned(),
            path: "/terminology/term_bindings/SNOMED-CT/bindings/gt0020/codes/0".to_owned(),
        }]),
        "{error:?}"
    );
    assert_eq!(
        vec![Call::Expand {
            value_set: url.to_owned()
        }],
        port.calls(),
        "the value set is checked with $expand"
    );
}

#[tokio::test]
async fn a_known_value_set_compiles_and_a_failed_check_is_a_typed_failure() {
    let url = "http://example.org/fhir/ValueSet/anticoagulants";
    let bindings = one_code("SNOMED-CT", "gt0020", url);
    let known = FixtureTerminology::new().with_value_set(url, &[]);
    let compiled = compiled(
        &bindings,
        &["gt0020"],
        &SystemMapping::shipped(),
        false,
        &known,
    )
    .await;
    assert_eq!(
        Some(&vec![BoundCode::ValueSet(url.to_owned())]),
        compiled.systems_of("gt0020").and_then(|s| s.get(SCT)),
        "the canonical is bound under SNOMED CT"
    );
    let failing = FixtureTerminology::new().failing(Failing::Expand);
    let error = compile(
        &bindings,
        &reached(&["gt0020"]),
        &SystemMapping::shipped(),
        false,
        &failing,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            error,
            LoadError::Call {
                source: FixtureError::Refused,
                ..
            }
        ),
        "a failed check is no unknown value set: {error:?}"
    );
}

#[tokio::test]
async fn a_code_of_no_form_is_refused_at_load() {
    let bindings = one_code("LOINC", "gt0020", "creatinine");
    let port = FixtureTerminology::new();
    let error = compile(
        &bindings,
        &reached(&["gt0020"]),
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, LoadError::Refused(r) if matches!(r.as_slice(), [Refusal::Unclassified { .. }])),
        "{error:?}"
    );
}

#[tokio::test]
async fn the_qrisk2_example_resolves_its_snomed_and_icd10_bindings_under_the_defaults() {
    let bindings = read_bindings(QRISK2);
    let port = FixtureTerminology::new();
    let error = compile(
        &bindings,
        &reached(&["gt3003", "gt3005"]),
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await
    .unwrap_err();
    let LoadError::Refused(refusals) = error else {
        panic!("refusals, not {error:?}");
    };
    let unmapped: BTreeSet<String> = refusals
        .iter()
        .map(|refusal| match refusal {
            Refusal::UnmappedTerminology { terminology_id, .. } => terminology_id.clone(),
            other => panic!("only unmapped ids, not {other:?}"),
        })
        .collect();
    assert_eq!(
        reached(&["CIE-10-CM-ES", "ICD-10-SE", "ICD-10-UK", "READ2"]),
        unmapped,
        "the ids the registry does not name are refused, SNOMED-CT and ICD-10 resolve"
    );
    let editions = ["CIE-10-CM-ES", "ICD-10-SE", "ICD-10-UK", "READ2"]
        .map(|id| (id.to_owned(), SystemEntry::new(format!("urn:test:{id}"))));
    let mapping = SystemMapping::deployed(Some("test-editions"), BTreeMap::from(editions)).unwrap();
    let compiled = compiled(&bindings, &["gt3003", "gt3005"], &mapping, false, &port).await;
    let gt3003 = compiled.systems_of("gt3003").unwrap();
    assert_eq!(
        Some(&vec![BoundCode::Code {
            system: SCT.to_owned(),
            code: "49436004".to_owned()
        }]),
        gt3003.get(SCT),
        "SNOMED-CT resolves to the SNOMED CT system"
    );
    assert_eq!(
        Some(&vec![BoundCode::Code {
            system: "http://hl7.org/fhir/sid/icd-10".to_owned(),
            code: "I48".to_owned()
        }]),
        gt3003.get("http://hl7.org/fhir/sid/icd-10"),
        "ICD-10 resolves to the WHO edition"
    );
    assert_eq!(
        "test-editions",
        compiled.mapping_version(),
        "the program records the mapping version"
    );
}

// ---- binding kinds --------------------------------------------------------

#[tokio::test]
async fn a_code_asks_subsumes_with_the_bound_code_as_a() {
    let bindings = one_code("SNOMED-CT", "gt0020", "SNOMED-CT::372862008");
    let port = FixtureTerminology::new().with_subsumption(SCT, "372862008", "372756006");
    let compiled = compiled(
        &bindings,
        &["gt0020"],
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await;
    let answer = is_a(&compiled, "gt0020", coded("SNOMED-CT", "372756006"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::True, answer, "subsumes is true");
    assert_eq!(
        vec![Call::Subsumes {
            system: SCT.to_owned(),
            code_a: "372862008".to_owned(),
            code_b: "372756006".to_owned()
        }],
        port.calls(),
        "codeA is the bound code and codeB the value"
    );
    let equal = is_a(&compiled, "gt0020", coded("SNOMED-CT", "372862008"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::True, equal, "equivalent is true");
    let above = FixtureTerminology::new().with_subsumption(SCT, "1", "372862008");
    let parent = is_a(&compiled, "gt0020", coded("SNOMED-CT", "1"), &above)
        .await
        .unwrap();
    assert_eq!(Answer::False, parent, "subsumed-by is false");
    let other = is_a(&compiled, "gt0020", coded("SNOMED-CT", "2"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::False, other, "not-subsumed is false");
}

#[tokio::test]
async fn a_code_uri_under_a_configured_prefix_asks_subsumes_with_the_rest() {
    let entries = BTreeMap::from([(
        "ICD10".to_owned(),
        SystemEntry::new("http://hl7.org/fhir/sid/icd-10")
            .with_code_prefix("http://who.int/icd10/id/"),
    )]);
    let mapping = SystemMapping::deployed(Some("test-prefix"), entries).unwrap();
    let bindings = one_code("ICD10", "gt0105", "http://who.int/icd10/id/I48");
    let port = FixtureTerminology::new();
    let compiled = compiled(&bindings, &["gt0105"], &mapping, false, &port).await;
    let answer = is_a(&compiled, "gt0105", coded("ICD-10", "I48"), &port)
        .await
        .unwrap();
    assert_eq!(
        Answer::True,
        answer,
        "the ICD-10 spelling reaches the same system"
    );
    assert_eq!(
        vec![Call::Subsumes {
            system: "http://hl7.org/fhir/sid/icd-10".to_owned(),
            code_a: "I48".to_owned(),
            code_b: "I48".to_owned()
        }],
        port.calls(),
        "the code is what the prefix leaves"
    );
}

#[tokio::test]
async fn an_implicit_value_set_and_a_canonical_ask_validate_code() {
    let ecl = "http://snomed.info/sct?fhir_vs=ecl/<<372862008";
    let canonical = "http://example.org/fhir/ValueSet/anticoagulants";
    let bindings = TermBindings::new().with(
        "SNOMED-CT",
        "gt0020",
        vec![ecl.to_owned(), canonical.to_owned()],
        "/terminology/term_bindings/SNOMED-CT/bindings/gt0020/codes",
    );
    let port = FixtureTerminology::new()
        .with_value_set(ecl, &[])
        .with_value_set(canonical, &[(SCT, "372756006")]);
    let compiled = compiled(
        &bindings,
        &["gt0020"],
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await;
    assert_eq!(
        vec![Call::Expand {
            value_set: canonical.to_owned()
        }],
        port.calls(),
        "only the canonical is checked at load"
    );
    let answer = is_a(&compiled, "gt0020", coded("SNOMED-CT", "372756006"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::True, answer, "a member of the canonical");
    assert_eq!(
        vec![
            Call::ValidateCode {
                value_set: ecl.to_owned(),
                code: "372756006".to_owned()
            },
            Call::ValidateCode {
                value_set: canonical.to_owned(),
                code: "372756006".to_owned()
            },
        ],
        port.calls().split_off(1),
        "both are asked with $validate-code, in binding order"
    );
}

#[tokio::test]
async fn an_unsupported_value_set_or_operation_is_a_typed_failure() {
    let ecl = "http://snomed.info/sct?fhir_vs=ecl/<<372862008";
    let bindings = one_code("SNOMED-CT", "gt0020", ecl);
    let port = FixtureTerminology::new();
    let compiled = compiled(
        &bindings,
        &["gt0020"],
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await;
    let error = is_a(&compiled, "gt0020", coded("SNOMED-CT", "1"), &port)
        .await
        .unwrap_err();
    assert_eq!(
        Operation::ValidateCode,
        error.operation(),
        "the operation is named"
    );
    assert_eq!(ecl, error.target(), "the value set is named");
    assert!(
        matches!(error.call(), FixtureError::UnknownValueSet(_)),
        "never not-a-member: {error:?}"
    );
    let refusing = FixtureTerminology::new().failing(Failing::Subsumes);
    let codes = one_code("SNOMED-CT", "gt0021", "SNOMED-CT::1");
    let compiled = compile(
        &codes,
        &reached(&["gt0021"]),
        &SystemMapping::shipped(),
        false,
        &refusing,
    )
    .await
    .unwrap();
    let error = is_a(&compiled, "gt0021", coded("SNOMED-CT", "1"), &refusing)
        .await
        .unwrap_err();
    assert_eq!(Operation::Subsumes, error.operation(), "never not-subsumed");
    assert!(
        !error.to_string().contains("SNOMED-CT::1") && !error.to_string().contains("\"1\""),
        "the message names no tested value: {error}"
    );
}

// ---- which bindings apply --------------------------------------------------

#[tokio::test]
async fn several_codes_answer_true_when_any_does() {
    let bindings = TermBindings::new().with(
        "ATC",
        "gt3004",
        ["C02", "C03", "C07"].map(|c| format!("ATC::{c}")).to_vec(),
        "/terminology/term_bindings/ATC/bindings/gt3004/codes",
    );
    let atc = "http://www.whocc.no/atc";
    let port = FixtureTerminology::new().with_subsumption(atc, "C07", "C07AB02");
    let compiled = compiled(
        &bindings,
        &["gt3004"],
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await;
    let answer = is_a(&compiled, "gt3004", coded("ATC", "C07AB02"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::True, answer, "the third code answers true");
    let none = is_a(&compiled, "gt3004", coded("ATC", "N02BE01"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::False, none, "every code answers false");
}

#[tokio::test]
async fn a_value_in_another_terminology_is_unknown_with_no_call() {
    let port = FixtureTerminology::new();
    let compiled = ckid(&port).await;
    let answer = is_a(&compiled, "gt0052", coded("LOINC", "2160-0"), &port)
        .await
        .unwrap();
    assert_eq!(
        Answer::Unknown(Unknown::NoBinding {
            terminology_id: "LOINC".to_owned()
        }),
        answer,
        "LOINC against an NPU-only gt-code"
    );
    let (truth, note) = condition(&compiled, "gt0052", true, coded("LOINC", "2160-0"), &port)
        .await
        .unwrap();
    assert_eq!(Truth::Unknown, truth, "!is_a of unknown is unknown");
    assert!(
        matches!(note, Some(Note::Unknown(Unknown::NoBinding { .. }))),
        "{note:?}"
    );
    assert!(
        port.calls().is_empty(),
        "no call, and no translation by default"
    );
}

#[tokio::test]
async fn translation_is_asked_only_when_the_deployment_turns_it_on() {
    let bindings = read_bindings(CKID);
    let port = FixtureTerminology::new().with_translation(LOINC, "2160-0", NPU, &["NPU01796"]);
    let compiled = compiled(&bindings, &["gt0052"], &npu_mapping(), true, &port).await;
    let answer = is_a(&compiled, "gt0052", coded("LOINC", "2160-0"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::True, answer, "the translation is creatinine");
    assert_eq!(
        Some(&Call::Translate {
            code: "2160-0".to_owned(),
            target_system: NPU.to_owned()
        }),
        port.calls().first(),
        "the value is translated into the bound system"
    );
    let untranslated = is_a(&compiled, "gt0052", coded("LOINC", "0000-0"), &port)
        .await
        .unwrap();
    assert!(
        matches!(untranslated, Answer::Unknown(Unknown::NoBinding { .. })),
        "no translation stays unknown: {untranslated:?}"
    );
}

#[tokio::test]
async fn an_unmapped_value_id_is_unknown_counted_and_the_aliases_resolve() {
    let port = FixtureTerminology::new();
    let bindings = one_code("SNOMED-CT", "gt0020", "SNOMED-CT::372862008");
    let compiled = compiled(
        &bindings,
        &["gt0020"],
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await;
    let selected = select(&compiled, "gt0020", false, &[coded("READ2", "22K")], &port)
        .await
        .unwrap();
    assert_eq!(
        &[(
            0,
            Unknown::UnmappedTerminology {
                terminology_id: "READ2".to_owned()
            }
        )],
        selected.unknown(),
        "the entry is named with its id"
    );
    assert!(selected.is_unknown(), "the variable is unknown");
    assert!(port.calls().is_empty(), "no call");
    let mut tally = Tally::default();
    tally.count_selected("Some_guideline.v1", "gt0002", &selected);
    assert_eq!(1, tally.unmapped("READ2"), "counted per id");
    for spelling in ["SNOMED-CT", "SNOMED CT", "SNOMED_CT"] {
        let answer = is_a(&compiled, "gt0020", coded(spelling, "372862008"), &port)
            .await
            .unwrap();
        assert_eq!(Answer::True, answer, "{spelling} resolves to SNOMED CT");
    }
}

#[tokio::test]
async fn a_local_value_resolves_inside_the_artefact() {
    let port = FixtureTerminology::new();
    let compiled = ckid(&port).await;
    let same = is_a(&compiled, "gt0052", coded("local", "gt0052"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::True, same, "the gt-code itself");
    let other = is_a(&compiled, "gt0052", coded("local", "at0010"), &port)
        .await
        .unwrap();
    assert_eq!(Answer::False, other, "another local code");
    assert!(port.calls().is_empty(), "never sent to the server");
}

// ---- the CKID_U25_EGFR.v0.1.0 analyte case -------------------------------

#[tokio::test]
async fn the_ckid_analyte_predicate_keeps_creatinine_and_drops_another_analyte() {
    let port = FixtureTerminology::new();
    let compiled = ckid(&port).await;
    let entries = [coded("NPU", "NPU01796"), coded("NPU", "NPU23745")];
    let selected = select(&compiled, "gt0052", false, &entries, &port)
        .await
        .unwrap();
    assert_eq!(&[0], selected.kept(), "the creatinine entry is kept");
    assert_eq!(&[1], selected.dropped(), "the cystatin C entry is dropped");
    assert!(!selected.is_unknown(), "the variable is known");
}

#[tokio::test]
async fn a_loinc_analyte_makes_the_creatinine_variable_unknown_and_is_recorded() {
    let port = FixtureTerminology::new();
    let compiled = ckid(&port).await;
    let entries = [coded("NPU", "NPU01796"), coded("LOINC", "2160-0")];
    let selected = select(&compiled, "gt0052", false, &entries, &port)
        .await
        .unwrap();
    assert!(
        selected.is_unknown(),
        "the variable is unknown, == null of it included"
    );
    assert_eq!(
        &[(
            1,
            Unknown::NoBinding {
                terminology_id: "LOINC".to_owned()
            }
        )],
        selected.unknown(),
        "the record names the entry and LOINC"
    );
}

#[tokio::test]
async fn a_failed_subsumes_fails_the_ckid_evaluation() {
    let port = FixtureTerminology::new().failing(Failing::Subsumes);
    let compiled = ckid(&port).await;
    let error = select(
        &compiled,
        "gt0052",
        false,
        &[coded("NPU", "NPU01796")],
        &port,
    )
    .await
    .unwrap_err();
    assert_eq!(Operation::Subsumes, error.operation(), "a typed failure");
    assert_eq!(NPU, error.target(), "naming the system");
}

#[tokio::test]
async fn an_uncoded_or_absent_analyte_is_dropped_with_no_call_and_counted() {
    let port = FixtureTerminology::new();
    let compiled = ckid(&port).await;
    let entries = [Tested::Uncoded, Tested::Absent];
    let selected = select(&compiled, "gt0052", false, &entries, &port)
        .await
        .unwrap();
    assert!(selected.kept().is_empty(), "neither is selected");
    assert_eq!(
        &[(0, Missing::Uncoded), (1, Missing::Absent)],
        selected.excluded(),
        "each is recorded as uncoded or absent"
    );
    assert!(!selected.is_unknown(), "the variable stays known");
    assert!(port.calls().is_empty(), "no terminology call");
    let mut tally = Tally::default();
    tally.count_selected("CKID_U25_EGFR.v0.1.0", "gt0021", &selected);
    assert_eq!(
        1,
        tally.missing("CKID_U25_EGFR.v0.1.0", "gt0021", Missing::Uncoded),
        "uncoded counted"
    );
    assert_eq!(
        1,
        tally.missing("CKID_U25_EGFR.v0.1.0", "gt0021", Missing::Absent),
        "absent counted"
    );
}

#[tokio::test]
async fn a_negated_predicate_drops_an_uncoded_or_absent_entry_as_is_a_does() {
    let port = FixtureTerminology::new();
    let compiled = ckid(&port).await;
    for value in [Tested::Uncoded, Tested::Absent] {
        let selection = predicate(&compiled, "gt0052", true, value, &port)
            .await
            .unwrap();
        assert!(
            matches!(selection, Selection::Excluded(_)),
            "{value:?}: {selection:?}"
        );
    }
    let kept = predicate(&compiled, "gt0052", true, coded("NPU", "NPU23745"), &port)
        .await
        .unwrap();
    assert_eq!(Selection::Kept, kept, "!is_a keeps another analyte");
    assert_eq!(1, port.calls().len(), "only the coded entry made a call");
}

// ---- a when or a pre-condition -------------------------------------------

#[tokio::test]
async fn a_negated_when_on_free_text_or_an_absent_entry_is_unknown_and_counted() {
    let bindings = one_code("ATC", "gt0020", "ATC::B01AA");
    let port = FixtureTerminology::new();
    let compiled = compiled(
        &bindings,
        &["gt0020"],
        &SystemMapping::shipped(),
        false,
        &port,
    )
    .await;
    let mut tally = Tally::default();
    for (value, missing) in [
        (Tested::Uncoded, Missing::Uncoded),
        (Tested::Absent, Missing::Absent),
    ] {
        let (truth, note) = condition(&compiled, "gt0020", true, value, &port)
            .await
            .unwrap();
        assert_eq!(Truth::Unknown, truth, "the rule does not fire on {value:?}");
        assert_eq!(
            Some(Note::Missing(missing)),
            note,
            "recorded as {missing:?}"
        );
        tally.count("Anticoagulant_check.v1", "gt0010", &note.unwrap());
        let (truth, _) = condition(&compiled, "gt0020", false, value, &port)
            .await
            .unwrap();
        assert_eq!(
            Truth::Unknown,
            truth,
            "an is_a pre-condition does not apply on {value:?}"
        );
    }
    assert!(port.calls().is_empty(), "no terminology call");
    assert_eq!(
        1,
        tally.missing("Anticoagulant_check.v1", "gt0010", Missing::Uncoded),
        "counted"
    );
    assert_eq!(
        1,
        tally.missing("Anticoagulant_check.v1", "gt0010", Missing::Absent),
        "counted"
    );
}
