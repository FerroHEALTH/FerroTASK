// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Whose entries a rule reads, and in which version of a composition: CDS
//! 3.0.0 draft master06, "Candidates, rows and the anchor", over a CDR that
//! holds each version with its lifecycle state.
//!
//! The example module asks for the subject's diagnoses as a list. Its first
//! test case holds one composition with two of them.

#![expect(
    clippy::disallowed_types,
    reason = "a composition is changed by its canonical JSON"
)]

use ferrotask_cds::evaluate::Evaluation;
use ferrotask_cds::evaluate::request::admit;
use ferrotask_cds::evaluate::retrieve::Ehr;
use ferrotask_cds::set::LoadedModule;
use ferrotask_cds::suite;
use ferrotask_cds_hooks::response::Indicator;
use ferrotask_engine::cdr::{
    Column, CompositionVersion, EhrId, LifecycleCode, Rows, StoredVersion, VersionContent,
    VersionUid,
};
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use serde_json::{Value, json};

use crate::evaluation::{engine, loaded};
use crate::fixture::example;

/// The subject's EHR.
const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

/// The versioned composition of the cases.
const OBJECT: &str = "5a1b4c3e-9d2f-4e61-8a7b-0c1d2e3f4a5b";

/// The uid of version `n` of the versioned object `object`.
fn uid(object: &str, n: usize) -> String {
    format!("{object}::example.org::{n}")
}

/// One composition's versions, oldest first: each its lifecycle code and
/// its content, none for a deletion.
type History = Vec<(&'static str, Option<Value>)>;

/// The composition of the example's first case: two diagnoses about the
/// subject.
fn diagnoses() -> Value {
    example()["test_cases"][0]["compositions"][0].clone()
}

/// Sets the subject of every entry of `composition` to `subject`.
fn about(mut composition: Value, subject: &Value) -> Value {
    for entry in composition["content"].as_array_mut().expect("entries") {
        set_subject(entry, subject);
    }
    composition
}

/// Sets the subject of each entry at or below `node`.
fn set_subject(node: &mut Value, subject: &Value) {
    if node.get("subject").is_some() {
        node["subject"] = subject.clone();
    }
    for item in node
        .get_mut("items")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        set_subject(item, subject);
    }
}

/// The composition as a form saves it half way: no composer, language,
/// territory or category, and entries that name no subject.
fn half_filled(mut composition: Value) -> Value {
    let form = composition.as_object_mut().expect("a composition");
    for member in ["composer", "language", "territory", "category"] {
        form.remove(member);
    }
    for entry in composition["content"].as_array_mut().expect("the content") {
        entry.as_object_mut().expect("an entry").remove("subject");
    }
    composition
}

/// The composition without its entries.
fn emptied(mut composition: Value) -> Value {
    composition
        .as_object_mut()
        .expect("a composition")
        .remove("content");
    composition
}

/// A `PARTY_RELATED` of the openEHR group "subject relationship".
fn related(code: &str, rubric: &str) -> Value {
    json!({
        "_type": "PARTY_RELATED",
        "relationship": {
            "_type": "DV_CODED_TEXT",
            "value": rubric,
            "defining_code": {
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
                "code_string": code
            }
        }
    })
}

/// Evaluates the example over a CDR that holds `histories`, its query
/// answering every version of each that holds an entry.
async fn evaluated(histories: Vec<(&str, History)>) -> Evaluation {
    edited(histories, None).await
}

/// Evaluates as [`evaluated`] does, with the composition `open` in a form.
async fn edited(histories: Vec<(&str, History)>, open: Option<Value>) -> Evaluation {
    evaluated_by(&loaded(&example()), histories, open).await
}

/// Evaluates `module` as [`edited`] does.
async fn evaluated_by(
    module: &LoadedModule,
    histories: Vec<(&str, History)>,
    open: Option<Value>,
) -> Evaluation {
    let ehr = EhrId::new(EHR);
    let mut cdr = FixtureCdr::default();
    let mut rows = Vec::new();
    for (object, history) in histories {
        for (index, (code, content)) in history.into_iter().enumerate() {
            let n = index + 1;
            let entries = content.as_ref().is_some_and(|c| c.get("content").is_some());
            if entries {
                rows.push(vec![
                    serde_json::value::to_raw_value(&uid(object, n)).expect("a cell"),
                ]);
            }
            cdr = cdr.with_version(
                ehr.clone(),
                StoredVersion {
                    uid: VersionUid::new(uid(object, n)),
                    state: LifecycleCode::of(Some(code)),
                    preceding: (n > 1).then(|| VersionUid::new(uid(object, n - 1))),
                    committed: None,
                    content: match content {
                        Some(content) if code == "532" => {
                            VersionContent::Composition(CompositionVersion::new(
                                serde_json::from_value(content).expect("a composition"),
                            ))
                        }
                        Some(content) => VersionContent::Partial(
                            serde_json::value::to_raw_value(&content).expect("JSON"),
                        ),
                        None => VersionContent::Nothing,
                    },
                },
            );
        }
    }
    evaluate(module, cdr, rows, open).await
}

/// Evaluates `module` over `cdr`, whose compiled queries answer `rows`, with
/// the composition `open` in a form.
async fn evaluate(
    module: &LoadedModule,
    cdr: FixtureCdr,
    rows: Vec<Vec<Box<serde_json::value::RawValue>>>,
    open: Option<Value>,
) -> Evaluation {
    let ehr = EhrId::new(EHR);
    let case = &module.module().test_cases.as_ref().expect("cases")[0];
    let request: EvaluationRequest = serde_json::from_value(json!({
        "_type": "EVALUATION_REQUEST",
        "module": module.module().id,
        "subject": {"_type": "HIER_OBJECT_ID", "value": EHR},
        "instant": case.instant,
        "time_zone": case.time_zone,
        "inputs": case.inputs,
        "clinical_use": false,
        "requested_by": "test",
        "requested_time": case.instant,
    }))
    .expect("a request");
    let admitted = admit(module, request, &std::collections::BTreeMap::new()).expect("admitted");
    let cdr = module.requirements().iter().fold(cdr, |cdr, requirement| {
        cdr.with_rows(
            requirement.stored_query().query(),
            Some(&ehr),
            Rows {
                columns: vec![Column {
                    name: "#0".to_owned(),
                    path: None,
                }],
                rows: rows.clone(),
            },
        )
    });
    let now = "2026-03-31T10:00:00+00:00[UTC]"
        .parse::<jiff::ZonedDateTime>()
        .expect("an instant");
    let mut read = Ehr::read(module, (&ehr, &now), &cdr)
        .await
        .expect("the EHR reads");
    if let Some(open) = open {
        let open = serde_json::from_value(open).expect("a composition");
        read.edit(1, &open).expect("the form's composition reads");
    }
    ferrotask_cds::evaluate::evaluate_rendering(
        module,
        &admitted,
        &read,
        &suite::Fixtures::of(case),
        &engine(),
    )
    .await
}

/// The state of the diagnoses with its reason, the uids of the versions
/// read, and the entries left out by reason.
type Told = (ValueState, Option<String>, Vec<String>, Vec<(String, i32)>);

/// What `evaluation` says of the diagnoses.
fn told(evaluation: &Evaluation) -> Told {
    let result = &evaluation.result;
    let state = result
        .requirement_states
        .iter()
        .flatten()
        .next()
        .expect("the requirement's state");
    let mut read: Vec<String> = result
        .inputs
        .iter()
        .flatten()
        .filter_map(|input| Some(input.version_uid.as_ref()?.value().to_owned()))
        .collect();
    read.dedup();
    (
        state.state.clone(),
        state.reason.as_ref().map(|r| r.as_str().to_owned()),
        read,
        result
            .exclusions
            .iter()
            .flatten()
            .map(|left| (left.reason.as_str().to_owned(), left.count))
            .collect(),
    )
}

/// What [`told`] gives for a value that is unknown because of `reason`.
fn only(reason: &str, count: i32) -> Told {
    (
        ValueState::Unknown,
        Some("only_unfinished".to_owned()),
        Vec::new(),
        vec![(reason.to_owned(), count)],
    )
}

#[tokio::test]
async fn a_finished_version_about_the_subject_is_read() {
    let evaluation = evaluated(vec![(OBJECT, vec![("532", Some(diagnoses()))])]).await;
    assert_eq!(
        (ValueState::Present, None, vec![uid(OBJECT, 1)], Vec::new()),
        told(&evaluation)
    );
    assert!(evaluation.inputs_present);
}

// NOTE: RM EHR IM, ENTRY.subject: a mother, a foetus and a donor are PARTY_RELATED or PARTY_IDENTIFIED.
#[tokio::test]
async fn an_entry_about_another_person_is_left_out_and_counted() {
    for subject in [
        related("10", "mother"),
        related("3", "foetus"),
        related("6", "donor"),
        json!({"_type": "PARTY_IDENTIFIED", "name": "An invented name"}),
    ] {
        let evaluation = evaluated(vec![(
            OBJECT,
            vec![("532", Some(about(diagnoses(), &subject)))],
        )])
        .await;
        assert_eq!(
            (
                ValueState::Present,
                None,
                Vec::new(),
                vec![("other_subject".to_owned(), 2)]
            ),
            told(&evaluation),
            "{subject}"
        );
        assert!(
            !evaluation.inputs_present,
            "a list with no row is no ground for an unattended act"
        );
    }
}

#[tokio::test]
async fn a_party_related_coded_self_is_the_subject() {
    let evaluation = evaluated(vec![(
        OBJECT,
        vec![("532", Some(about(diagnoses(), &related("0", "self"))))],
    )])
    .await;
    assert_eq!(
        (ValueState::Present, None, vec![uid(OBJECT, 1)], Vec::new()),
        told(&evaluation)
    );
}

#[tokio::test]
async fn the_mother_s_entry_beside_the_subject_s_own_leaves_the_own() {
    let mother = "9a1b4c3e-9d2f-4e61-8a7b-0c1d2e3f4a5b";
    let evaluation = evaluated(vec![
        (OBJECT, vec![("532", Some(diagnoses()))]),
        (
            mother,
            vec![("532", Some(about(diagnoses(), &related("10", "mother"))))],
        ),
    ])
    .await;
    assert_eq!(
        (
            ValueState::Present,
            None,
            vec![uid(OBJECT, 1)],
            vec![("other_subject".to_owned(), 2)]
        ),
        told(&evaluation)
    );
}

#[tokio::test]
async fn a_draft_alone_is_unknown_and_never_an_empty_list() {
    let evaluation = evaluated(vec![(OBJECT, vec![("553", Some(diagnoses()))])]).await;
    assert_eq!(only("unfinished", 2), told(&evaluation));
    assert!(!evaluation.inputs_present);
}

// NOTE: RM development, Common IM, Version Lifecycle: an incomplete version may lack mandatory attributes.
#[tokio::test]
async fn a_half_filled_draft_is_counted_and_stops_no_evaluation() {
    let draft = || ("553", Some(half_filled(diagnoses())));
    let alone = evaluated(vec![(OBJECT, vec![draft()])]).await;
    assert_eq!(only("unfinished", 2), told(&alone));
    let over = evaluated(vec![(OBJECT, vec![("532", Some(diagnoses())), draft()])]).await;
    assert_eq!(
        (
            ValueState::Present,
            None,
            vec![uid(OBJECT, 1)],
            vec![("unfinished".to_owned(), 2)]
        ),
        told(&over)
    );
}

#[tokio::test]
async fn a_version_in_no_named_state_alone_is_unknown() {
    let evaluation = evaluated(vec![(OBJECT, vec![("999", Some(diagnoses()))])]).await;
    assert_eq!(only("unfinished", 2), told(&evaluation));
}

#[tokio::test]
async fn an_abandoned_version_alone_is_unknown_and_never_an_empty_list() {
    let evaluation = evaluated(vec![(OBJECT, vec![("801", Some(diagnoses()))])]).await;
    assert_eq!(only("unfinished", 2), told(&evaluation));
    assert!(!evaluation.inputs_present);
}

// NOTE: CDS 3.0.0 draft master06, "The composition being edited": the form's content stands in place of every saved version of its composition, a saved draft and its count included.
#[tokio::test]
async fn the_composition_open_in_a_form_replaces_its_own_saved_draft() {
    let mut open = diagnoses();
    open["uid"] = json!({"_type": "OBJECT_VERSION_ID", "value": uid(OBJECT, 1)});
    let evaluation = edited(vec![(OBJECT, vec![("553", Some(diagnoses()))])], Some(open)).await;
    assert_eq!(
        (ValueState::Present, None, Vec::new(), Vec::new()),
        told(&evaluation)
    );
    assert_eq!(2, evaluation.result.inputs.iter().flatten().count());
}

#[tokio::test]
async fn an_inactive_version_alone_is_unknown() {
    let evaluation = evaluated(vec![(OBJECT, vec![("800", Some(diagnoses()))])]).await;
    assert_eq!(only("inactive", 2), told(&evaluation));
}

#[tokio::test]
async fn an_inactive_version_hides_the_finished_one_below_it() {
    let evaluation = evaluated(vec![(
        OBJECT,
        vec![("532", Some(diagnoses())), ("800", Some(diagnoses()))],
    )])
    .await;
    assert_eq!(only("inactive", 2), told(&evaluation));
}

#[tokio::test]
async fn a_draft_and_an_abandoned_one_over_a_finished_version_give_the_finished_one() {
    let evaluation = evaluated(vec![(
        OBJECT,
        vec![
            ("532", Some(diagnoses())),
            ("553", Some(diagnoses())),
            ("801", Some(diagnoses())),
        ],
    )])
    .await;
    assert_eq!(
        (
            ValueState::Present,
            None,
            vec![uid(OBJECT, 1)],
            vec![("unfinished".to_owned(), 4)]
        ),
        told(&evaluation)
    );
    assert!(!evaluation.inputs_present, "A-INPUTS holds the act");
}

// NOTE: CDS 3.0.0 draft master06, "The compiled query": every version is asked, so a draft that dropped the entry leaves the finished version to be read.
#[tokio::test]
async fn a_draft_that_dropped_the_entries_hides_no_finished_one() {
    let evaluation = evaluated(vec![(
        OBJECT,
        vec![
            ("532", Some(diagnoses())),
            ("553", Some(emptied(diagnoses()))),
        ],
    )])
    .await;
    assert_eq!(
        (ValueState::Present, None, vec![uid(OBJECT, 1)], Vec::new()),
        told(&evaluation)
    );
}

/// The entry was struck in a finished version, so an older one that still
/// holds it is not read, with a draft above it or none.
#[tokio::test]
async fn a_finished_version_without_the_entries_wins_over_an_older_one_with_them() {
    let struck = vec![
        ("532", Some(diagnoses())),
        ("532", Some(emptied(diagnoses()))),
    ];
    let mut edited = struck.clone();
    edited.push(("553", Some(emptied(diagnoses()))));
    for history in [struck, edited] {
        let evaluation = evaluated(vec![(OBJECT, history)]).await;
        assert_eq!(
            (ValueState::Present, None, Vec::new(), Vec::new()),
            told(&evaluation)
        );
    }
}

#[tokio::test]
async fn a_deletion_between_a_draft_and_a_finished_version_ends_the_search() {
    let evaluation = evaluated(vec![(
        OBJECT,
        vec![
            ("532", Some(diagnoses())),
            ("523", None),
            ("553", Some(diagnoses())),
        ],
    )])
    .await;
    assert_eq!(only("unfinished", 2), told(&evaluation));
}

#[tokio::test]
async fn a_deleted_composition_gives_no_row_and_no_count() {
    let evaluation = evaluated(vec![(
        OBJECT,
        vec![("532", Some(diagnoses())), ("523", None)],
    )])
    .await;
    assert_eq!(
        (ValueState::Present, None, Vec::new(), Vec::new()),
        told(&evaluation)
    );
}

#[test]
fn an_element_path_below_the_entry_s_subject_is_refused_at_load() {
    let module = crate::fixture::variant(|module| {
        module["data_requirements"][0]["elements"][0]["path"] = "/subject/relationship".into();
    });
    crate::fixture::assert_refused(
        &module,
        ferrotask_cds::refusal::LoadCode::DataPath,
        "/data_requirements/0/elements/0/path",
    );
}

/// The diagnoses' second versioned composition of the cases.
const OTHER: &str = "9a1b4c3e-9d2f-4e61-8a7b-0c1d2e3f4a5b";

/// The summary of the card about what `evaluation` left out, in `language`,
/// beside the module's own cards.
fn notice(evaluation: &Evaluation, language: &str) -> Option<String> {
    let given = evaluation.result.cards.is_some();
    let card = evaluation
        .left_out
        .card("Stroke risk".to_owned(), language, given)?;
    assert_eq!(Indicator::Info, card.indicator);
    assert_eq!("Stroke risk", card.source.label);
    assert_eq!(None, card.uuid, "feedback answers no such card");
    assert!(card.summary.chars().count() < 140, "{}", card.summary);
    Some(card.summary)
}

// NOTE: CDS Hooks 2.0.1, Card Attributes; what the card says is our own design (docs/architecture.md section 11.2).
#[tokio::test]
async fn an_evaluation_that_left_nothing_out_gives_no_card_about_it() {
    let evaluation = evaluated(vec![(OBJECT, vec![("532", Some(diagnoses()))])]).await;
    assert_eq!(None, notice(&evaluation, "en"));
    let deleted = evaluated(vec![(
        OBJECT,
        vec![("532", Some(diagnoses())), ("523", None)],
    )])
    .await;
    assert_eq!(None, notice(&deleted, "en"));
}

#[tokio::test]
async fn a_draft_alone_gives_a_card_that_no_advice_could_be_given_and_why() {
    let evaluation = evaluated(vec![(OBJECT, vec![("553", Some(diagnoses()))])]).await;
    assert_eq!(None, evaluation.result.cards, "no rule fired");
    assert_eq!(
        Some("No advice could be given: 1 unfinished document was not used".to_owned()),
        notice(&evaluation, "en")
    );
    assert_eq!(
        Some("Geen advies mogelijk: 1 onvoltooid document is niet gebruikt".to_owned()),
        notice(&evaluation, "nl")
    );
}

#[tokio::test]
async fn an_abandoned_version_alone_gives_a_card_that_no_advice_could_be_given() {
    let evaluation = evaluated(vec![(OBJECT, vec![("801", Some(diagnoses()))])]).await;
    assert_eq!(
        Some("No advice could be given: 1 unfinished document was not used".to_owned()),
        notice(&evaluation, "en")
    );
}

#[tokio::test]
async fn an_inactive_version_alone_gives_a_card_that_no_advice_could_be_given() {
    let evaluation = evaluated(vec![(OBJECT, vec![("800", Some(diagnoses()))])]).await;
    assert_eq!(
        Some("No advice could be given: 1 inactive document was not used".to_owned()),
        notice(&evaluation, "en")
    );
}

#[tokio::test]
async fn entries_about_somebody_else_are_counted_on_the_card_one_by_one() {
    let mother = about(diagnoses(), &related("10", "mother"));
    let evaluation = evaluated(vec![(OTHER, vec![("532", Some(mother))])]).await;
    assert_eq!(
        Some("2 entries about somebody else were not used".to_owned()),
        notice(&evaluation, "en")
    );
}

#[tokio::test]
async fn an_entry_about_somebody_else_beside_the_patient_s_own_gives_no_card() {
    let mother = about(diagnoses(), &related("10", "mother"));
    let evaluation = evaluated(vec![
        (OBJECT, vec![("532", Some(diagnoses()))]),
        (OTHER, vec![("532", Some(mother))]),
    ])
    .await;
    assert!(evaluation.result.cards.is_some(), "the module's own card");
    assert_eq!(None, notice(&evaluation, "en"));
}

/// The example with a required input of one value, the latest diagnosis.
fn of_one_value() -> std::sync::Arc<LoadedModule> {
    loaded(&crate::fixture::variant(|module| {
        let mut latest = module["data_requirements"][0].clone();
        latest["name"] = "latest_problem".into();
        latest["cardinality"] = "one".into();
        latest["reduction"] = "latest".into();
        module["data_requirements"]
            .as_array_mut()
            .expect("the requirements")
            .push(latest);
        module["inputs"]
            .as_array_mut()
            .expect("the inputs")
            .push(json!({
                "_type": "INPUT_DEFINITION",
                "name": "latest_diagnosis",
                "type": "DV_CODED_TEXT",
                "min": 1,
                "data_requirement": "latest_problem",
                "element": "diagnosis"
            }));
        for name in ["latest_problem", "latest_diagnosis"] {
            crate::fixture::add_term(module, name);
        }
    }))
}

#[tokio::test]
async fn an_entry_about_somebody_else_is_never_why_no_advice_could_be_given() {
    let mother = about(diagnoses(), &related("10", "mother"));
    let histories = vec![(OTHER, vec![("532", Some(mother))])];
    let evaluation = evaluated_by(&of_one_value(), histories, None).await;
    assert_eq!(
        Some(vec!["latest_diagnosis".to_owned()]),
        evaluation.result.unmet_requirements,
        "the patient has no value of their own"
    );
    assert_eq!(
        Some("2 entries about somebody else were not used".to_owned()),
        notice(&evaluation, "en")
    );
}

#[tokio::test]
async fn a_draft_beside_an_entry_about_somebody_else_is_why_no_advice_could_be_given() {
    let mother = about(diagnoses(), &related("10", "mother"));
    let histories = vec![
        (OBJECT, vec![("553", Some(diagnoses()))]),
        (OTHER, vec![("532", Some(mother))]),
    ];
    let evaluation = evaluated_by(&of_one_value(), histories, None).await;
    assert_eq!(
        Some(
            "No advice could be given: 1 unfinished document and 2 entries about somebody else \
             were not used"
                .to_owned()
        ),
        notice(&evaluation, "en")
    );
}

#[tokio::test]
async fn a_draft_over_a_finished_version_is_on_the_card_beside_the_module_s_own() {
    let evaluation = evaluated(vec![(
        OBJECT,
        vec![
            ("532", Some(diagnoses())),
            ("553", Some(diagnoses())),
            ("553", Some(diagnoses())),
        ],
    )])
    .await;
    assert!(evaluation.result.cards.is_some(), "the module's own card");
    assert_eq!(
        Some("1 unfinished document was not used".to_owned()),
        notice(&evaluation, "en"),
        "two drafts of one document are one document"
    );
}

#[tokio::test]
async fn one_card_names_every_kind_with_its_count() {
    let kinds = ["553", "801", "800"].map(|code| vec![(code, Some(diagnoses()))]);
    let mother = about(diagnoses(), &related("10", "mother"));
    let objects = [
        OBJECT,
        OTHER,
        "1c1b4c3e-9d2f-4e61-8a7b-0c1d2e3f4a5b",
        "2d1b4c3e-9d2f-4e61-8a7b-0c1d2e3f4a5b",
    ];
    let histories = objects
        .into_iter()
        .zip(kinds.into_iter().chain([vec![("532", Some(mother))]]))
        .collect();
    let evaluation = evaluated(histories).await;
    assert_eq!(
        Some(
            "No advice could be given: 2 unfinished documents, 1 inactive document and 2 entries \
             about somebody else were not used"
                .to_owned()
        ),
        notice(&evaluation, "en")
    );
}

#[test]
fn the_card_s_summary_stays_under_140_characters_with_every_kind() {
    for language in ["en", "nl", "nl-NL", "de"] {
        for given in [false, true] {
            let card = ferrotask_cds::left_out::LeftOut {
                unfinished: 99_999,
                inactive: 99_999,
                other_subject: 99_999,
                undecided: true,
            }
            .card("Stroke risk".to_owned(), language, given)
            .expect("a card");
            assert!(card.summary.chars().count() < 140, "{}", card.summary);
        }
    }
}
