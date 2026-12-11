// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Synthetic OPT 1.4 documents for the path checks, written as XML and read
//! with `openehr-its`, so every case reads a template as a CDR serves it.
//!
//! The archetypes are invented for these tests: an observation of readings
//! with two events, an action and a diagnosis evaluation.

use ferrotask_engine::retrieve::templates::Templates;

/// The archetype of the readings.
pub(super) const READING: &str = "openEHR-EHR-OBSERVATION.ferrotask_reading.v1";
/// The archetype of the action.
pub(super) const PROCEDURE: &str = "openEHR-EHR-ACTION.ferrotask_procedure.v1";
/// The archetype of the draft example's requirement.
pub(super) const DIAGNOSIS: &str = "openEHR-EHR-EVALUATION.problem_diagnosis.v1";
/// The template that holds every archetype.
pub(super) const WIDE: &str = "ferrotask.readings.v1";
/// The template that narrows the repeating note to one.
pub(super) const NARROW: &str = "ferrotask.one_note.v1";
/// The template that holds no reading.
pub(super) const OTHER: &str = "ferrotask.procedures.v1";
/// The template whose id the AQL literal escapes.
pub(super) const QUOTED: &str = "ferrotask.o'clock.v1";

fn interval(tag: &str, lower: u32, upper: Option<u32>) -> String {
    let upper = upper.map_or_else(
        || "<upper_unbounded>true</upper_unbounded>".to_owned(),
        |upper| {
            format!(
                "<upper_included>true</upper_included><upper_unbounded>false</upper_unbounded><upper>{upper}</upper>"
            )
        },
    );
    format!(
        "<{tag}><lower_included>true</lower_included><lower_unbounded>false</lower_unbounded>{upper}<lower>{lower}</lower></{tag}>"
    )
}

fn object(
    kind: &str,
    rm_type: &str,
    node_id: &str,
    upper: Option<u32>,
    attributes: &str,
) -> String {
    format!(
        r#"<children xsi:type="{kind}"><rm_type_name>{rm_type}</rm_type_name>{}<node_id>{node_id}</node_id>{attributes}</children>"#,
        interval("occurrences", 0, upper)
    )
}

fn complex(rm_type: &str, node_id: &str, upper: Option<u32>, attributes: &str) -> String {
    object("C_COMPLEX_OBJECT", rm_type, node_id, upper, attributes)
}

fn value(rm_type: &str) -> String {
    complex(rm_type, "", Some(1), "")
}

fn single(name: &str, children: &str) -> String {
    format!(
        r#"<attributes xsi:type="C_SINGLE_ATTRIBUTE"><rm_attribute_name>{name}</rm_attribute_name>{}{children}</attributes>"#,
        interval("existence", 0, Some(1))
    )
}

fn multiple(name: &str, children: &str) -> String {
    format!(
        r#"<attributes xsi:type="C_MULTIPLE_ATTRIBUTE"><rm_attribute_name>{name}</rm_attribute_name>{}{children}<cardinality><is_ordered>false</is_ordered><is_unique>false</is_unique>{}</cardinality></attributes>"#,
        interval("existence", 0, Some(1)),
        interval("interval", 0, None)
    )
}

fn element(node_id: &str, upper: Option<u32>, values: &str) -> String {
    complex("ELEMENT", node_id, upper, &single("value", values))
}

fn root(rm_type: &str, archetype_id: &str, attributes: &str) -> String {
    format!(
        r#"<children xsi:type="C_ARCHETYPE_ROOT"><rm_type_name>{rm_type}</rm_type_name>{}<node_id>at0000</node_id>{attributes}<archetype_id><value>{archetype_id}</value></archetype_id></children>"#,
        interval("occurrences", 0, None)
    )
}

/// The readings: an any event and a point event, whose data is an internal
/// reference to the any event's tree, and a protocol.
fn reading(note_upper: Option<u32>) -> String {
    let items = multiple(
        "items",
        &[
            element("at0004", Some(1), &value("DV_QUANTITY")),
            element("at0005", note_upper, &value("DV_TEXT")),
            element(
                "at0006",
                Some(1),
                &(value("DV_QUANTITY") + &value("DV_COUNT")),
            ),
            element("at0008", Some(1), &value("DV_CODED_TEXT")),
            element("at0009", Some(1), &value("DV_DATE_TIME")),
        ]
        .concat(),
    );
    let tree = complex("ITEM_TREE", "at0003", Some(1), &items);
    let any = complex("EVENT", "at0002", None, &single("data", &tree));
    let point_data = format!(
        r#"<children xsi:type="ARCHETYPE_INTERNAL_REF"><rm_type_name>ITEM_TREE</rm_type_name>{}<node_id></node_id><target_path>/data[at0001]/events[at0002]/data[at0003]</target_path></children>"#,
        interval("occurrences", 0, Some(1))
    );
    let point = complex(
        "POINT_EVENT",
        "at0007",
        Some(1),
        &single("data", &point_data),
    );
    let history = complex(
        "HISTORY",
        "at0001",
        Some(1),
        &multiple("events", &(any + &point)),
    );
    let protocol_items = multiple(
        "items",
        &[
            element("at0011", Some(1), &value("DV_DATE")),
            element("at0012", Some(1), &value("DV_CODED_TEXT")),
        ]
        .concat(),
    );
    let protocol = complex("ITEM_TREE", "at0010", Some(1), &protocol_items);
    root(
        "OBSERVATION",
        READING,
        &(single("data", &history) + &single("protocol", &protocol)),
    )
}

fn procedure() -> String {
    let items = multiple("items", &element("at0002", Some(1), &value("DV_TEXT")));
    root(
        "ACTION",
        PROCEDURE,
        &single(
            "description",
            &complex("ITEM_TREE", "at0001", Some(1), &items),
        ),
    )
}

fn diagnosis() -> String {
    let items = multiple(
        "items",
        &element("at0002", Some(1), &value("DV_CODED_TEXT")),
    );
    root(
        "EVALUATION",
        DIAGNOSIS,
        &single("data", &complex("ITEM_TREE", "at0001", Some(1), &items)),
    )
}

fn template(id: &str, content: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<template xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns="http://schemas.openehr.org/v1"><language><terminology_id><value>ISO_639-1</value></terminology_id><code_string>en</code_string></language><template_id><value>{id}</value></template_id><concept>{id}</concept><definition><rm_type_name>COMPOSITION</rm_type_name>{}<node_id>at0000</node_id>{}<archetype_id><value>openEHR-EHR-COMPOSITION.ferrotask_report.v1</value></archetype_id></definition></template>"#,
        interval("occurrences", 1, Some(1)),
        multiple("content", content)
    )
}

/// The deployment's three templates.
pub(super) fn deployed() -> Templates {
    let documents = [
        template(WIDE, &(reading(None) + &procedure() + &diagnosis())),
        template(NARROW, &reading(Some(1))),
        template(OTHER, &procedure()),
        template(QUOTED, &reading(Some(1))),
    ];
    Templates::new(
        documents
            .iter()
            .map(|xml| openehr_its::opt14::from_xml(xml).unwrap()),
    )
    .unwrap()
}

#[test]
fn the_synthetic_templates_read_as_opt_1_4() {
    let templates = deployed();
    let ids: Vec<&str> = templates
        .iter()
        .map(|template| template.template_id.value.as_str())
        .collect();
    assert_eq!(vec![QUOTED, NARROW, OTHER, WIDE], ids);
}

#[test]
fn a_template_id_two_documents_state_is_refused() {
    let xml = template(OTHER, &procedure());
    let read = || openehr_its::opt14::from_xml(&xml).unwrap();
    let error = Templates::new([read(), read()]).unwrap_err();
    assert_eq!(OTHER, error.0);
}

#[test]
fn a_template_names_every_archetype_it_roots() {
    let templates = deployed();
    let ids = |template: &str| {
        ferrotask_engine::retrieve::templates::archetype_ids(templates.get(template).unwrap())
    };
    let report = "openEHR-EHR-COMPOSITION.ferrotask_report.v1";
    assert_eq!(
        [report, READING, PROCEDURE, DIAGNOSIS]
            .map(str::to_owned)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        ids(WIDE)
    );
    assert_eq!(
        [report, PROCEDURE]
            .map(str::to_owned)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        ids(OTHER)
    );
}
