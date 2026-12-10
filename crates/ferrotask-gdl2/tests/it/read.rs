// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The GDL2 JSON reader (`docs/architecture.md` section 4.3): the published
//! form read onto the `openehr-cds` model, and every member the patched model
//! does not define refused with its JSON pointer.

use ferrotask_gdl2::read::read_guideline;
use openehr_cds::v2_0::expression::statement::Statement;

/// A small guideline in the published form, each adopted member included.
const GUIDELINE: &str = r#"{
  "id": "BMI_example.v1",
  "gdl_version": "2.1",
  "concept": "gt0001",
  "language": { "original_language": "ISO_639-1::en" },
  "description": {
    "original_author": { "name": "Example Author", "organisation": "Example" },
    "lifecycle_state": "Author draft",
    "other_details": { "references": "1. An example reference." },
    "details": {
      "en": { "id": "en", "purpose": "To calculate a BMI.", "keywords": ["BMI"], "use": "Example use.", "misuse": "", "copyright": "Example" }
    }
  },
  "definition": {
    "data_bindings": {
      "gt0002": {
        "id": "gt0002",
        "model_id": "openEHR-EHR-OBSERVATION.body_weight.v2",
        "template_id": "openEHR-EHR-OBSERVATION.body_weight.v2",
        "type": "INPUT",
        "elements": {
          "gt0003": { "id": "gt0003", "path": "/data[at0002]/events[at0003]/data[at0001]/items[at0004]", "data_type": "DV_QUANTITY", "units": ["kg"] }
        },
        "predicates": ["max(/data/events/time)"]
      },
      "gt0004": {
        "id": "gt0004",
        "model_id": "openEHR-EHR-OBSERVATION.body_mass_index.v2",
        "type": "OUTPUT",
        "elements": {
          "gt0005": { "id": "gt0005", "path": "/data[at0001]/events[at0002]/data[at0003]/items[at0004]" }
        }
      }
    },
    "pre_conditions": ["$gt0003|Weight| != null"],
    "rules": {
      "gt0006": {
        "id": "gt0006",
        "priority": 1,
        "description": "Calculates the BMI.",
        "when": ["$gt0003.magnitude > 0"],
        "then": ["$gt0005|BMI|.magnitude = $gt0003.magnitude / 3.0", "$gt0005.unit = 'kg/m2'", "use_template($gt0007)"]
      }
    },
    "templates": {
      "gt0007": { "id": "gt0007", "model_id": "generic_model", "object": { "summary": "{$gt0005}" } }
    }
  },
  "ontology": {
    "term_definitions": {
      "en": {
        "id": "en",
        "terms": {
          "gt0001": { "id": "gt0001", "text": "BMI example" },
          "gt0003": { "id": "gt0003", "text": "Weight", "description": "*" }
        }
      }
    },
    "term_bindings": {
      "LOINC": { "id": "LOINC", "bindings": { "gt0003": { "id": "gt0003", "codes": ["LOINC::29463-7"], "termText": "Weight", "uri": "" } } }
    }
  },
  "uuid": "",
  "date": "2020-01-01",
  "tags": ["example"],
  "keywords": ["BMI"],
  "translatedKeywords": [{ "language": "sv", "values": ["BMI"] }],
  "translatedDescriptions": [{ "language": "sv", "value": "Ett exempel." }]
}"#;

fn with(from: &str, to: &str) -> String {
    assert!(
        GUIDELINE.contains(from),
        "the fixture should contain {from:?}"
    );
    GUIDELINE.replacen(from, to, 1)
}

#[expect(
    clippy::expect_used,
    reason = "a test helper: the panic is the failing assertion"
)]
fn refusal(json: &str) -> (String, String) {
    let e = read_guideline(json).expect_err("the document should be refused");
    (e.pointer().to_owned(), format!("{:?}", e.kind()))
}

#[test]
fn a_published_guideline_reads_onto_the_model() {
    let g = read_guideline(GUIDELINE).expect("the fixture should read");
    assert_eq!(g.id, "BMI_example.v1");
    assert_eq!(g.language.original_language.code_string, "en");
    assert_eq!(
        g.ontology.term_definitions["en"].terms["gt0003"].text,
        "Weight"
    );
    let rule = &g.definition.rules.as_ref().expect("rules")["gt0006"];
    assert_eq!(rule.description.as_deref(), Some("Calculates the BMI."));
    let then = rule.then.as_ref().expect("then");
    assert!(matches!(then[2], Statement::UseTemplate(_)));
    let binding = &g.definition.data_bindings.as_ref().expect("bindings")["gt0002"];
    assert_eq!(binding.predicates.as_ref().map(Vec::len), Some(1));
    let element = &binding.elements.as_ref().expect("elements")["gt0003"];
    assert_eq!(element.data_type.as_deref(), Some("DV_QUANTITY"));
}

// FerroTASK #135: the six 2.1 members read in every gdl_version.
#[test]
fn the_six_members_of_2_1_read_in_any_version() {
    for version in ["0.1", "2.0", "2.1"] {
        let json = with(
            "\"gdl_version\": \"2.1\"",
            &format!("\"gdl_version\": \"{version}\""),
        );
        let g = read_guideline(&json).unwrap_or_else(|e| panic!("{version}: {e}"));
        assert_eq!(g.uuid.as_deref(), Some(""));
        assert_eq!(g.date.as_deref(), Some("2020-01-01"));
        assert_eq!(g.tags.as_deref(), Some(&["example".to_owned()][..]));
        assert_eq!(g.keywords.as_deref(), Some(&["BMI".to_owned()][..]));
        assert_eq!(g.translated_keywords.as_ref().map(Vec::len), Some(1));
        assert_eq!(g.translated_descriptions.as_ref().map(Vec::len), Some(1));
    }
}

// FerroTASK #335: the template object is kept as the JSON text it is written as.
#[test]
fn a_template_object_is_kept_as_its_json_text() {
    let g = read_guideline(GUIDELINE).expect("the fixture should read");
    let template = &g.definition.templates.as_ref().expect("templates")["gt0007"];
    assert_eq!(template.object, r#"{ "summary": "{$gt0005}" }"#);
    let (pointer, kind) = refusal(&with(
        r#""object": { "summary": "{$gt0005}" }"#,
        r#""object": "text""#,
    ));
    assert_eq!(pointer, "/definition/templates/gt0007/object");
    assert_eq!(kind, "NotAnObject");
}

#[test]
fn an_unknown_member_is_refused_with_its_pointer() {
    let (pointer, kind) = refusal(&with(
        "\"concept\": \"gt0001\",",
        "\"concept\": \"gt0001\", \"extra\": 1,",
    ));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        ("/extra", "UnknownMember")
    );
}

// FerroTASK #230: ontology is the one name; terminology is unknown.
#[test]
fn a_top_level_terminology_is_refused() {
    let (pointer, kind) = refusal(&with(
        "\"ontology\": {",
        "\"terminology\": {}, \"ontology\": {",
    ));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        ("/terminology", "UnknownMember")
    );
}

// FerroTASK #108 and #124: elements is the one name; bindings is unknown.
#[test]
fn a_data_binding_with_bindings_is_refused() {
    let (pointer, kind) = refusal(&with(
        "\"type\": \"OUTPUT\",",
        "\"type\": \"OUTPUT\", \"bindings\": {},",
    ));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        ("/definition/data_bindings/gt0004/bindings", "UnknownMember")
    );
}

// The decision on #52: the engine fixture member test_cases is not GDL2.
#[test]
fn test_cases_is_refused() {
    let (pointer, kind) = refusal(&with(
        "\"uuid\": \"\",",
        "\"uuid\": \"\", \"test_cases\": [],",
    ));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        ("/test_cases", "UnknownMember")
    );
}

// FerroTASK #331: termId and terminology are not members of a term binding.
#[test]
fn term_id_and_terminology_are_refused() {
    let (pointer, kind) = refusal(&with(
        "\"termText\": \"Weight\",",
        "\"termText\": \"Weight\", \"termId\": \"gt0003\",",
    ));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        (
            "/ontology/term_bindings/LOINC/bindings/gt0003/termId",
            "UnknownMember"
        )
    );
}

// FerroTASK #329: a description nested in language is unknown there.
#[test]
fn a_description_nested_in_language_is_refused() {
    let (pointer, kind) = refusal(&with(
        "\"original_language\": \"ISO_639-1::en\" }",
        "\"original_language\": \"ISO_639-1::en\", \"description\": {} }",
    ));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        ("/language/description", "UnknownMember")
    );
}

// FerroTASK #327 and #328: a term needs text and a data binding its type.
#[test]
fn a_missing_required_member_is_refused() {
    let (pointer, kind) = refusal(&with(
        "{ \"id\": \"gt0001\", \"text\": \"BMI example\" }",
        "{ \"id\": \"gt0001\" }",
    ));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        (
            "/ontology/term_definitions/en/terms/gt0001/text",
            "MissingMember"
        )
    );
    let (pointer, kind) = refusal(&with("\"type\": \"OUTPUT\",", ""));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        ("/definition/data_bindings/gt0004/type", "MissingMember")
    );
}

// FerroTASK #330 and #323: an id must equal the key that holds it.
#[test]
fn an_id_unequal_to_its_key_is_refused() {
    let (pointer, kind) = refusal(&with(
        "{ \"id\": \"gt0005\", \"path\"",
        "{ \"id\": \"height\", \"path\"",
    ));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        (
            "/definition/data_bindings/gt0004/elements/gt0005/id",
            "IdUnequalToKey"
        )
    );
}

#[test]
fn a_repeated_member_is_refused() {
    let (pointer, kind) = refusal(&with(
        "\"concept\": \"gt0001\",",
        "\"concept\": \"gt0001\", \"concept\": \"gt0001\",",
    ));
    assert_eq!(pointer, "");
    assert!(kind.starts_with("NotJson"), "{kind}");
}

#[test]
fn an_expression_the_grammar_refuses_is_refused_with_its_pointer() {
    let (pointer, kind) = refusal(&with(
        "\"$gt0003.magnitude > 0\"",
        "\"$gt0003.magnitude >\"",
    ));
    assert_eq!(pointer, "/definition/rules/gt0006/when/0");
    assert!(kind.starts_with("Expression"), "{kind}");
}

#[test]
fn a_member_of_the_wrong_json_type_is_refused() {
    let (pointer, kind) = refusal(&with("\"priority\": 1,", "\"priority\": \"1\","));
    assert_eq!(
        (pointer.as_str(), kind.as_str()),
        ("/definition/rules/gt0006/priority", "NotAnInteger")
    );
}
