// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A watched variable read again (PROC 2.0.0 draft, "Data requirements and
//! change detection"): a pending re-read reads the variable through its
//! populating call and records its `RECORD_EVENT`, a watch whose newest
//! entry passes its `currency` makes it due again, and a re-read that fails
//! keeps its pending row for the next pass and stores nothing.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::cdr::{Column, EhrId, Query, Rows, VersionUid};
use ferrotask_engine::change::watch::{WatchSpec, specs};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_store::execution;
use ferrotask_store::history;
use ferrotask_store::reread::{RereadError, Rereading, reread};
use ferrotask_store::scope;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::watch::{self, Due, NewWatch, Watched};
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::seed::{self, NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE, TEMPLATE_ID};
use ferrotask_testkit::systems::FixtureSystems;
use jiff::{Timestamp, ZonedDateTime};
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_rm::Generation;
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::records::{self, EHR, plan_of, recording};
use crate::support::{admitted, application_store};

const EXECUTION: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0e11);

/// The version of the one note the CDR holds.
const NOTE_VERSION: &str = "8e7f6a5b-1c2d-4e3f-9a8b-7c6d5e4f3a2b::ferrotask::1";
/// The version of the note about the mother.
const MOTHER_VERSION: &str = "5b6c7d8e-9f0a-4b1c-8d2e-3f4a5b6c7d8e::ferroehr.test::1";

/// The context of the watched variable `notes`: every note's text, read by
/// a stored query and watched on the notes with a currency of a day.
fn context() -> Vec<ContextVariable> {
    serde_json::from_str(&format!(
        r#"[{{"_type": "EXTERNAL_VARIABLE", "name": "notes", "type": "List<DV_TEXT>",
            "patient_derived": true, "output": "note", "refresh": "on_change",
            "populating_call": {{"_type": "QUERY_CALL", "query_name": "org.example::notes",
              "query_version": "1.0.0"}},
            "data_requirements": [{{"_type": "DATA_REQUIREMENT", "name": "notes",
              "archetype_id": "{NOTE_ARCHETYPE}", "template_id": "{TEMPLATE_ID}",
              "elements": [{{"_type": "ELEMENT_BINDING", "name": "text",
                "path": "{NOTE_TEXT_PATH}", "rm_type": "DV_TEXT"}}],
              "cardinality": "many",
              "currency": {{"_type": "Iso8601_duration", "value": "P1D"}}}}]}}]"#
    ))
    .unwrap()
}

fn variable() -> ExternalVariable {
    match context().remove(0) {
        ContextVariable::ExternalVariable(variable) => *variable,
        other => panic!("an external variable, not {other:?}"),
    }
}

fn spec() -> WatchSpec {
    let templates = Templates::new([openehr_its::opt14::from_xml(TEMPLATE).unwrap()]).unwrap();
    specs(&context(), Generation::V1_2, &templates, "/context")
        .unwrap()
        .remove(0)
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn cell(json: &str) -> Box<RawValue> {
    RawValue::from_string(json.to_owned()).unwrap()
}

/// The CDR the variable is read from: its stored query gives `texts`, and
/// the requirement's compiled query the version of one note of the
/// patient's own, started at `started`.
fn cdr(texts: &[&str], started: &str) -> FixtureCdr {
    let ehr = EhrId::new(EHR);
    noted(texts, &[NOTE_VERSION]).with_composition(
        ehr,
        VersionUid::new(NOTE_VERSION),
        serde_json::from_value(started_note(started)).unwrap(),
    )
}

/// A note started at `started`.
fn started_note(started: &str) -> serde_json::Value {
    let mut note: serde_json::Value = serde_json::from_str(&seed::note(1)).unwrap();
    note["context"]["start_time"]["value"] = started.into();
    note
}

/// `cdr` holding a note about the patient's mother, started at `started`.
fn with_the_mothers(cdr: FixtureCdr, started: &str) -> FixtureCdr {
    let mut note = started_note(started);
    note["content"][0]["subject"] = serde_json::json!({
        "_type": "PARTY_RELATED",
        "relationship": {"_type": "DV_CODED_TEXT", "value": "mother", "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
            "code_string": "10"
        }}
    });
    cdr.with_composition(
        EhrId::new(EHR),
        VersionUid::new(MOTHER_VERSION),
        serde_json::from_value(note).unwrap(),
    )
}

/// A CDR whose stored query of the variable gives `texts` and whose
/// compiled query names `versions`, which it does not hold yet.
fn noted(texts: &[&str], versions: &[&str]) -> FixtureCdr {
    let ehr = EhrId::new(EHR);
    let spec = spec();
    let compiled = spec.requirements()[0]
        .request(
            &ehr,
            &"2026-03-31T10:00:00+00:00[UTC]"
                .parse::<ZonedDateTime>()
                .unwrap(),
        )
        .unwrap()
        .query;
    FixtureCdr::default()
        .with_rows(
            &Query::new("org.example::notes", "1.0.0"),
            Some(&ehr),
            Rows {
                columns: vec![Column {
                    name: "note".to_owned(),
                    path: None,
                }],
                rows: texts
                    .iter()
                    .map(|text| vec![cell(&format!(r#"{{"_type":"DV_TEXT","value":"{text}"}}"#))])
                    .collect(),
            },
        )
        .with_rows(
            &compiled,
            Some(&ehr),
            Rows {
                columns: vec![Column {
                    name: "#0".to_owned(),
                    path: None,
                }],
                rows: versions
                    .iter()
                    .map(|version| vec![cell(&format!(r#""{version}""#))])
                    .collect(),
            },
        )
}

fn at(instant: &str) -> ZonedDateTime {
    instant
        .parse::<Timestamp>()
        .unwrap()
        .in_tz("Europe/Amsterdam")
        .unwrap()
}

/// Seeds [`EXECUTION`] and a watch on its notes in its task plan's scope,
/// and returns the subject's key and the watch.
async fn watched(store: &Store) -> (SubjectKey, Watched) {
    let kek = Kek::new("kek-1", &[0x4b; 32]).unwrap();
    let key = subject::key_for(store.pool(), EHR, &lookup(), &kek)
        .await
        .unwrap();
    records::seed(store, EXECUTION, Some(&key), "underway").await;
    let mut tx = store.pool().begin().await.unwrap();
    let live = scope::live_of(&mut tx, EXECUTION, plan_of(EXECUTION))
        .await
        .unwrap()
        .expect("the task plan's live scope");
    let scope = live.id;
    let id = watch::arm(
        &mut tx,
        &NewWatch {
            execution_id: EXECUTION,
            scope,
            key_id: key.key_id(),
            archetype_id: NOTE_ARCHETYPE,
            template_id: Some(TEMPLATE_ID),
            variable: "notes",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (
        key,
        Watched {
            id,
            execution_id: EXECUTION,
            scope,
            variable: "notes".to_owned(),
        },
    )
}

async fn note(store: &Store, watched: &Watched, contribution: &str) {
    let mut tx = store.pool().begin().await.unwrap();
    assert!(
        watch::note(&mut tx, watched, contribution, None)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
}

async fn due(store: &Store, now: &ZonedDateTime) -> Vec<Due> {
    let mut conn = store.pool().acquire().await.unwrap();
    watch::due(&mut conn, EXECUTION, now.timestamp())
        .await
        .unwrap()
}

async fn context_events(store: &Store) -> usize {
    history::rows(store.pool(), EXECUTION)
        .await
        .unwrap()
        .into_iter()
        .filter(|row| row.key_id.is_none())
        .filter_map(|row| history::decode(&row.event_kind, &row.body).unwrap())
        .filter(|event| {
            ferrotask_engine::history::read::change(event)
                .and_then(|change| change.get("_type"))
                .is_some_and(|class| class == "CONTEXT_VALUE")
        })
        .count()
}

async fn notes(store: &Store, key: &SubjectKey) -> Option<serde_json::Value> {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::values(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find(|value| value.variable == "notes")
        .and_then(|value| value.value.map(|value| *value))
}

async fn stale_at(store: &Store, watched: &Watched) -> Option<String> {
    sqlx::query_scalar("SELECT to_char(stale_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') FROM watch WHERE watch_id = $1")
        .bind(watched.id.0)
        .fetch_one(store.pool())
        .await
        .unwrap()
}

/// Reads the one due variable again at `now` through `cdr`.
async fn run(
    store: &Store,
    key: &SubjectKey,
    due: &Due,
    cdr: &FixtureCdr,
    now: &ZonedDateTime,
) -> Result<
    ferrotask_store::populate::Stored,
    RereadError<
        ferrotask_testkit::cdr::FixtureError,
        ferrotask_testkit::systems::FixtureSystemError,
    >,
> {
    let (variable, spec) = (variable(), spec());
    reread(
        store.pool(),
        cdr,
        &FixtureSystems::default(),
        &Rereading {
            execution_id: EXECUTION,
            due,
            variable: &variable,
            spec: &spec,
            now,
        },
        recording(Some(key)),
    )
    .await
}

// NOTE: PROC 2.0.0 draft, "Data requirements and change detection": a matching change reads
// the variable again through its populating call and records a RECORD_EVENT.
#[tokio::test]
async fn a_pending_re_read_reads_the_variable_and_settles() {
    if !admitted("a_pending_re_read_reads_the_variable_and_settles") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let (key, watched) = watched(&store).await;
    let now = at("2027-01-04T12:00:00Z");
    assert!(due(&store, &now).await.is_empty(), "nothing to read yet");

    note(&store, &watched, "contribution-1").await;
    let [pending] = due(&store, &now).await.try_into().unwrap();
    assert_eq!(
        ("notes", 1, false),
        (
            pending.variable.as_str(),
            pending.rereads.len(),
            pending.stale
        )
    );

    let stored = run(
        &store,
        &key,
        &pending,
        &cdr(&["first", "second"], "2027-01-04T10:00:00Z"),
        &now,
    )
    .await
    .unwrap();
    assert_eq!(ValueState::Present, stored.value.state);
    assert_eq!(
        Some(serde_json::json!([
            {"_type": "DV_TEXT", "value": "first"},
            {"_type": "DV_TEXT", "value": "second"}
        ])),
        notes(&store, &key).await
    );
    assert_eq!(1, context_events(&store).await);
    assert!(due(&store, &now).await.is_empty(), "the re-read is settled");
    assert_eq!(
        Some("2027-01-05T10:00:00Z".to_owned()),
        stale_at(&store, &watched).await,
        "the newest note passes its currency a day after it started"
    );
}

// NOTE: PROC 2.0.0 draft, "Data requirements and change detection": the currency of a watch follows the CDS draft's rule on whose entry counts.
#[tokio::test]
async fn an_entry_about_the_mother_alone_sets_no_currency_of_a_plan() {
    if !admitted("an_entry_about_the_mother_alone_sets_no_currency_of_a_plan") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let (key, watched) = watched(&store).await;
    let now = at("2027-01-04T12:00:00Z");
    note(&store, &watched, "contribution-1").await;
    let [pending] = due(&store, &now).await.try_into().unwrap();
    let cdr = with_the_mothers(noted(&[], &[MOTHER_VERSION]), "2027-01-04T10:00:00Z");
    run(&store, &key, &pending, &cdr, &now).await.unwrap();
    assert_eq!(None, stale_at(&store, &watched).await);
}

#[tokio::test]
async fn a_newer_entry_about_the_mother_leaves_the_currency_to_the_patient_s_own() {
    if !admitted("a_newer_entry_about_the_mother_leaves_the_currency_to_the_patient_s_own") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let (key, watched) = watched(&store).await;
    let now = at("2027-01-04T12:00:00Z");
    note(&store, &watched, "contribution-1").await;
    let [pending] = due(&store, &now).await.try_into().unwrap();
    let own = noted(&["first"], &[NOTE_VERSION, MOTHER_VERSION]).with_composition(
        EhrId::new(EHR),
        VersionUid::new(NOTE_VERSION),
        serde_json::from_value(started_note("2027-01-04T10:00:00Z")).unwrap(),
    );
    let cdr = with_the_mothers(own, "2027-01-04T11:00:00Z");
    run(&store, &key, &pending, &cdr, &now).await.unwrap();
    assert_eq!(
        Some("2027-01-05T10:00:00Z".to_owned()),
        stale_at(&store, &watched).await
    );
}

// NOTE: PROC 2.0.0 draft, "Data requirements and change detection": with currency the engine
// re-reads the variable when the newest matching entry it read becomes stale.
#[tokio::test]
async fn a_variable_whose_newest_entry_turns_stale_is_read_again_once() {
    if !admitted("a_variable_whose_newest_entry_turns_stale_is_read_again_once") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let (key, watched) = watched(&store).await;
    let now = at("2027-01-04T12:00:00Z");
    let fresh = cdr(&["first"], "2027-01-04T10:00:00Z");
    note(&store, &watched, "contribution-1").await;
    let [pending] = due(&store, &now).await.try_into().unwrap();
    run(&store, &key, &pending, &fresh, &now).await.unwrap();

    let before = at("2027-01-05T09:59:00Z");
    assert!(due(&store, &before).await.is_empty(), "still current");
    let later = at("2027-01-05T10:01:00Z");
    let [stale] = due(&store, &later).await.try_into().unwrap();
    assert_eq!((true, 0), (stale.stale, stale.rereads.len()));
    run(&store, &key, &stale, &fresh, &later).await.unwrap();
    assert_eq!(2, context_events(&store).await, "read again");
    assert_eq!(
        None,
        stale_at(&store, &watched).await,
        "the newest entry is already stale, so no later instant makes it due"
    );
    assert!(
        due(&store, &at("2027-01-09T00:00:00Z")).await.is_empty(),
        "nothing is due until a change"
    );
}

#[tokio::test]
async fn a_failed_re_read_keeps_its_pending_row_and_stores_nothing() {
    if !admitted("a_failed_re_read_keeps_its_pending_row_and_stores_nothing") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let (key, watched) = watched(&store).await;
    let now = at("2027-01-04T12:00:00Z");
    note(&store, &watched, "contribution-1").await;
    let [pending] = due(&store, &now).await.try_into().unwrap();
    let refused = run(
        &store,
        &key,
        &pending,
        &cdr(&["first"], "2027-01-04T10:00:00Z").failing(),
        &now,
    )
    .await
    .unwrap_err();
    assert!(matches!(refused, RereadError::Populate(_)), "{refused:?}");
    assert_eq!(None, notes(&store, &key).await, "never stored as absent");
    assert_eq!(0, context_events(&store).await);
    let [retried] = due(&store, &now).await.try_into().unwrap();
    assert_eq!(pending, retried, "the pending row stays for the next pass");
    run(
        &store,
        &key,
        &retried,
        &cdr(&["first"], "2027-01-04T10:00:00Z"),
        &now,
    )
    .await
    .unwrap();
    assert!(due(&store, &now).await.is_empty(), "the retry settles it");
    assert_eq!(1, context_events(&store).await);
}
