// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An external variable read through its populating call (PROC 2.0.0
//! draft, the `EXTERNAL_VARIABLE`, `QUERY_CALL` and `SYSTEM_CALL`
//! classes): the stored query run for the EHR the value is read against,
//! the system call made through its port, the output kept as a
//! `CONTEXT_VALUE` with its `CONTEXT_EVENT`, and a refused or failed call
//! setting nothing.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use std::collections::BTreeMap;

use ferrotask_engine::cdr::{Column, EhrId, Parameter, Query, Rows};
use ferrotask_engine::history::{Attribution, Header};
use ferrotask_engine::populate::{PopulateError, Populated, Read, populate};
use ferrotask_testkit::cdr::{Call, FixtureCdr, FixtureError};
use ferrotask_testkit::systems::{FixtureSystemError, FixtureSystems};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::value::RawValue;
use serde_json::{Value, json};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const EXECUTION: &str = "6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10";
const QUERY: &str = "org.example::latest_bp";

fn query() -> Query {
    Query::new(QUERY, "1.0.0")
}

/// An external variable `name` of `type_name` populated by `call`, giving
/// its output `output`.
fn variable(name: &str, type_name: &str, call: &Value, output: &str) -> ExternalVariable {
    serde_json::from_value(json!({
        "_type": "EXTERNAL_VARIABLE",
        "name": name,
        "type": type_name,
        "patient_derived": true,
        "populating_call": call,
        "output": output,
        "refresh": "on_use"
    }))
    .unwrap()
}

fn query_call() -> Value {
    json!({
        "_type": "QUERY_CALL",
        "query_name": QUERY,
        "query_version": "1.0.0",
        "input_map": [{"_type": "PARAMETER_MAPPING", "parameter": "unit",
            "expression": {"_type": "CONTEXT_EXPRESSION", "type": "String", "expression": "'mm[Hg]'"}}]
    })
}

fn system_call() -> Value {
    json!({
        "_type": "SYSTEM_CALL",
        "service": {"_type": "DV_URI", "value": "lab"},
        "operation": "latest_potassium",
        "input_map": [{"_type": "PARAMETER_MAPPING", "parameter": "unit",
            "expression": {"_type": "CONTEXT_EXPRESSION", "type": "String", "expression": "'mmol/l'"}}]
    })
}

fn rows(column: &str, cells: &[&str]) -> Rows {
    Rows {
        columns: vec![Column {
            name: column.to_owned(),
            path: None,
        }],
        rows: cells
            .iter()
            .map(|cell| vec![RawValue::from_string((*cell).to_owned()).unwrap()])
            .collect(),
    }
}

fn cdr(cells: &[&str]) -> FixtureCdr {
    FixtureCdr::default().with_rows(&query(), Some(&EhrId::new(EHR)), rows("systolic", cells))
}

fn header() -> Header {
    let now: jiff::ZonedDateTime = "2027-01-04T09:30:00+01:00[Europe/Amsterdam]"
        .parse()
        .unwrap();
    Header::new(&now, Attribution::system())
}

fn inputs(unit: &str) -> BTreeMap<String, Box<RawValue>> {
    BTreeMap::from([(
        "unit".to_owned(),
        RawValue::from_string(format!("{unit:?}")).unwrap(),
    )])
}

/// Reads `variable` through `cdr` and `systems` with `inputs`, as its
/// first read or after `previous`.
async fn read(
    variable: &ExternalVariable,
    inputs: &BTreeMap<String, Box<RawValue>>,
    previous: Option<&ContextValue>,
    cdr: &FixtureCdr,
    systems: &FixtureSystems,
) -> Result<Populated, PopulateError<FixtureError, FixtureSystemError>> {
    let execution = HierObjectId::new(EXECUTION).unwrap();
    let ehr = EhrId::new(EHR);
    let header = header();
    populate(
        &Read {
            variable,
            work_plan_execution: &execution,
            scope: None,
            ehr: &ehr,
            inputs,
            previous,
            header: &header,
        },
        cdr,
        systems,
    )
    .await
}

/// The state the value's `RECORD_EVENT` sets, once it names the value's
/// record and holds no value and no entry.
fn kind(populated: &Populated) -> String {
    match populated.event.event() {
        ExecutionEvent::RecordEvent(event) => {
            let change = event.change.as_deref().unwrap();
            assert_eq!(Some(&populated.value.uid), event.target.as_ref());
            assert_eq!(populated.value.variable, change["variable"]);
            assert_eq!(None, change.get("value"), "never the value");
            assert!(
                event
                    .cleared
                    .as_ref()
                    .is_some_and(|cleared| cleared.iter().any(|name| name == "source")),
                "the call names no entry: {:?}",
                event.cleared
            );
            change["state"].as_str().unwrap().to_owned()
        }
        other => panic!("a RECORD_EVENT, not {other:?}"),
    }
}

// NOTE: PROC 2.0.0 draft, QUERY_CALL: the engine binds ehr_id to the EHR the value is read
// against and the other parameters from input_map; the outputs are the result's columns.
#[tokio::test]
async fn a_query_call_runs_its_stored_query_for_the_ehr_and_keeps_the_output() {
    let cdr = cdr(&[r#"{"_type":"DV_QUANTITY","magnitude":142.0,"units":"mm[Hg]"}"#]);
    let pressure = variable("pressure", "DV_QUANTITY", &query_call(), "systolic");
    let populated = read(
        &pressure,
        &inputs("mm[Hg]"),
        None,
        &cdr,
        &FixtureSystems::default(),
    )
    .await
    .unwrap();
    assert_eq!(ValueState::Present, populated.value.state);
    assert_eq!(
        Some(&json!({"_type": "DV_QUANTITY", "magnitude": 142.0, "units": "mm[Hg]"})),
        populated.value.value.as_deref()
    );
    assert_eq!("2027-01-04T09:30:00+01:00", populated.value.as_of.value);
    assert_eq!(EXECUTION, populated.value.work_plan_execution.value());
    assert_eq!("present", kind(&populated));
    let calls = cdr.calls();
    let [Call::Query(request)] = calls.as_slice() else {
        panic!("one query, not {calls:?}");
    };
    assert_eq!(&query(), &request.query, "the stored query at its version");
    assert_eq!(Some(EhrId::new(EHR)), request.ehr);
    assert_eq!(
        BTreeMap::from([
            ("ehr_id".to_owned(), Parameter::Text(EHR.to_owned())),
            ("unit".to_owned(), Parameter::Text("mm[Hg]".to_owned())),
        ]),
        request.parameters
    );
}

#[tokio::test]
async fn a_later_read_is_recorded_as_refreshed() {
    let cdr = cdr(&["120"]);
    let pressure = variable("pressure", "Integer", &query_call(), "systolic");
    let first = read(
        &pressure,
        &inputs("mm[Hg]"),
        None,
        &cdr,
        &FixtureSystems::default(),
    )
    .await
    .unwrap();
    let again = read(
        &pressure,
        &inputs("mm[Hg]"),
        Some(&first.value),
        &cdr,
        &FixtureSystems::default(),
    )
    .await
    .unwrap();
    assert_eq!("present", kind(&again));
    assert_eq!(Some(&json!(120)), again.value.value.as_deref());
}

// NOTE: CDS 3.0.0 draft master06 "The retrieve" step 8: one value is absent with no row and
// unknown with more than one; a list is every row in order, empty when there is none.
#[tokio::test]
async fn the_rows_give_one_value_or_a_list_by_the_variables_type() {
    let systems = FixtureSystems::default();
    let none = cdr(&[]);
    let one = variable("pressure", "Integer", &query_call(), "systolic");
    let list = variable("pressures", "List<Integer>", &query_call(), "systolic");
    let absent = read(&one, &inputs("mm[Hg]"), None, &none, &systems)
        .await
        .unwrap();
    assert_eq!(
        (ValueState::Absent, None),
        (absent.value.state, absent.value.value)
    );
    let empty = read(&list, &inputs("mm[Hg]"), None, &none, &systems)
        .await
        .unwrap();
    assert_eq!(
        (ValueState::Present, Some(&json!([]))),
        (empty.value.state.clone(), empty.value.value.as_deref())
    );
    let two = cdr(&["120", "null", "135"]);
    let many = read(&list, &inputs("mm[Hg]"), None, &two, &systems)
        .await
        .unwrap();
    assert_eq!(Some(&json!([120, 135])), many.value.value.as_deref());
    let ambiguous = read(&one, &inputs("mm[Hg]"), None, &two, &systems)
        .await
        .unwrap();
    assert_eq!(
        (ValueState::Unknown, None),
        (ambiguous.value.state.clone(), ambiguous.value.value.clone())
    );
    assert_eq!("unknown", kind(&ambiguous));
    let null = cdr(&["null"]);
    let not_recorded = read(&one, &inputs("mm[Hg]"), None, &null, &systems)
        .await
        .unwrap();
    assert_eq!(ValueState::Absent, not_recorded.value.state);
}

#[tokio::test]
async fn a_system_call_populates_its_variable_through_the_port() {
    let systems =
        FixtureSystems::default().with_answer("lab", "latest_potassium", &[("value", "4.2")]);
    let potassium = variable("potassium", "Real", &system_call(), "value");
    let populated = read(
        &potassium,
        &inputs("mmol/l"),
        None,
        &FixtureCdr::default(),
        &systems,
    )
    .await
    .unwrap();
    assert_eq!(ValueState::Present, populated.value.state);
    assert_eq!(Some(&json!(4.2)), populated.value.value.as_deref());
    assert_eq!("present", kind(&populated));
    let [request] = systems.requests().try_into().unwrap();
    assert_eq!(
        ("lab", "latest_potassium"),
        (request.system.as_str(), request.operation.as_str())
    );
    assert_eq!(
        vec![("unit", "\"mmol/l\"")],
        request
            .inputs
            .iter()
            .map(|(name, value)| (name.as_str(), value.get()))
            .collect::<Vec<_>>(),
        "the inputs under the signature's names, and no EHR"
    );
    let missing = variable("potassium", "Real", &system_call(), "other");
    let absent = read(
        &missing,
        &inputs("mmol/l"),
        None,
        &FixtureCdr::default(),
        &systems,
    )
    .await
    .unwrap();
    assert_eq!(
        ValueState::Absent,
        absent.value.state,
        "an output not returned"
    );
}

#[tokio::test]
async fn a_refused_or_failed_call_sets_no_value_and_names_its_cause() {
    let pressure = variable("pressure", "Integer", &query_call(), "systolic");
    let refused = read(
        &pressure,
        &inputs("mm[Hg]"),
        None,
        &cdr(&["120"]).failing(),
        &FixtureSystems::default(),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(refused, PopulateError::Query(FixtureError::Refused)),
        "{refused:?}"
    );
    let potassium = variable("potassium", "Real", &system_call(), "value");
    let failed = read(
        &potassium,
        &inputs("mmol/l"),
        None,
        &FixtureCdr::default(),
        &FixtureSystems::default().failing(),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(failed, PopulateError::System(FixtureSystemError::Refused)),
        "{failed:?}"
    );
    assert!(
        std::error::Error::source(&failed).is_some(),
        "the upstream failure is the source"
    );
    let unnamed = variable("pressure", "Integer", &query_call(), "diastolic");
    assert!(matches!(
        read(
            &unnamed,
            &inputs("mm[Hg]"),
            None,
            &cdr(&["120"]),
            &FixtureSystems::default()
        )
        .await
        .unwrap_err(),
        PopulateError::NoColumn { output } if output == "diastolic"
    ));
}

#[tokio::test]
async fn an_input_that_is_no_aql_parameter_or_binds_the_ehr_is_refused() {
    let pressure = variable("pressure", "Integer", &query_call(), "systolic");
    let systems = FixtureSystems::default();
    let object = BTreeMap::from([(
        "unit".to_owned(),
        RawValue::from_string(r#"{"_type":"DV_TEXT","value":"mm[Hg]"}"#.to_owned()).unwrap(),
    )]);
    assert!(matches!(
        read(&pressure, &object, None, &cdr(&["120"]), &systems)
            .await
            .unwrap_err(),
        PopulateError::Parameter { parameter } if parameter == "unit"
    ));
    let bound = BTreeMap::from([(
        "ehr_id".to_owned(),
        RawValue::from_string(format!("{EHR:?}")).unwrap(),
    )]);
    assert!(matches!(
        read(&pressure, &bound, None, &cdr(&["120"]), &systems)
            .await
            .unwrap_err(),
        PopulateError::EhrBound
    ));
}

#[tokio::test]
async fn a_decision_call_is_left_to_the_decision_service() {
    let decided = variable(
        "score",
        "Integer",
        &json!({
            "_type": "DECISION_CALL","module": {"_type": "MODULE_ID", "value": "org.example::sepsis_screen.v1.2.0"}
        }),
        "score",
    );
    assert!(matches!(
        read(
            &decided,
            &BTreeMap::new(),
            None,
            &FixtureCdr::default(),
            &FixtureSystems::default()
        )
        .await
        .unwrap_err(),
        PopulateError::DecisionCall
    ));
}

// NOTE: no specification governs this: our own design; a stored query with no order to page by is never read in part.
#[tokio::test]
async fn a_query_call_that_fills_a_whole_page_is_refused_and_never_read_in_part() {
    let cells: Vec<String> = (0..ferrotask_engine::cdr::PAGE_ROWS)
        .map(|n| n.to_string())
        .collect();
    let cells: Vec<&str> = cells.iter().map(String::as_str).collect();
    let cdr = cdr(&cells);
    let pressures = variable("pressures", "List<Integer>", &query_call(), "systolic");
    let refused = read(
        &pressures,
        &inputs("mm[Hg]"),
        None,
        &cdr,
        &FixtureSystems::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(refused, PopulateError::TooManyRows), "{refused:?}");
    let asked = cdr.calls();
    let [Call::Query(request)] = asked.as_slice() else {
        panic!("one query");
    };
    assert_eq!(Some(ferrotask_engine::cdr::PAGE_ROWS), request.fetch);
}
