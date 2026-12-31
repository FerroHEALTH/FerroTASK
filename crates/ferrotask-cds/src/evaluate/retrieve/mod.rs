// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The retrieve of CDS 3.0.0 draft master06 over the subject's compositions.
//!
//! The candidate entries of a requirement's archetype are each expanded
//! into rows with their elements and anchor time read by path, the
//! selection is evaluated per row, and steps 3 to 8 run through
//! `ferrotask_engine::retrieve::rows`.

use path::element;
use path::reach;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ferrotask_engine::cdr::{CdrPort, EhrId, PagedError, VersionUid};
use ferrotask_engine::retrieve::compile::CompiledRequirement;
use ferrotask_engine::retrieve::rows::{self, Anchor, PassedOver, Selection};
use ferrotask_engine::retrieve::versions::{self, Deletion, Stamp, Standing, VersionsError};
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
use serde_json::Value;

use crate::evaluate::expr::{Fault, Locals, Reasons, Run, truth};
use crate::evaluate::time::Point;
use crate::evaluate::value::{Record, State};
use crate::left_out::Gathered;
use crate::set::LoadedModule;
use ferrotask_tp::canonical::{DigestAlgorithm, jcs_data};

mod path;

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
    /// The document the entry lies in: a composition whatever its version,
    /// or a draft by its position.
    fn document(&self) -> String {
        match self {
            Self::Committed(version) => {
                let uid = version.value();
                uid.split_once("::")
                    .map_or(uid, |(object, _)| object)
                    .to_owned()
            }
            Self::Draft(_) => self.order(),
        }
    }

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
    standing: Standing,
    template_id: Option<String>,
    context_start: Option<String>,
    position: u32,
    #[expect(
        clippy::disallowed_types,
        reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
    )]
    entry: Value,
}

/// A version an evaluation read, or an inactive one that ended a search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasisVersion {
    /// Its identifier.
    pub uid: VersionUid,
    /// When it was committed, `None` when the CDR does not say it.
    pub committed: Option<Timestamp>,
    /// What FerroTASK stamped on the entries it holds.
    pub stamps: BTreeSet<Stamp>,
}

/// The committed versions an evaluation rests on (master06, "Candidates,
/// rows and the anchor").
///
/// They are the version read of each composition and the version that ended
/// a search, a deletion included. A version passed over is none of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Basis {
    /// The versions with content.
    pub versions: Vec<BasisVersion>,
    /// The deletions.
    pub deleted: Vec<Deletion>,
}

/// The subject's EHR as an evaluation reads it.
///
/// It holds the entries of the version the draft reads of each composition,
/// and of each version passed over on the way to it (master06, "Candidates,
/// rows and the anchor").
#[derive(Default)]
pub struct Ehr {
    candidates: Vec<Candidate>,
    basis: Basis,
}

impl std::fmt::Debug for Ehr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ehr")
            .field("entries", &self.candidates.len())
            .field("basis", &self.basis)
            .finish()
    }
}

/// A composition that does not serialise to its canonical JSON.
#[derive(Debug, thiserror::Error)]
#[error("the composition does not serialise to its canonical JSON")]
pub struct UnreadComposition(#[source] serde_json::Error);

impl Ehr {
    /// Adds the version `version_uid` of a composition as the one read, with
    /// every entry it holds in depth-first order.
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
        self.push(
            &Source::Committed(version_uid.clone()),
            Standing::Read,
            serde_json::to_value(composition).map_err(UnreadComposition)?,
        );
        Ok(())
    }

    /// Adds the composition being edited at position `index` of the
    /// request's `context.draft_compositions`, from 1, in place of every
    /// committed version of the versioned composition its `uid` names
    /// (master06, "The composition being edited").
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
        self.push(
            &Source::Draft(index),
            Standing::Read,
            serde_json::to_value(composition).map_err(UnreadComposition)?,
        );
        Ok(())
    }

    #[expect(
        clippy::disallowed_types,
        reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
    )]
    fn push(&mut self, source: &Source, standing: Standing, composition: Value) {
        let template_id = versions::template_id(&composition).map(str::to_owned);
        let context_start = composition
            .pointer("/context/start_time/value")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let entries = versions::entries(composition);
        for (index, entry) in entries.into_iter().enumerate() {
            self.candidates.push(Candidate {
                source: source.clone(),
                standing,
                template_id: template_id.clone(),
                context_start: context_start.clone(),
                position: u32::try_from(index + 1).unwrap_or(u32::MAX),
                entry,
            });
        }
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
    /// The versions to read were not found through the CDR.
    #[error("the versions of the subject's compositions were not read")]
    Versions(#[source] VersionsError<E>),
    /// A composition does not serialise to its canonical JSON.
    #[error(transparent)]
    Composition(#[from] UnreadComposition),
}

impl<E: std::error::Error + 'static> ReadError<E> {
    /// Returns whether the CDR failed, which master10 records as
    /// `cdr_failure`, a version it names and does not give included; every
    /// other read error is the engine's own fault.
    #[must_use]
    pub fn is_cdr(&self) -> bool {
        matches!(
            self,
            Self::Cdr { .. }
                | Self::Versions(
                    VersionsError::Version(_)
                        | VersionsError::Query(PagedError::Cdr(_))
                        | VersionsError::Missing
                )
        )
    }

    /// Returns the CDR's failure, taken; `None` for a read error of the
    /// engine's own.
    #[must_use]
    pub fn into_cdr(self) -> Option<E> {
        match self {
            Self::Cdr { source, .. }
            | Self::Versions(
                VersionsError::Version(source) | VersionsError::Query(PagedError::Cdr(source)),
            ) => Some(source),
            _ => None,
        }
    }
}

impl Ehr {
    /// Reads the subject's EHR `ehr` for `module` through `cdr`: each
    /// compiled query of the module's import closure run as the stored query
    /// its deployment registered, and each composition the rows name read once in the version the
    /// draft reads (master06, "Candidates, rows and the anchor").
    ///
    /// # Errors
    ///
    /// Returns [`ReadError::Cdr`] when the CDR fails a query or a read,
    /// [`ReadError::Bound`] for a window bound out of range,
    /// [`ReadError::TooMany`] for a query no paged read finishes,
    /// [`ReadError::Row`] for a row with no version uid,
    /// [`ReadError::Versions`] when the versions to read are not found, and
    /// [`ReadError::Composition`] for a composition that does not
    /// serialise.
    pub async fn read<C: CdrPort + Sync>(
        module: &LoadedModule,
        (ehr, now): (&EhrId, &jiff::ZonedDateTime),
        cdr: &C,
    ) -> Result<Self, ReadError<C::Error>> {
        let mut latest = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![module];
        let mut reads = Vec::new();
        while let Some(module) = stack.pop() {
            if !seen.insert(module.module().id.value.as_str()) {
                continue;
            }
            for requirement in module.requirements() {
                let request = requirement
                    .request(ehr, now)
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
                    PagedError::Cdr(source) => ReadError::Cdr {
                        requirement: requirement.name().to_owned(),
                        what: "query",
                        source,
                    },
                    PagedError::TooMany => ReadError::TooMany {
                        requirement: requirement.name().to_owned(),
                    },
                })?;
            latest.extend(versions::named::<C::Error>(&rows).map_err(|_unnamed| {
                ReadError::Row {
                    requirement: requirement.name().to_owned(),
                }
            })?);
        }
        let mut read = Self::default();
        let found = versions::read(cdr, ehr, latest)
            .await
            .map_err(ReadError::Versions)?;
        read.basis.deleted = found.deleted;
        for held in found.held {
            let first = read.candidates.len();
            let uid = ObjectVersionId::new(held.uid.as_str())
                .map_err(|_unread| ReadError::Versions(VersionsError::Row))?;
            read.push(
                &Source::Committed(uid),
                held.standing,
                versions::json(&held.content).map_err(UnreadComposition)?,
            );
            if held.standing != Standing::Unfinished {
                let entries = read.candidates.iter().skip(first);
                read.basis.versions.push(BasisVersion {
                    stamps: entries
                        .filter_map(|held| versions::stamp(&held.entry))
                        .collect(),
                    uid: held.uid,
                    committed: held.committed,
                });
            }
        }
        Ok(read)
    }

    /// Returns the committed versions the read found, which an evaluation
    /// over it rests on.
    #[must_use]
    pub const fn basis(&self) -> &Basis {
        &self.basis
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
    if let Some(magnitude) = json.get("magnitude").and_then(Value::as_f64) {
        return Some(Key::Number(magnitude));
    }
    if let Some(ordinal) = json.get("value").and_then(Value::as_i64) {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "an ordinal's value orders as a number"
        )]
        return Some(Key::Number(ordinal as f64));
    }
    json.get("value")
        .and_then(Value::as_str)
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
    pub(crate) left_out: Gathered,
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
    let mut passed = PassedOver::default();
    let mut left_out = Gathered::default();
    for candidate in run.ehr.candidates.iter().filter(|c| {
        c.entry.get("archetype_node_id").and_then(Value::as_str) == Some(requirement.archetype_id())
            && requirement
                .template_id()
                .is_none_or(|t| c.template_id.as_deref() == Some(t))
    }) {
        // NOTE: CDS draft master06, Candidates, rows and the anchor: an entry not finished may name no subject yet, and counts as unfinished.
        let unnamed = candidate.standing != Standing::Read
            && candidate.entry.pointer("/subject/_type").is_none();
        let (count, left) = match (
            candidate.standing,
            unnamed || versions::about_subject(&candidate.entry),
        ) {
            (Standing::Read, true) => {
                built.extend(rows_of(run, requirement, candidate)?);
                continue;
            }
            (Standing::Read, false) => (&mut passed.other_subject, &mut left_out.other_subject),
            (_, false) => continue,
            (Standing::Unfinished, true) => (&mut passed.unfinished, &mut left_out.unfinished),
            (Standing::Inactive, true) => (&mut passed.inactive, &mut left_out.inactive),
        };
        *count = count.saturating_add(1);
        left.insert((candidate.source.document(), candidate.position));
    }
    if !built.is_empty() {
        left_out.other_subject.clear();
    }
    let retrieved = rows::retrieve(
        requirement,
        &run.clock().now,
        built.iter().map(|b| b.row.clone()).collect(),
    )
    .map_err(|_unread| Fault::engine("a window bound out of range"))?
    .with_passed_over(passed);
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
        rows::Value::Absent => (State::Absent, None),
        rows::Value::One(row) => (State::or_unknown(kept(row)), None),
        rows::Value::Many(rows) => {
            let records: Option<Vec<ElValue>> = rows.iter().map(&mut kept).collect();
            (State::or_unknown(records.map(ElValue::List)), None)
        }
        rows::Value::Unknown(reason) => (State::Unknown, Some(reason.clone())),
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
        left_out,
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
    let events: Vec<(Option<&Value>, u32, &str)> = match requirement.events() {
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
    entry: &Value,
    event: Option<&Value>,
    candidate: &Candidate,
) -> Option<String> {
    let text =
        |node: &Value, member: &str| node.get(member)?.get("value")?.as_str().map(str::to_owned);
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
