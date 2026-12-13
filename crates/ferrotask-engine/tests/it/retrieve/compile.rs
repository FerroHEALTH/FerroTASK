// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The compiled query and the load-time refusals of CDS 3.0.0 draft
//! master06 "The compiled query" and "Classes", and of the PROC 2.0.0
//! draft's "Data requirements and change detection".

use ferrotask_engine::cdr::{EhrId, Parameter, Query};
use ferrotask_engine::retrieve::compile::{CompiledRequirement, Fault, Reader};
use ferrotask_engine::temporal::DurationFault;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_query::ast::{ClassExprOperand, ContainsExpr};
use openehr_rm::Generation;

use super::{compiled, requirement};

const EXAMPLE: &str =
    include_str!("../../../../../conformance/cds-cases/bases/cha2ds2_vasc.module.json");

fn refusal(json: &str, reader: Reader) -> (String, Fault) {
    let error = CompiledRequirement::compile(
        &requirement(json),
        reader,
        Generation::V1_2,
        &super::templates::deployed(),
        "/r",
    )
    .expect_err("the requirement is refused");
    (error.path().to_owned(), error.fault().clone())
}

fn refused(json: &str) -> (String, Fault) {
    refusal(json, Reader::Retrieve)
}

/// A requirement over problem diagnoses with `extra` members added.
fn with(extra: &str) -> String {
    format!(
        r#"{{"_type": "DATA_REQUIREMENT", "name": "readings",
            "archetype_id": "openEHR-EHR-OBSERVATION.ferrotask_reading.v1",
            "elements": [
              {{"_type": "ELEMENT_BINDING", "name": "systolic",
                "path": "/data[at0001]/events[at0002]/data[at0003]/items[at0004]/value",
                "rm_type": "DV_QUANTITY"}},
              {{"_type": "ELEMENT_BINDING", "name": "position",
                "path": "/data[at0001]/events[at0002]/data[at0003]/items[at0008]/value",
                "rm_type": "DV_CODED_TEXT"}}
            ]{extra}}}"#
    )
}

#[test]
fn the_draft_example_compiles_to_the_draft_query_shape() {
    let module: DecisionModule = serde_json::from_str(EXAMPLE).unwrap();
    let requirements = module.data_requirements.unwrap();
    let compiled = CompiledRequirement::compile_all(
        &requirements,
        Reader::Retrieve,
        Generation::V1_2,
        &super::templates::deployed(),
        "/data_requirements",
    )
    .unwrap();
    let [diagnoses] = compiled.as_slice() else {
        panic!("the example has one requirement");
    };
    assert_eq!(
        "SELECT c/uid/value, c/context/start_time, e \
         FROM EHR h[ehr_id/value=$ehr_id] CONTAINS COMPOSITION c \
         CONTAINS EVALUATION e[openEHR-EHR-EVALUATION.problem_diagnosis.v1] \
         ORDER BY c/uid/value",
        diagnoses.aql()
    );
}

#[test]
fn a_named_template_adds_the_where_clause_with_an_escaped_literal() {
    let compiled = compiled(&with(
        r#", "template_id": "ferrotask.o'clock.v1", "cardinality": "many""#,
    ));
    assert_eq!(
        "SELECT c/uid/value, c/context/start_time, e \
         FROM EHR h[ehr_id/value=$ehr_id] CONTAINS COMPOSITION c \
         CONTAINS OBSERVATION e[openEHR-EHR-OBSERVATION.ferrotask_reading.v1] \
         WHERE c/archetype_details/template_id/value = 'ferrotask.o\\'clock.v1' \
         ORDER BY c/uid/value",
        compiled.aql()
    );
}

#[test]
fn the_printed_query_reads_back_to_the_compiled_tree() {
    for json in [
        with(r#", "cardinality": "many""#),
        with(r#", "template_id": "ferrotask.readings.v1", "cardinality": "many""#),
    ] {
        let compiled = compiled(&json);
        let read = openehr_query::parser::parse_str(compiled.aql()).unwrap();
        assert_eq!(compiled.query(), &read, "{}", compiled.aql());
    }
}

// NOTE: CDS 3.0.0 draft master06, The time predicate: rows per event compare the event's time below CONTAINS EVENT v.
#[test]
fn a_window_or_a_currency_compiles_the_time_predicate_on_the_event_time() {
    let bounded = compiled(&with(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P90D"},
           "end_offset": {"_type": "Iso8601_duration", "value": "-P1D"}},
           "currency": {"_type": "Iso8601_duration", "value": "P30D"}, "order": [{"_type": "ORDER_KEY", "element": "systolic",
           "direction": "descending"}], "cardinality": "one", "reduction": "latest""#,
    ));
    assert_eq!(
        "SELECT c/uid/value, c/context/start_time, e \
         FROM EHR h[ehr_id/value=$ehr_id] \
         CONTAINS COMPOSITION c \
         CONTAINS OBSERVATION e[openEHR-EHR-OBSERVATION.ferrotask_reading.v1] \
         CONTAINS EVENT v[at0002] \
         WHERE v/time/value >= $anchor_from AND v/time/value < $anchor_before \
         ORDER BY c/uid/value",
        bounded.aql()
    );
    let read = openehr_query::parser::parse_str(bounded.aql()).unwrap();
    assert_eq!(bounded.query(), &read, "{}", bounded.aql());
    let currency = compiled(&with(
        r#", "currency": {"_type": "Iso8601_duration", "value": "PT6H"}, "cardinality": "many""#,
    ));
    assert!(
        currency
            .aql()
            .ends_with("WHERE v/time/value >= $anchor_from ORDER BY c/uid/value"),
        "a currency alone bounds below: {}",
        currency.aql()
    );
    let plain = compiled(&with(r#", "cardinality": "one""#));
    assert!(plain.time().is_none());
    assert!(!plain.aql().contains("WHERE"));
}

#[test]
fn the_request_fills_the_time_predicate_at_the_instant() {
    let compiled = compiled(&with(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-PT6H"},
           "end_offset": {"_type": "Iso8601_duration", "value": "-PT1H"}}, "cardinality": "many""#,
    ));
    let ehr = EhrId::new("7d44b88c-4199-4bad-97dc-d78268e01398");
    let now = super::amsterdam("2026-03-31T01:00:00+02:00");
    let request = compiled.request(&ARTEFACT, &ehr, &now).unwrap();
    let day = compiled.time().unwrap().day();
    assert_eq!(
        Some(&Parameter::Text(
            if day { "2026-03-28" } else { "2026" }.to_owned()
        )),
        request.parameters.get("anchor_from"),
        "six hours before 23:00 UTC on 30 March, less two days"
    );
    assert_eq!(
        Some(&Parameter::Text("2026-04-01".to_owned())),
        request.parameters.get("anchor_before"),
        "the upper bound in UTC, plus two days"
    );
}

#[test]
fn the_query_reads_the_latest_version_of_each_composition() {
    // NOTE: CDS draft master06 "The compiled query" and SPECQUERY-38: a COMPOSITION class
    // expression, with no VERSION operand, reads the latest version of each composition.
    fn operands(expr: &ContainsExpr, out: &mut Vec<ClassExprOperand>) {
        match expr {
            ContainsExpr::Contained { operand, contains } => {
                out.push(operand.clone());
                if let Some(constraint) = contains {
                    operands(&constraint.expr, out);
                }
            }
            ContainsExpr::And(a, b) | ContainsExpr::Or(a, b) => {
                operands(a, out);
                operands(b, out);
            }
        }
    }
    let compiled = compiled(&with(r#", "cardinality": "many""#));
    let mut found = Vec::new();
    operands(&compiled.query().from, &mut found);
    let classes: Vec<&str> = found
        .iter()
        .map(|operand| match operand {
            ClassExprOperand::Class { rm_type, .. } => rm_type.as_str(),
            ClassExprOperand::Version { .. } => "VERSION",
        })
        .collect();
    assert_eq!(vec!["EHR", "COMPOSITION", "OBSERVATION"], classes);
}

const ARTEFACT: [u8; 32] = [0xaa; 32];

#[test]
fn the_stored_query_holds_the_compiled_aql_under_a_name_of_the_artefact_and_path() {
    let compiled = compiled(&with(r#", "cardinality": "many""#));
    let stored = compiled.stored_query(&ARTEFACT);
    assert_eq!(compiled.aql(), stored.aql());
    assert_eq!(&Query::derived(&ARTEFACT, compiled.path()), stored.query());
    assert_eq!("1.0.0", stored.query().version());
    let name = stored.query().name();
    let hex = name.strip_prefix("eu.ferrotask::").unwrap();
    assert_eq!(64, hex.len());
    assert!(
        hex.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_ne!(
        stored.query(),
        compiled.stored_query(&[0xab; 32]).query(),
        "another artefact registers another name"
    );
    assert_ne!(
        stored.query(),
        &Query::derived(&ARTEFACT, "/data_requirements/1"),
        "another path registers another name"
    );
}

#[test]
fn the_request_bounds_the_read_to_one_ehr() {
    let compiled = compiled(&with(r#", "cardinality": "many""#));
    let ehr = EhrId::new("7d44b88c-4199-4bad-97dc-d78268e01398");
    let now = super::amsterdam("2026-03-31T10:00:00+02:00");
    let request = compiled.request(&ARTEFACT, &ehr, &now).unwrap();
    assert_eq!(compiled.stored_query(&ARTEFACT).query(), &request.query);
    assert_eq!(Some(ehr), request.ehr);
    assert_eq!(
        Some(&Parameter::Text(
            "7d44b88c-4199-4bad-97dc-d78268e01398".to_owned()
        )),
        request.parameters.get("ehr_id")
    );
    assert_eq!(1, request.parameters.len());
}

#[test]
fn the_readout_names_the_query_and_the_window_bounds_at_the_instant() {
    let compiled = compiled(&with(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P90D"}}, "cardinality": "many""#,
    ));
    let now = super::amsterdam("2026-03-31T10:00:00+02:00");
    let readout = compiled
        .readout(
            ModuleId {
                value: "org.example::bp.v1.0.0".to_owned(),
            },
            &now,
        )
        .unwrap();
    assert_eq!("readings", readout.requirement);
    assert_eq!(compiled.aql(), readout.query);
    assert_eq!(
        Some("2025-12-31T10:00:00+01:00"),
        readout
            .window_lower
            .as_deref()
            .map(|bound| bound.value.as_str())
    );
    assert_eq!(
        Some("2026-03-31T10:00:00+02:00"),
        readout
            .window_upper
            .as_deref()
            .map(|bound| bound.value.as_str())
    );
}

#[test]
fn an_unreadable_archetype_id_is_refused() {
    let json = with(r#", "cardinality": "many""#).replace(
        "openEHR-EHR-OBSERVATION.ferrotask_reading.v1",
        "blood pressure",
    );
    let (path, fault) = refused(&json);
    assert_eq!("/r/archetype_id", path);
    assert!(matches!(fault, Fault::ArchetypeId(_)), "{fault:?}");
}

#[test]
fn an_archetype_of_no_entry_class_is_refused() {
    for archetype in [
        "openEHR-EHR-COMPOSITION.encounter.v1",
        "openEHR-EHR-CLUSTER.device.v1",
    ] {
        let json = with(r#", "cardinality": "many""#)
            .replace("openEHR-EHR-OBSERVATION.ferrotask_reading.v1", archetype);
        let (path, fault) = refused(&json);
        assert_eq!("/r/archetype_id", path);
        assert!(
            matches!(fault, Fault::EntryClass(_)),
            "{archetype}: {fault:?}"
        );
    }
}

#[test]
fn a_repeated_element_name_is_refused() {
    let json = with(r#", "cardinality": "many""#).replace("\"position\"", "\"systolic\"");
    assert_eq!(
        (
            "/r/elements/1/name".to_owned(),
            Fault::ElementName("systolic".to_owned())
        ),
        refused(&json)
    );
}

#[test]
fn an_element_named_anchor_time_is_refused() {
    let json = with(r#", "cardinality": "many""#).replace("\"position\"", "\"anchor_time\"");
    assert_eq!(
        (
            "/r/elements/1/name".to_owned(),
            Fault::ElementName("anchor_time".to_owned())
        ),
        refused(&json)
    );
}

#[test]
fn a_path_outside_the_entry_path_rule_is_refused() {
    for path in [
        "data[at0001]/events",
        "/data[at0001]/Events",
        "/data[at0001",
        "/data[at0001 and name/value='x']",
        "/data[at0001]//value",
    ] {
        let json = with(r#", "cardinality": "many""#).replace(
            "/data[at0001]/events[at0002]/data[at0003]/items[at0004]/value",
            path,
        );
        assert_eq!(
            (
                "/r/elements/0/path".to_owned(),
                Fault::Path(path.to_owned())
            ),
            refused(&json),
            "{path}"
        );
    }
}

#[test]
fn an_rm_type_that_is_no_data_value_is_refused() {
    let json = with(r#", "cardinality": "many""#).replace("DV_CODED_TEXT", "ELEMENT");
    assert_eq!(
        (
            "/r/elements/1/rm_type".to_owned(),
            Fault::ElementType("ELEMENT".to_owned())
        ),
        refused(&json)
    );
}

#[test]
fn an_anchor_path_outside_the_entry_path_rule_is_refused() {
    let (path, fault) = refused(&with(
        r#", "window": {"_type": "TIME_WINDOW", "anchor_path": "time"}, "cardinality": "many""#,
    ));
    assert_eq!("/r/window/anchor_path", path);
    assert_eq!(Fault::Path("time".to_owned()), fault);
}

#[test]
fn a_window_that_can_be_empty_is_refused() {
    let (path, fault) = refused(&with(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P1M"}, "end_offset": {"_type": "Iso8601_duration", "value": "-P30D"}},
           "cardinality": "many""#,
    ));
    assert_eq!(("/r/window".to_owned(), Fault::WindowEmpty), (path, fault));
}

#[test]
fn a_window_that_is_never_empty_is_admitted() {
    compiled(&with(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P1M"}, "end_offset": {"_type": "Iso8601_duration", "value": "-P20D"}},
           "cardinality": "many""#,
    ));
}

#[test]
fn a_window_offset_with_a_fraction_outside_its_seconds_is_refused() {
    let (path, fault) = refused(&with(
        r#", "window": {"_type": "TIME_WINDOW", "end_offset": {"_type": "Iso8601_duration", "value": "-PT1.5H"}}, "cardinality": "many""#,
    ));
    assert_eq!("/r/window/end_offset", path);
    assert!(
        matches!(
            fault,
            Fault::Duration(
                DurationFault::FractionOutsideSeconds(_) | DurationFault::Unparseable(_)
            )
        ),
        "{fault:?}"
    );
}

#[test]
fn a_negative_currency_is_refused() {
    assert_eq!(
        ("/r/currency".to_owned(), Fault::CurrencyNegative),
        refused(&with(
            r#", "currency": {"_type": "Iso8601_duration", "value": "-P1D"}, "cardinality": "many""#
        ))
    );
}

#[test]
fn an_order_key_naming_no_element_is_refused() {
    let (path, fault) = refused(&with(
        r#", "order": [{"_type": "ORDER_KEY", "element": "diastolic", "direction": "ascending"}],
           "cardinality": "many""#,
    ));
    assert_eq!("/r/order/0/element", path);
    assert_eq!(Fault::OrderElement("diastolic".to_owned()), fault);
}

#[test]
fn an_order_key_of_an_unordered_type_is_refused() {
    let (path, fault) = refused(&with(
        r#", "order": [{"_type": "ORDER_KEY", "element": "position", "direction": "ascending"}],
           "cardinality": "many""#,
    ));
    assert_eq!("/r/order/0/element", path);
    assert_eq!(Fault::OrderType("position".to_owned()), fault);
}

#[test]
fn an_order_key_on_the_anchor_time_is_admitted() {
    compiled(&with(
        r#", "order": [{"_type": "ORDER_KEY", "element": "anchor_time", "direction": "ascending"}],
           "cardinality": "one", "reduction": "first""#,
    ));
}

#[test]
fn reduction_first_without_an_order_is_refused() {
    assert_eq!(
        ("/r/reduction".to_owned(), Fault::FirstNeedsOrder),
        refused(&with(r#", "cardinality": "one", "reduction": "first""#))
    );
}

#[test]
fn a_value_outside_its_enumeration_is_refused() {
    for (extra, path, value) in [
        (r#", "cardinality": "some""#, "/r/cardinality", "some"),
        (
            r#", "cardinality": "one", "reduction": "newest""#,
            "/r/reduction",
            "newest",
        ),
        (
            r#", "order": [{"_type": "ORDER_KEY", "element": "systolic", "direction": "up"}],
               "cardinality": "many""#,
            "/r/order/0/direction",
            "up",
        ),
    ] {
        assert_eq!(
            (path.to_owned(), Fault::Enumeration(value.to_owned())),
            refused(&with(extra))
        );
    }
}

#[test]
fn a_name_an_earlier_requirement_took_is_refused() {
    let first = requirement(&with(r#", "cardinality": "many""#));
    let error = CompiledRequirement::compile_all(
        &[first.clone(), first],
        Reader::Retrieve,
        Generation::V1_2,
        &super::templates::deployed(),
        "/data_requirements",
    )
    .unwrap_err();
    assert_eq!("/data_requirements/1/name", error.path());
    assert_eq!(
        &Fault::DuplicateRequirement("readings".to_owned()),
        error.fault()
    );
}

#[test]
fn a_watched_requirement_refuses_what_only_the_retrieve_reads() {
    for (extra, member) in [
        (
            r#", "selection": ["systolic.magnitude > 140"]"#,
            "selection",
        ),
        (
            r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P1D"}}"#,
            "window",
        ),
        (
            r#", "order": [{"_type": "ORDER_KEY", "element": "systolic", "direction": "ascending"}]"#,
            "order",
        ),
        (r#", "reduction": "latest""#, "reduction"),
    ] {
        let json = with(&format!("{extra}, \"cardinality\": \"many\""));
        assert_eq!(
            (format!("/r/{member}"), Fault::NotWatched(member)),
            refusal(&json, Reader::Watch),
            "{member}"
        );
        CompiledRequirement::compile(
            &requirement(&json),
            Reader::Retrieve,
            Generation::V1_2,
            &super::templates::deployed(),
            "/r",
        )
        .unwrap_or_else(|error| panic!("{member}: the retrieve admits it: {error}"));
    }
}

#[test]
fn a_watched_requirement_of_cardinality_one_is_refused() {
    assert_eq!(
        ("/r/cardinality".to_owned(), Fault::WatchCardinality),
        refusal(&with(r#", "cardinality": "one""#), Reader::Watch)
    );
}

#[test]
fn a_watched_requirement_keeps_its_currency() {
    let json = with(
        r#", "currency": {"_type": "Iso8601_duration", "value": "PT6H"}, "cardinality": "many""#,
    );
    let compiled = CompiledRequirement::compile(
        &requirement(&json),
        Reader::Watch,
        Generation::V1_2,
        &super::templates::deployed(),
        "/r",
    )
    .unwrap();
    assert!(compiled.currency().is_some());
    assert_eq!(Reader::Watch, compiled.reader());
}
