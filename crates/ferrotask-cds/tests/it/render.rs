// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The draft example's card rendered as a CDS Hooks 2.0.1 card (CDS 3.0.0
//! draft master09, "Card rendering to CDS Hooks"; master07, "Placeholders in
//! card texts").

use ferrotask_cds::render::{cards, language};
use ferrotask_cds_hooks::response::Indicator;
use uuid::Uuid;

use crate::evaluation::{engine, evaluate_case_rendering, loaded};
use crate::fixture::{example, variant};

#[tokio::test]
async fn the_example_card_renders_by_the_drafts_table() {
    let module = loaded(&example());
    let evaluation = evaluate_case_rendering(&module, 0).await;
    let rendered = cards(&module, &evaluation.result, &evaluation.placeholders, "en").unwrap();
    assert_eq!(1, rendered.len());
    let card = &rendered[0];
    assert_eq!(
        Some(Uuid::new_v5(&engine().uid, b"anticoagulation_card")),
        card.uuid
    );
    assert_eq!(
        "Stroke risk is raised: consider oral anticoagulation",
        card.summary
    );
    assert_eq!(
        Some(
            r"The CHA2DS2\-VASc score is 4\. Weigh the bleeding risk before starting anticoagulation\."
        ),
        card.detail.as_deref()
    );
    assert_eq!(Indicator::Warning, card.indicator);
    assert_eq!("Example Clinical Content Team", card.source.label);
    let reasons: Vec<(&str, &str, Option<&str>)> = card
        .override_reasons
        .iter()
        .map(|coding| {
            (
                coding.system.as_str(),
                coding.code.as_str(),
                coding.display.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        vec![
            ("snomed", "282186006", Some("Bleeding risk")),
            (
                "snomed",
                "105480006",
                Some("Refusal of treatment by patient")
            ),
        ],
        reasons
    );
    assert_eq!(0, card.suggestions.len());
    assert_eq!(None, card.selection_behavior);
}

#[tokio::test]
async fn an_absent_placeholder_renders_the_not_available_term() {
    let module = loaded(&example());
    let mut evaluation = evaluate_case_rendering(&module, 0).await;
    evaluation
        .placeholders
        .insert("cha2ds2_vasc".to_owned(), None);
    let rendered = cards(&module, &evaluation.result, &evaluation.placeholders, "en").unwrap();
    assert!(
        rendered[0]
            .detail
            .as_deref()
            .unwrap()
            .starts_with(r"The CHA2DS2\-VASc score is not available\."),
        "{:?}",
        rendered[0].detail
    );
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn a_suggestion_has_its_own_version_5_uuid_and_no_actions() {
    let module = loaded(&variant(|module| {
        module["cards"][0]["suggestions"] = serde_json::json!([{
            "_type": "SUGGESTION_DEFINITION", "name": "start_anticoagulation",
            "label": "anticoagulation", "recommended": true
        }]);
        module["cards"][0]["selection_behavior"] = "at_most_one".into();
    }));
    let evaluation = evaluate_case_rendering(&module, 0).await;
    let rendered = cards(&module, &evaluation.result, &evaluation.placeholders, "en").unwrap();
    let suggestion = &rendered[0].suggestions[0];
    assert_eq!(
        Uuid::new_v5(&engine().uid, b"start_anticoagulation"),
        suggestion.uuid
    );
    assert_eq!("Anticoagulation advice", suggestion.label);
    assert!(suggestion.is_recommended);
    let json = serde_json::to_string(&rendered[0]).unwrap();
    assert!(!json.contains("actions"), "{json}");
    assert!(
        json.contains(r#""selectionBehavior":"at-most-one""#),
        "{json}"
    );
}

#[test]
fn the_rendering_language_falls_back_to_the_original_language() {
    let module = loaded(&example());
    assert_eq!("en", language(&module, ["nl", "en"]));
    assert_eq!("en", language(&module, ["nl"]));
    assert_eq!("en", language(&module, []));
}

// NOTE: CDS 3.0.0 draft master02, Auto-applied actions: a module never declares a system
// action, so a card that carries one is refused at load (docs/architecture.md section 11.2).
#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_card_that_would_need_system_actions_is_refused_at_load() {
    crate::fixture::assert_refused(
        &variant(|module| {
            module["cards"][0]["system_actions"] =
                serde_json::json!([{"type": "create", "description": "auto"}]);
        }),
        ferrotask_cds::refusal::LoadCode::JsonMember,
        "/cards/0/system_actions",
    );
}

#[tokio::test]
async fn the_placeholders_of_an_emitted_card_hold_their_display_forms() {
    let module = loaded(&example());
    let evaluation = evaluate_case_rendering(&module, 0).await;
    assert_eq!(
        Some(&Some("4".to_owned())),
        evaluation.placeholders.get("cha2ds2_vasc")
    );
}
