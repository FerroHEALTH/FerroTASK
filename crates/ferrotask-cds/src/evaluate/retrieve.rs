// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The retrieve of CDS 3.0.0 draft master06 over the subject's compositions.
//!
//! The candidate entries of a requirement's archetype are each expanded
//! into rows with their elements and anchor time read by path, the
//! selection is evaluated per row, and steps 3 to 8 run through
//! `ferrotask_engine::retrieve::rows`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ferrotask_engine::cdr::{CdrPort, EhrId, VersionUid};

use ferrotask_engine::retrieve::compile::CompiledRequirement;
use ferrotask_engine::retrieve::rows::{self, Anchor, Selection, Value};
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::result::exclusion_record::ExclusionRecord;
use openehr_cds::draft::cds_3_0::result::input_record::InputRecord;
use openehr_cds::draft::cds_3_0::result::requirement_state::RequirementState;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_lang::v1_1::el::value::ElValue;
use openehr_rm::v1_2::composition::composition::Composition;
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
use serde_json::Value as Json;

use crate::evaluate::expr::{Fault, Locals, Reasons, Run, truth};
use crate::evaluate::time::Point;
use crate::evaluate::value::{Record, State, rm_object};
use crate::set::LoadedModule;
use ferrotask_tp::canonical::{DigestAlgorithm, jcs_data};

/// The RM entry classes a requirement reads (master06, `Entry_class`).
const ENTRY_CLASSES: [&str; 5] = [
    "OBSERVATION",
    "EVALUATION",
    "INSTRUCTION",
    "ACTION",
    "ADMIN_ENTRY",
];

/// Where a candidate's composition comes from.
#[derive(Clone)]
enum Source {
    /// A committed version.
    Committed(ObjectVersionId),
    /// The composition at this position in the request's
    /// `context.draft_compositions`, from 1 (master06, "The composition
    /// being edited").
    Draft(i32),
}

impl Source {
    /// The version identifier the retrieve orders by: a draft's position
    /// orders after every committed version (FerroTASK's own design).
    fn order(&self) -> String {
        match self {
            Self::Committed(version) => version.value().to_owned(),
            Self::Draft(index) => format!("~draft:{index:010}"),
        }
    }
}

/// One entry of a composition in the subject's EHR.
#[derive(Clone)]
struct Candidate {
    source: Source,
    template_id: Option<String>,
    context_start: Option<String>,
    position: u32,
    #[expect(
        clippy::disallowed_types,
        reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
    )]
    entry: Json,
}

/// The subject's EHR as an evaluation reads it: the entries of the latest
/// version of each composition the compiled queries return (master06,
/// "Candidates, rows and the anchor").
#[derive(Default)]
pub struct Ehr {
    candidates: Vec<Candidate>,
}

impl std::fmt::Debug for Ehr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ehr")
            .field("entries", &self.candidates.len())
            .finish()
    }
}

/// A composition that does not serialise to its canonical JSON.
#[derive(Debug, thiserror::Error)]
#[error("the composition does not serialise to its canonical JSON")]
pub struct UnreadComposition(#[source] serde_json::Error);

impl Ehr {
    /// Adds the latest version `version_uid` of a composition, with every
    /// entry it holds in depth-first order.
    ///
    /// # Errors
    ///
    /// Returns [`UnreadComposition`] when the composition does not
    /// serialise to its canonical JSON.
    pub fn add(
        &mut self,
        version_uid: &ObjectVersionId,
        composition: &Composition,
    ) -> Result<(), UnreadComposition> {
        self.push(&Source::Committed(version_uid.clone()), composition)
    }

    /// Adds the composition being edited at position `index` of the
    /// request's `context.draft_compositions`, from 1, in place of the
    /// committed latest version of the versioned composition its `uid`
    /// names (master06, "The composition being edited").
    ///
    /// # Errors
    ///
    /// Returns [`UnreadComposition`] when the composition does not
    /// serialise to its canonical JSON.
    pub fn edit(&mut self, index: i32, composition: &Composition) -> Result<(), UnreadComposition> {
        if let Some(uid) = &composition.uid {
            let object = versioned_object(uid.value());
            self.candidates.retain(|candidate| match &candidate.source {
                Source::Committed(version) => versioned_object(version.value()) != object,
                Source::Draft(_) => true,
            });
        }
        self.push(&Source::Draft(index), composition)
    }

    #[expect(
        clippy::disallowed_types,
        reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
    )]
    fn push(
        &mut self,
        source: &Source,
        composition: &Composition,
    ) -> Result<(), UnreadComposition> {
        let json = serde_json::to_value(composition).map_err(UnreadComposition)?;
        let text = |path: [&str; 2]| {
            json.get(path[0])
                .and_then(|member| member.get(path[1]))
                .and_then(|member| member.get("value"))
                .and_then(Json::as_str)
                .map(str::to_owned)
        };
        let template_id = text(["archetype_details", "template_id"]);
        let context_start = text(["context", "start_time"]);
        let mut entries = Vec::new();
        collect_entries(&json, &mut entries);
        for (index, entry) in entries.into_iter().enumerate() {
            self.candidates.push(Candidate {
                source: source.clone(),
                template_id: template_id.clone(),
                context_start: context_start.clone(),
                position: u32::try_from(index + 1).unwrap_or(u32::MAX),
                entry,
            });
        }
        Ok(())
    }
}

/// The versioned object a composition `uid` names: the part before its
/// first `::` (BASE, `OBJECT_VERSION_ID`).
#[must_use]
pub fn versioned_object(uid: &str) -> &str {
    uid.split_once("::").map_or(uid, |(object, _)| object)
}

/// Why the subject's EHR could not be read for an evaluation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadError<E: std::error::Error + 'static> {
    /// The CDR did not answer a compiled query or a composition read.
    #[error("the CDR did not answer the {what} of the data requirement `{requirement}`")]
    Cdr {
        /// The requirement whose read failed.
        requirement: String,
        /// The read: the query or a composition.
        what: &'static str,
        /// The CDR's failure.
        #[source]
        source: E,
    },
    /// A window bound of the requirement leaves the range of a date-time
    /// at the request's instant.
    #[error("a window bound of the data requirement `{requirement}` is out of range")]
    Bound {
        /// The requirement whose bound is out of range.
        requirement: String,
        /// The bound's failure.
        #[source]
        source: ferrotask_engine::temporal::OutOfRange,
    },
    /// The query's rows reached the largest offset a page request carries.
    #[error("the data requirement `{requirement}` selects more rows than a paged read reaches")]
    TooMany {
        /// The requirement.
        requirement: String,
    },
    /// A row names no composition version uid in its first column.
    #[error("a row of the data requirement `{requirement}` names no composition version")]
    Row {
        /// The requirement.
        requirement: String,
    },
    /// A composition does not serialise to its canonical JSON.
    #[error(transparent)]
    Composition(#[from] UnreadComposition),
}

impl<E: std::error::Error + 'static> ReadError<E> {
    /// Returns whether the CDR failed, which master10 records as
    /// `cdr_failure`; every other read error is the engine's own fault.
    #[must_use]
    pub fn is_cdr(&self) -> bool {
        matches!(self, Self::Cdr { .. })
    }
}

impl Ehr {
    /// Reads the subject's EHR `ehr` for `module` through `cdr`: each
    /// compiled query of the module's import closure run as the stored query
    /// its deployment registered, and the latest version of every
    /// composition the rows name read once (master06, "The compiled
    /// query").
    ///
    /// # Errors
    ///
    /// Returns [`ReadError::Cdr`] when the CDR fails a query or a read,
    /// [`ReadError::Bound`] for a window bound out of range,
    /// [`ReadError::TooMany`] for a query no paged read finishes,
    /// [`ReadError::Row`] for a row with no version uid, and
    /// [`ReadError::Composition`] for a composition that does not
    /// serialise.
    pub async fn read<C: CdrPort + Sync>(
        module: &LoadedModule,
        (ehr, now): (&EhrId, &jiff::ZonedDateTime),
        cdr: &C,
    ) -> Result<Self, ReadError<C::Error>> {
        let mut versions: BTreeMap<String, &str> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![module];
        let mut reads = Vec::new();
        while let Some(module) = stack.pop() {
            if !seen.insert(module.module().id.value.as_str()) {
                continue;
            }
            let hash = module.content_hash();
            for requirement in module.requirements() {
                let request =
                    requirement
                        .request(&hash, ehr, now)
                        .map_err(|source| ReadError::Bound {
                            requirement: requirement.name().to_owned(),
                            source,
                        })?;
                reads.push((requirement, request));
            }
            stack.extend(module.imports().values().map(Arc::as_ref));
        }
        for (requirement, request) in &reads {
            let rows = ferrotask_engine::cdr::query_all(cdr, request)
                .await
                .map_err(|failed| match failed {
                    ferrotask_engine::cdr::PagedError::Cdr(source) => ReadError::Cdr {
                        requirement: requirement.name().to_owned(),
                        what: "query",
                        source,
                    },
                    ferrotask_engine::cdr::PagedError::TooMany => ReadError::TooMany {
                        requirement: requirement.name().to_owned(),
                    },
                })?;
            for row in &rows.rows {
                // NOTE: master06, The compiled query: the first column is `c/uid/value`.
                let uid = row
                    .first()
                    .and_then(|cell| serde_json::from_str::<String>(cell.get()).ok())
                    .ok_or_else(|| ReadError::Row {
                        requirement: requirement.name().to_owned(),
                    })?;
                versions.entry(uid).or_insert(requirement.name());
            }
        }
        let mut read = Self::default();
        for (uid, requirement) in versions {
            let version_uid =
                ObjectVersionId::new(uid.clone()).map_err(|_unread| ReadError::Row {
                    requirement: requirement.to_owned(),
                })?;
            let found = cdr
                .composition(ehr, &VersionUid::new(uid))
                .await
                .map_err(|source| ReadError::Cdr {
                    requirement: requirement.to_owned(),
                    what: "composition read",
                    source,
                })?;
            // NOTE: a version deleted between the query and the read is absent, as the CDR's 404 says.
            if let Some(found) = found {
                read.add(&version_uid, found.composition())?;
            }
        }
        Ok(read)
    }
}

/// Collects the entries under a composition's `content` and the sections'
/// `items`, in depth-first order.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn collect_entries(node: &Json, out: &mut Vec<Json>) {
    for member in ["content", "items"] {
        for child in node
            .get(member)
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
        {
            let class = child
                .get("_type")
                .and_then(Json::as_str)
                .unwrap_or_default();
            if ENTRY_CLASSES.contains(&class) {
                out.push(child.clone());
            } else {
                collect_entries(child, out);
            }
        }
    }
}

/// One segment of an archetype path: an attribute and the node id of its
/// predicate.
struct Segment<'p> {
    attribute: &'p str,
    node: Option<&'p str>,
}

/// Reads an archetype path into segments.
fn segments(path: &str) -> Vec<Segment<'_>> {
    path.split('/')
        .filter(|part| !part.is_empty())
        .map(|part| match part.split_once('[') {
            Some((attribute, predicate)) => Segment {
                attribute,
                node: predicate
                    .trim_end_matches(']')
                    .split(',')
                    .next()
                    .map(str::trim),
            },
            None => Segment {
                attribute: part,
                node: None,
            },
        })
        .collect()
}

/// Every node `path` reaches from `root`, with its position among its
/// siblings, from 1.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn reach<'j>(root: &'j Json, path: &str) -> Vec<(&'j Json, u32)> {
    let mut current = vec![(root, 0)];
    for segment in segments(path) {
        let mut next = Vec::new();
        for (node, _) in current {
            let Some(member) = node.get(segment.attribute) else {
                continue;
            };
            let candidates: Vec<(usize, &Json)> = match member.as_array() {
                Some(items) => items.iter().enumerate().collect(),
                None => vec![(0, member)],
            };
            for (index, child) in candidates {
                let matches = segment.node.is_none_or(|id| {
                    child.get("archetype_node_id").and_then(Json::as_str) == Some(id)
                });
                if matches {
                    next.push((child, u32::try_from(index + 1).unwrap_or(u32::MAX)));
                }
            }
        }
        current = next;
    }
    current
}

/// The value at an element path: present, absent, or unknown when the path
/// reaches more than one node; with the element's `null_flavour` when the
/// value is absent and the element records one.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn element(root: &Json, path: &str) -> (State, Option<ElValue>) {
    let found = reach(root, path);
    match found.as_slice() {
        [(value, _)] => (State::or_unknown(rm_object(value)), None),
        [] => {
            let flavour = path
                .rsplit_once('/')
                .map(|(element, _)| reach(root, element))
                .and_then(|elements| match elements.as_slice() {
                    [(element, _)] => element.get("null_flavour").and_then(rm_object),
                    _ => None,
                });
            (State::Absent, flavour)
        }
        _ => (State::Unknown, None),
    }
}

/// An order key's value (master06, `ORDER_KEY`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Key {
    Number(f64),
    Text(String),
    Instant(Timestamp),
}

impl Eq for Key {}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Instant(a), Self::Instant(b)) => a.cmp(b),
            (a, b) => rank(a).cmp(&rank(b)),
        }
    }
}

fn rank(key: &Key) -> u8 {
    match key {
        Key::Number(_) => 0,
        Key::Text(_) => 1,
        Key::Instant(_) => 2,
    }
}

/// The order key of an element value.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn key(state: &State, run: &Run<'_>) -> Option<Key> {
    let value = state.present()?;
    if let Some(n) = crate::evaluate::number::Number::of(value) {
        return Some(Key::Number(n.real()));
    }
    if let Some(anchor) = anchor_of(value, run) {
        return match anchor {
            Anchor::Covered { earliest, .. } => Some(Key::Instant(earliest)),
            Anchor::Absent => None,
        };
    }
    let json = crate::evaluate::value::rm_json(value)?;
    if let Some(magnitude) = json.get("magnitude").and_then(Json::as_f64) {
        return Some(Key::Number(magnitude));
    }
    if let Some(ordinal) = json.get("value").and_then(Json::as_i64) {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "an ordinal's value orders as a number"
        )]
        return Some(Key::Number(ordinal as f64));
    }
    json.get("value")
        .and_then(Json::as_str)
        .map(|text| Key::Text(text.to_owned()))
}

/// The anchor a temporal value gives: a date's whole day in the evaluation
/// zone, a date-time's covered instants.
fn anchor_of(value: &ElValue, run: &Run<'_>) -> Option<Anchor> {
    let (point, _) = Point::of(value)?;
    let zone = run.clock().zone();
    match point {
        Point::Date { first, last } => {
            let earliest = first.to_zoned_datetime(zone.clone()).ok()?.timestamp();
            let latest = Anchor::date(last, zone).ok()?;
            match latest {
                Anchor::Covered { latest, .. } => Anchor::covered(earliest, latest),
                Anchor::Absent => None,
            }
        }
        Point::DateTime { .. } => {
            let (first, last) = crate::evaluate::time::instants(point, run.clock())?;
            Anchor::covered(first, last)
        }
    }
}

/// One row before the retrieve steps, with what the result records of it.
struct Built {
    row: rows::Row<Key>,
    source: Source,
    record: Record,
    digest: ContentDigest,
    anchor_text: Option<String>,
}

/// What a requirement's retrieve gave and what the result records.
pub(crate) struct Retrieved {
    pub(crate) state: State,
    pub(crate) record: RequirementState,
    pub(crate) exclusions: Vec<ExclusionRecord>,
    pub(crate) inputs: Vec<InputRecord>,
}

/// Runs the retrieve of `requirement` over the run's EHR (master06, "The
/// retrieve").
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(crate) fn retrieve(
    run: &Run<'_>,
    requirement: &CompiledRequirement,
) -> Result<Retrieved, Fault> {
    let mut built = Vec::new();
    for candidate in run.ehr.candidates.iter().filter(|c| {
        c.entry.get("archetype_node_id").and_then(Json::as_str) == Some(requirement.archetype_id())
            && requirement
                .template_id()
                .is_none_or(|t| c.template_id.as_deref() == Some(t))
    }) {
        built.extend(rows_of(run, requirement, candidate)?);
    }
    let retrieved = rows::retrieve(
        requirement,
        &run.clock().now,
        built.iter().map(|b| b.row.clone()).collect(),
    )
    .map_err(|_unread| Fault::engine("a window bound out of range"))?;
    let find = |row: &rows::Row<Key>| {
        built.iter().find(|b| {
            b.row.version == row.version
                && b.row.entry_position == row.entry_position
                && b.row.event_position == row.event_position
        })
    };
    let mut inputs = Vec::new();
    let mut kept = |row: &rows::Row<Key>| -> Option<ElValue> {
        let b = find(row)?;
        inputs.push(InputRecord {
            requirement: requirement.name().to_owned(),
            version_uid: match &b.source {
                Source::Committed(version) => Some(version.clone()),
                Source::Draft(_) => None,
            },
            draft_index: match b.source {
                Source::Committed(_) => None,
                Source::Draft(index) => Some(index),
            },
            entry_position: i32::try_from(b.row.entry_position).ok()?,
            event_position: (b.row.event_position > 0)
                .then(|| i32::try_from(b.row.event_position).ok())
                .flatten(),
            anchor_time: b.anchor_text.clone(),
            digest: b.digest.clone(),
        });
        Some(b.record.clone().into_value())
    };
    let (state, reason) = match &retrieved.value {
        Value::Absent => (State::Absent, None),
        Value::One(row) => (State::or_unknown(kept(row)), None),
        Value::Many(rows) => {
            let records: Option<Vec<ElValue>> = rows.iter().map(&mut kept).collect();
            (State::or_unknown(records.map(ElValue::List)), None)
        }
        Value::Unknown(reason) => (State::Unknown, Some(reason.clone())),
    };
    let exclusions = retrieved
        .exclusions
        .counts()
        .into_iter()
        .map(|(reason, count)| ExclusionRecord {
            requirement: requirement.name().to_owned(),
            reason,
            count: i32::try_from(count).unwrap_or(i32::MAX),
        })
        .collect();
    Ok(Retrieved {
        record: RequirementState {
            requirement: requirement.name().to_owned(),
            state: value_state(&state),
            reason,
        },
        state,
        exclusions,
        inputs,
    })
}

/// The `VALUE_STATE` of a state.
pub(crate) fn value_state(state: &State) -> ValueState {
    match state {
        State::Present(_) => ValueState::Present,
        State::Absent => ValueState::Absent,
        State::Unknown => ValueState::Unknown,
    }
}

/// Expands one candidate into its rows: one per event its paths name, or
/// one per entry.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn rows_of(
    run: &Run<'_>,
    requirement: &CompiledRequirement,
    candidate: &Candidate,
) -> Result<Vec<Built>, Fault> {
    let entry = &candidate.entry;
    let digest = ContentDigest {
        algorithm: DigestAlgorithm::Sha256.name().to_owned(),
        value: DigestAlgorithm::Sha256.hex(
            &jcs_data(entry).map_err(|_unread| Fault::engine("an entry with no canonical form"))?,
        ),
    };
    let events: Vec<(Option<&Json>, u32, &str)> = match requirement.events() {
        Some(path) => reach(entry, path)
            .into_iter()
            .map(|(event, position)| (Some(event), position, path))
            .collect(),
        None => vec![(None, 0, "")],
    };
    let mut out = Vec::new();
    for (event, event_position, events_path) in events {
        let read = |path: &str| match (event, path.strip_prefix(events_path)) {
            (Some(event), Some(rest)) if !events_path.is_empty() => element(event, rest),
            _ => element(entry, path),
        };
        let mut fields = BTreeMap::new();
        let mut flavours = BTreeMap::new();
        let mut keys = Vec::new();
        for bound in requirement.elements() {
            let (state, flavour) = read(bound.path());
            keys.push(key(&state, run));
            if let Some(flavour) = flavour {
                flavours.insert(bound.name().to_owned(), flavour);
            }
            fields.insert(bound.name().to_owned(), state);
        }
        let anchor_value = match requirement.window().and_then(|w| w.anchor_path()) {
            Some(path) => read(path)
                .0
                .present()
                .and_then(|v| crate::evaluate::value::rm_text(v, "value").map(str::to_owned)),
            None => default_anchor(requirement.rm_class(), entry, event, candidate),
        };
        let anchor_point = anchor_value.as_deref().and_then(|text| {
            crate::evaluate::time::date_time(text)
                .map(|_| ElValue::DateTime(text.to_owned()))
                .or_else(|| {
                    crate::evaluate::time::date(text).map(|_| ElValue::Date(text.to_owned()))
                })
        });
        let anchor = anchor_point
            .as_ref()
            .and_then(|value| anchor_of(value, run))
            .unwrap_or(Anchor::Absent);
        fields.insert(
            "anchor_time".to_owned(),
            State::or_absent(anchor_point.clone()),
        );
        let selection = select(run, requirement, &fields)?;
        out.push(Built {
            row: rows::Row {
                anchor,
                selection,
                keys,
                version: candidate.source.order(),
                entry_position: candidate.position,
                event_position,
            },
            source: candidate.source.clone(),
            record: Record::with_flavours(fields, flavours),
            digest: digest.clone(),
            anchor_text: anchor_value,
        });
    }
    Ok(out)
}

/// The default anchor of master06, "Time window and anchor".
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn default_anchor(
    class: &str,
    entry: &Json,
    event: Option<&Json>,
    candidate: &Candidate,
) -> Option<String> {
    let text =
        |node: &Json, member: &str| node.get(member)?.get("value")?.as_str().map(str::to_owned);
    match (class, event) {
        ("OBSERVATION", Some(event)) => text(event, "time"),
        ("OBSERVATION", None) => text(entry.get("data")?, "origin"),
        ("ACTION", _) => text(entry, "time"),
        _ => candidate.context_start.clone(),
    }
}

/// The selection's verdict on one row (master06, "The retrieve", step 5).
fn select(
    run: &Run<'_>,
    requirement: &CompiledRequirement,
    fields: &BTreeMap<String, State>,
) -> Result<Selection, Fault> {
    let locals: Locals = fields.iter().map(|(n, s)| (n.clone(), s.clone())).collect();
    let mut verdict = Selection::Selected;
    for index in 0..requirement.selection().len() {
        let pointer = format!("{}/selection/{index}", requirement.path());
        let reads_absent = run
            .module
            .expressions()
            .get(&pointer)
            .is_some_and(|checked| {
                checked
                    .features()
                    .iter()
                    .any(|name| matches!(fields.get(name), Some(State::Absent)))
            });
        if reads_absent {
            return Ok(Selection::ElementAbsent);
        }
        match truth(&run.at(&pointer, &locals, &mut Reasons::new())?) {
            Some(false) => verdict = Selection::NotSelected,
            None if verdict == Selection::Selected => verdict = Selection::Unknown,
            Some(true) | None => {}
        }
    }
    Ok(verdict)
}
