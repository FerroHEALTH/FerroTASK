// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The path checks against the deployment's operational templates (CDS
//! 3.0.0 draft, master06 "Candidates, rows and the anchor" and
//! `ELEMENT_BINDING`; master13 `L-DATA-PATH`).

use ferrotask_engine::retrieve::compile::{CompiledRequirement, Fault, Reader};
use ferrotask_engine::retrieve::templates::Templates;
use openehr_rm::Generation;

use super::requirement;
use super::templates::{DIAGNOSIS, NARROW, OTHER, PROCEDURE, READING, WIDE, deployed};

const EVENT: &str = "/data[at0001]/events[at0002]/data[at0003]";

/// A requirement over `archetype` with `elements` as `(name, path,
/// rm_type)` and `extra` members added.
fn over(archetype: &str, elements: &[(&str, &str, &str)], extra: &str) -> String {
    let elements: Vec<String> = elements
        .iter()
        .map(|(name, path, rm_type)| {
            format!(
                r#"{{"_type": "ELEMENT_BINDING", "name": "{name}", "path": "{path}", "rm_type": "{rm_type}"}}"#
            )
        })
        .collect();
    format!(
        r#"{{"_type": "DATA_REQUIREMENT", "name": "r", "archetype_id": "{archetype}",
            "elements": [{}], "cardinality": "many"{extra}}}"#,
        elements.join(", ")
    )
}

fn compile(json: &str, templates: &Templates) -> Result<CompiledRequirement, (String, Fault)> {
    CompiledRequirement::compile(
        &requirement(json),
        Reader::Retrieve,
        Generation::V1_2,
        templates,
        "/r",
    )
    .map_err(|error| (error.path().to_owned(), error.fault().clone()))
}

fn admitted(json: &str) -> CompiledRequirement {
    compile(json, &deployed()).unwrap_or_else(|refusal| panic!("refused: {refusal:?}"))
}

fn refused(json: &str) -> (String, Fault) {
    compile(json, &deployed()).expect_err("the requirement is refused")
}

fn template(id: &str) -> String {
    format!(r#", "template_id": "{id}""#)
}

fn reading(name: &str, item: &str, rm_type: &str) -> (String, String, String) {
    (
        name.to_owned(),
        format!("{EVENT}/items[{item}]/value"),
        rm_type.to_owned(),
    )
}

fn as_refs(elements: &[(String, String, String)]) -> Vec<(&str, &str, &str)> {
    elements
        .iter()
        .map(|(name, path, rm_type)| (name.as_str(), path.as_str(), rm_type.as_str()))
        .collect()
}

#[test]
fn a_path_to_one_node_of_each_event_gives_a_row_per_event() {
    let elements = [reading("result", "at0004", "DV_QUANTITY")];
    let compiled = admitted(&over(READING, &as_refs(&elements), ""));
    assert_eq!(Some("/data[at0001]/events[at0002]"), compiled.events());
}

#[test]
fn paths_outside_the_events_give_a_row_per_entry() {
    let compiled = admitted(&over(
        READING,
        &[(
            "method",
            "/protocol[at0010]/items[at0012]/value",
            "DV_CODED_TEXT",
        )],
        "",
    ));
    assert_eq!(None, compiled.events());
}

#[test]
fn a_path_that_names_no_node_is_refused() {
    let elements = [reading("result", "at0099", "DV_QUANTITY")];
    let path = elements[0].1.clone();
    assert_eq!(
        ("/r/elements/0/path".to_owned(), Fault::PathUnresolved(path)),
        refused(&over(READING, &as_refs(&elements), ""))
    );
}

#[test]
fn a_node_predicate_on_an_attribute_the_template_leaves_open_is_refused() {
    let path = "/ism_transition[at0001]/current_state";
    assert_eq!(
        (
            "/r/elements/0/path".to_owned(),
            Fault::PathUnresolved(path.to_owned())
        ),
        refused(&over(PROCEDURE, &[("state", path, "DV_CODED_TEXT")], ""))
    );
}

#[test]
fn a_path_to_a_repeating_node_is_refused() {
    let elements = [reading("note", "at0005", "DV_TEXT")];
    let path = elements[0].1.clone();
    assert_eq!(
        ("/r/elements/0/path".to_owned(), Fault::PathRepeats(path)),
        refused(&over(READING, &as_refs(&elements), ""))
    );
}

#[test]
fn a_path_with_no_node_predicate_on_a_container_is_refused() {
    let path = format!("{EVENT}/items/value");
    assert_eq!(
        (
            "/r/elements/0/path".to_owned(),
            Fault::PathRepeats(path.clone())
        ),
        refused(&over(READING, &[("any", &path, "DATA_VALUE")], ""))
    );
}

#[test]
fn a_template_that_narrows_the_node_to_one_admits_the_path() {
    let elements = [reading("note", "at0005", "DV_TEXT")];
    admitted(&over(READING, &as_refs(&elements), &template(NARROW)));
}

#[test]
fn with_no_template_every_deployed_template_holding_the_archetype_judges() {
    let elements = [reading("note", "at0005", "DV_TEXT")];
    let only_narrow = Templates::new(
        deployed()
            .iter()
            .filter(|template| template.template_id.value == NARROW)
            .cloned(),
    )
    .unwrap();
    compile(&over(READING, &as_refs(&elements), ""), &only_narrow).unwrap();
}

#[test]
fn an_rm_type_that_does_not_admit_the_constrained_type_is_refused() {
    let elements = [reading("result", "at0004", "DV_TEXT")];
    assert_eq!(
        (
            "/r/elements/0/rm_type".to_owned(),
            Fault::TypeMismatch {
                rm_type: "DV_TEXT".to_owned(),
                constrained: "DV_QUANTITY".to_owned()
            }
        ),
        refused(&over(READING, &as_refs(&elements), ""))
    );
}

#[test]
fn an_ancestor_of_the_constrained_type_is_admitted() {
    let elements = [reading("result", "at0004", "DV_AMOUNT")];
    admitted(&over(READING, &as_refs(&elements), ""));
}

#[test]
fn a_choice_of_types_needs_an_ancestor_of_every_one() {
    let narrow = [reading("measure", "at0006", "DV_QUANTITY")];
    let (path, fault) = refused(&over(READING, &as_refs(&narrow), ""));
    assert_eq!("/r/elements/0/rm_type", path);
    assert_eq!(
        Fault::TypeMismatch {
            rm_type: "DV_QUANTITY".to_owned(),
            constrained: "DV_COUNT".to_owned()
        },
        fault
    );
    let common = [reading("measure", "at0006", "DV_AMOUNT")];
    admitted(&over(READING, &as_refs(&common), ""));
}

#[test]
fn a_path_that_ends_at_no_data_value_is_refused() {
    let path = format!("{EVENT}/items[at0004]");
    let (pointer, fault) = refused(&over(READING, &[("element", &path, "DATA_VALUE")], ""));
    assert_eq!("/r/elements/0/rm_type", pointer);
    assert_eq!(
        Fault::TypeMismatch {
            rm_type: "DATA_VALUE".to_owned(),
            constrained: "ELEMENT".to_owned()
        },
        fault
    );
}

#[test]
fn an_internal_reference_is_followed() {
    let path = "/data[at0001]/events[at0007]/data/items[at0004]/value";
    let compiled = admitted(&over(READING, &[("point", path, "DV_QUANTITY")], ""));
    assert_eq!(Some("/data[at0001]/events[at0007]"), compiled.events());
}

#[test]
fn paths_through_two_events_nodes_are_refused() {
    let elements = [
        (
            "any",
            "/data[at0001]/events[at0002]/data[at0003]/items[at0004]/value",
            "DV_QUANTITY",
        ),
        (
            "point",
            "/data[at0001]/events[at0007]/data/items[at0004]/value",
            "DV_QUANTITY",
        ),
    ];
    assert_eq!(
        (
            "/r/elements/1/path".to_owned(),
            Fault::EventsNodes(elements[1].1.to_owned())
        ),
        refused(&over(READING, &elements, ""))
    );
}

#[test]
fn an_events_path_beside_an_entry_path_is_refused() {
    let elements = [
        (
            "method",
            "/protocol[at0010]/items[at0012]/value",
            "DV_CODED_TEXT",
        ),
        (
            "any",
            "/data[at0001]/events[at0002]/data[at0003]/items[at0004]/value",
            "DV_QUANTITY",
        ),
    ];
    assert_eq!(
        (
            "/r/elements/0/path".to_owned(),
            Fault::EventsNodes(elements[0].1.to_owned())
        ),
        refused(&over(READING, &elements, ""))
    );
}

#[test]
fn an_events_path_that_names_no_events_node_is_refused() {
    let path = "/data[at0001]/events/data[at0003]/items[at0004]/value";
    assert_eq!(
        (
            "/r/elements/0/path".to_owned(),
            Fault::EventsNodes(path.to_owned())
        ),
        refused(&over(READING, &[("any", path, "DV_QUANTITY")], ""))
    );
}

#[test]
fn an_anchor_path_to_a_date_is_admitted() {
    admitted(&over(
        READING,
        &[(
            "method",
            "/protocol[at0010]/items[at0012]/value",
            "DV_CODED_TEXT",
        )],
        r#", "window": {"_type": "TIME_WINDOW", "anchor_path": "/protocol[at0010]/items[at0011]/value",
            "start_offset": {"_type": "Iso8601_duration", "value": "-P1Y"}}"#,
    ));
}

#[test]
fn an_anchor_path_to_another_type_is_refused() {
    assert_eq!(
        (
            "/r/window/anchor_path".to_owned(),
            Fault::AnchorType("DV_CODED_TEXT".to_owned())
        ),
        refused(&over(
            READING,
            &[(
                "method",
                "/protocol[at0010]/items[at0012]/value",
                "DV_CODED_TEXT"
            )],
            r#", "window": {"_type": "TIME_WINDOW", "anchor_path": "/protocol[at0010]/items[at0012]/value"}"#,
        ))
    );
}

#[test]
fn an_anchor_path_is_a_bound_path_of_a_row_per_event() {
    let elements = [reading("result", "at0004", "DV_QUANTITY")];
    let anchor = format!("{EVENT}/items[at0009]/value");
    let compiled = admitted(&over(
        READING,
        &as_refs(&elements),
        &format!(r#", "window": {{"_type": "TIME_WINDOW", "anchor_path": "{anchor}"}}"#),
    ));
    assert_eq!(Some("/data[at0001]/events[at0002]"), compiled.events());
}

#[test]
fn an_attribute_the_template_leaves_open_reads_its_rm_type() {
    admitted(&over(
        PROCEDURE,
        &[(
            "note",
            "/description[at0001]/items[at0002]/value",
            "DV_TEXT",
        )],
        r#", "window": {"_type": "TIME_WINDOW", "anchor_path": "/time"}"#,
    ));
}

#[test]
fn an_open_attribute_is_judged_by_its_declared_rm_type() {
    admitted(&over(
        PROCEDURE,
        &[("state", "/ism_transition/current_state", "DV_TEXT")],
        "",
    ));
    let (pointer, fault) = refused(&over(
        PROCEDURE,
        &[("state", "/ism_transition/current_state", "DV_QUANTITY")],
        "",
    ));
    assert_eq!("/r/elements/0/rm_type", pointer);
    assert_eq!(
        Fault::TypeMismatch {
            rm_type: "DV_QUANTITY".to_owned(),
            constrained: "DV_CODED_TEXT".to_owned()
        },
        fault
    );
}

#[test]
fn a_template_that_is_not_deployed_is_refused() {
    let elements = [reading("result", "at0004", "DV_QUANTITY")];
    assert_eq!(
        (
            "/r/template_id".to_owned(),
            Fault::TemplateUnknown("ferrotask.absent.v1".to_owned())
        ),
        refused(&over(
            READING,
            &as_refs(&elements),
            &template("ferrotask.absent.v1")
        ))
    );
}

#[test]
fn a_template_that_holds_no_root_of_the_archetype_is_refused() {
    let elements = [reading("result", "at0004", "DV_QUANTITY")];
    assert_eq!(
        (
            "/r/archetype_id".to_owned(),
            Fault::ArchetypeUnknown(READING.to_owned())
        ),
        refused(&over(READING, &as_refs(&elements), &template(OTHER)))
    );
}

#[test]
fn an_archetype_no_deployed_template_holds_is_refused() {
    let archetype = "openEHR-EHR-EVALUATION.ferrotask_absent.v1";
    assert_eq!(
        (
            "/r/archetype_id".to_owned(),
            Fault::ArchetypeUnknown(archetype.to_owned())
        ),
        refused(&over(
            archetype,
            &[("x", "/data[at0001]/items[at0002]/value", "DV_TEXT")],
            ""
        ))
    );
}

#[test]
fn the_draft_example_requirement_resolves_in_the_wide_template() {
    admitted(&over(
        DIAGNOSIS,
        &[(
            "diagnosis",
            "/data[at0001]/items[at0002]/value",
            "DV_CODED_TEXT",
        )],
        &template(WIDE),
    ));
}

#[test]
fn a_composition_path_resolves_from_the_template_root() {
    use ferrotask_engine::retrieve::compile::definition::composition_types;
    let templates = deployed();
    let wide = templates.get(WIDE).expect("deployed");
    let path = format!("/content[{DIAGNOSIS}]/data[at0001]/items[at0002]/value");
    let types = composition_types(wide, &path, Generation::V1_2, "/target").expect("resolves");
    assert_eq!(types.into_iter().collect::<Vec<_>>(), ["DV_CODED_TEXT"]);
    let missing = format!("/content[{DIAGNOSIS}]/data[at0001]/items[at0009]/value");
    let error =
        composition_types(wide, &missing, Generation::V1_2, "/target").expect_err("refused");
    assert_eq!(error.path(), "/target/path");
    assert!(matches!(error.fault(), Fault::PathUnresolved(_)));
    let error =
        composition_types(wide, "content", Generation::V1_2, "/target").expect_err("refused");
    assert!(matches!(error.fault(), Fault::Path(_)));
}
