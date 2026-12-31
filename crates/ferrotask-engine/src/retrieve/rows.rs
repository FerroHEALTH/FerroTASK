// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The retrieve steps that follow the query.
//!
//! They are steps 3 to 8 of the CDS 3.0.0 draft, master06 "The retrieve":
//! the window, the currency, the selection, the uncertain-row rule, the
//! order, and the reduction with the cardinality.
//!
//! The caller expands each returned entry into [`Row`]s, reads each
//! element into the order key type `K` it compares by, and evaluates the
//! selection into a [`Selection`] verdict; [`retrieve`] does the rest.

use std::cmp::Ordering;
use std::fmt;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use openehr_cds::draft::cds_3_0::result::exclusion_reason::ExclusionReason;
use openehr_cds::draft::cds_3_0::result::unknown_reason::UnknownReason;

use crate::retrieve::compile::{Cardinality, CompiledRequirement, OrderTerm, Reduction};
use crate::temporal::{self, OutOfRange};

/// A row's anchor time, as the interval of the instants it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// The row has no anchor time.
    Absent,
    /// Every instant from `earliest` to `latest`, both included: one
    /// instant for a complete date-time, a whole day for a `DV_DATE`
    /// (master05, "Partial dates and times").
    Covered {
        /// The first instant covered.
        earliest: Timestamp,
        /// The last instant covered.
        latest: Timestamp,
    },
}

impl Anchor {
    /// Returns the anchor of a complete date-time.
    #[must_use]
    pub fn instant(at: Timestamp) -> Self {
        Self::Covered {
            earliest: at,
            latest: at,
        }
    }

    /// Returns the anchor of a `DV_DATE`, its whole day in the evaluation
    /// zone `zone` (master05, "Windows and currency").
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRange`] for a day at the edge of the supported range.
    pub fn date(day: Date, zone: &TimeZone) -> Result<Self, OutOfRange> {
        let earliest = day.to_zoned_datetime(zone.clone())?.timestamp();
        let next = day.tomorrow()?.to_zoned_datetime(zone.clone())?.timestamp();
        let latest = next.checked_sub(jiff::SignedDuration::from_nanos(1))?;
        Ok(Self::Covered { earliest, latest })
    }

    /// Returns the anchor covering `earliest` to `latest`, `None` when
    /// `latest` is before `earliest`.
    #[must_use]
    pub fn covered(earliest: Timestamp, latest: Timestamp) -> Option<Self> {
        (earliest <= latest).then_some(Self::Covered { earliest, latest })
    }

    /// Returns the first and last instant covered, `None` when absent.
    #[must_use]
    pub fn interval(self) -> Option<(Timestamp, Timestamp)> {
        match self {
            Self::Absent => None,
            Self::Covered { earliest, latest } => Some((earliest, latest)),
        }
    }
}

/// The selection's verdict on a row (master06 "The retrieve", step 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// Every expression is `True`, or the requirement has no selection.
    Selected,
    /// An expression is `False`.
    NotSelected,
    /// An element a selection expression reads is absent.
    ElementAbsent,
    /// No expression is `False` and one is unknown.
    Unknown,
}

/// One row: an entry, or one event of an `OBSERVATION`.
#[derive(Clone, PartialEq)]
pub struct Row<K> {
    /// The anchor time.
    pub anchor: Anchor,
    /// The selection's verdict.
    pub selection: Selection,
    /// Each element's value as an order key, aligned with
    /// [`CompiledRequirement::elements`]; `None` when absent or unknown.
    pub keys: Vec<Option<K>>,
    /// The composition's version identifier.
    pub version: String,
    /// The entry's position in the composition, depth first.
    pub entry_position: u32,
    /// The event's position in its history; 0 for a row per entry.
    pub event_position: u32,
}

impl<K> fmt::Debug for Row<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("selection", &self.selection)
            .field("keys", &self.keys.len())
            .field("entry_position", &self.entry_position)
            .field("event_position", &self.event_position)
            .finish_non_exhaustive()
    }
}

/// A requirement's value (master06 "The retrieve", step 8).
#[derive(Debug, Clone, PartialEq)]
pub enum Value<R> {
    /// Cardinality `one` with no row.
    Absent,
    /// Cardinality `one` with one row.
    One(R),
    /// Cardinality `many`: the rows in order.
    Many(Vec<R>),
    /// No answer, and why.
    Unknown(UnknownReason),
}

/// The rows left out, counted by reason.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Exclusions {
    other_subject: u32,
    unfinished: u32,
    inactive: u32,
    anchor_absent: u32,
    outside_window: u32,
    stale: u32,
    selection_element_absent: u32,
    not_selected: u32,
}

impl Exclusions {
    fn count(&mut self, reason: &ExclusionReason) {
        let slot = match reason {
            ExclusionReason::AnchorAbsent => &mut self.anchor_absent,
            ExclusionReason::OutsideWindow => &mut self.outside_window,
            ExclusionReason::Stale => &mut self.stale,
            ExclusionReason::SelectionElementAbsent => &mut self.selection_element_absent,
            ExclusionReason::NotSelected | ExclusionReason::Other(_) => &mut self.not_selected,
        };
        *slot = slot.saturating_add(1);
    }

    /// Returns each reason with the rows it left out, in step order,
    /// omitting a reason that left out none.
    #[must_use]
    pub fn counts(&self) -> Vec<(ExclusionReason, u32)> {
        // NOTE: CDS 3.0.0 draft master10, EXCLUSION_REASON: openehr-cds 0.19.0 names no constant for the first three.
        let other = |reason: &str| ExclusionReason::Other(reason.to_owned());
        [
            (other(OTHER_SUBJECT), self.other_subject),
            (other(UNFINISHED), self.unfinished),
            (other(INACTIVE), self.inactive),
            (ExclusionReason::AnchorAbsent, self.anchor_absent),
            (ExclusionReason::OutsideWindow, self.outside_window),
            (ExclusionReason::Stale, self.stale),
            (
                ExclusionReason::SelectionElementAbsent,
                self.selection_element_absent,
            ),
            (ExclusionReason::NotSelected, self.not_selected),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .collect()
    }
}

/// `EXCLUSION_REASON.other_subject`: the entry is about another person than
/// the subject of the EHR.
pub const OTHER_SUBJECT: &str = "other_subject";

/// `EXCLUSION_REASON.unfinished`: the entry is in a version that is not
/// complete.
pub const UNFINISHED: &str = "unfinished";

/// `EXCLUSION_REASON.inactive`: the entry is in an inactive version.
pub const INACTIVE: &str = "inactive";

/// `UNKNOWN_REASON.only_unfinished`: no row remains, and an entry was passed
/// over in an incomplete or inactive version.
pub const ONLY_UNFINISHED: &str = "only_unfinished";

/// The entries of a requirement that are no candidates (master06, "The
/// retrieve", "Rows"), counted before the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassedOver {
    /// Entries about another person than the subject of the EHR.
    pub other_subject: u32,
    /// Entries in an incomplete version, or in one of a state the draft does
    /// not name.
    pub incomplete: u32,
    /// Entries in an abandoned version.
    pub abandoned: u32,
    /// Entries in an inactive version.
    pub inactive: u32,
}

/// A retrieve's outcome: the value and the rows left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Retrieved<R> {
    /// The requirement's value.
    pub value: Value<R>,
    /// The rows left out, by reason.
    pub exclusions: Exclusions,
}

impl<R> Retrieved<R> {
    /// Returns this outcome with the entries `passed` that were no
    /// candidates counted by reason.
    ///
    /// When no row remains and one of them is in an incomplete or inactive
    /// version, the value is unknown with either cardinality: an empty list
    /// would tell a rule that nothing is recorded (master06, "The retrieve",
    /// "Cardinality and reduction").
    #[must_use]
    pub fn with_passed_over(mut self, passed: PassedOver) -> Self {
        self.exclusions.other_subject = passed.other_subject;
        self.exclusions.unfinished = passed.incomplete.saturating_add(passed.abandoned);
        self.exclusions.inactive = passed.inactive;
        let empty = match &self.value {
            Value::Absent => true,
            Value::Many(rows) => rows.is_empty(),
            Value::One(_) | Value::Unknown(_) => false,
        };
        if empty && (passed.incomplete > 0 || passed.inactive > 0) {
            self.value = Value::Unknown(UnknownReason::Other(ONLY_UNFINISHED.to_owned()));
        }
        self
    }
}

/// Why a kept row is uncertain, in the order the uncertain-row rule ranks
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Uncertain {
    Window,
    Currency,
    Selection,
}

/// Runs steps 3 to 8 of master06 "The retrieve" over `rows` for
/// `requirement` at the evaluation instant `now`.
///
/// # Errors
///
/// Returns [`OutOfRange`] when a window bound or the currency limit leaves
/// the range of a date-time.
pub fn retrieve<K: Ord>(
    requirement: &CompiledRequirement,
    now: &ZonedDateTime,
    rows: Vec<Row<K>>,
) -> Result<Retrieved<Row<K>>, OutOfRange> {
    let bounds = requirement
        .window()
        .map(|window| window.bounds(now))
        .transpose()?
        .map(|(lower, upper)| (lower.map(|t| t.timestamp()), upper.timestamp()));
    let stale_before = requirement
        .currency()
        .map(|currency| temporal::minus(now, currency))
        .transpose()?
        .map(|limit| limit.timestamp());
    let needs_anchor = bounds.is_some()
        || stale_before.is_some()
        || matches!(
            requirement.reduction(),
            Some(Reduction::Latest | Reduction::Earliest)
        );
    let mut exclusions = Exclusions::default();
    let mut kept = Vec::with_capacity(rows.len());
    for row in rows {
        match judge(&row, needs_anchor, bounds, stale_before) {
            Err(reason) => exclusions.count(&reason),
            Ok(uncertain) => kept.push((row, uncertain)),
        }
    }
    if let Some(uncertain) = kept.iter().filter_map(|(_, uncertain)| *uncertain).min() {
        return Ok(Retrieved {
            value: Value::Unknown(match uncertain {
                Uncertain::Window => UnknownReason::UncertainWindow,
                Uncertain::Currency => UnknownReason::UncertainCurrency,
                Uncertain::Selection => UnknownReason::UncertainSelection,
            }),
            exclusions,
        });
    }
    let mut rows: Vec<Row<K>> = kept.into_iter().map(|(row, _)| row).collect();
    rows.sort_by(|a, b| in_order(requirement, a, b));
    let rows = reduce(requirement.reduction(), rows);
    let value = match requirement.cardinality() {
        Cardinality::Many => Value::Many(rows),
        Cardinality::One => {
            let mut rows = rows.into_iter();
            match (rows.next(), rows.next()) {
                (None, _) => Value::Absent,
                (Some(row), None) => Value::One(row),
                (Some(_), Some(_)) => Value::Unknown(UnknownReason::Ambiguous),
            }
        }
    };
    Ok(Retrieved { value, exclusions })
}

/// Leaves a row out with its reason, or keeps it with its first
/// uncertainty (steps 2 to 5).
fn judge<K>(
    row: &Row<K>,
    needs_anchor: bool,
    bounds: Option<(Option<Timestamp>, Timestamp)>,
    stale_before: Option<Timestamp>,
) -> Result<Option<Uncertain>, ExclusionReason> {
    let interval = row.anchor.interval();
    if needs_anchor && interval.is_none() {
        return Err(ExclusionReason::AnchorAbsent);
    }
    let mut uncertain = None;
    if let (Some((lower, upper)), Some((earliest, latest))) = (bounds, interval) {
        let above = lower.is_none_or(|lower| earliest >= lower);
        let below = latest <= upper;
        let disjoint = lower.is_some_and(|lower| latest < lower) || earliest > upper;
        if disjoint {
            return Err(ExclusionReason::OutsideWindow);
        }
        if !(above && below) {
            uncertain = Some(Uncertain::Window);
        }
    }
    if let (Some(limit), Some((earliest, latest))) = (stale_before, interval) {
        if latest < limit {
            return Err(ExclusionReason::Stale);
        }
        if earliest < limit {
            uncertain = uncertain.or(Some(Uncertain::Currency));
        }
    }
    match row.selection {
        Selection::Selected => Ok(uncertain),
        Selection::ElementAbsent => Err(ExclusionReason::SelectionElementAbsent),
        Selection::NotSelected => Err(ExclusionReason::NotSelected),
        Selection::Unknown => Ok(uncertain.or(Some(Uncertain::Selection))),
    }
}

/// Orders two rows by the order keys, then anchor time descending, then
/// version, entry position and event position ascending (step 7).
fn in_order<K: Ord>(requirement: &CompiledRequirement, a: &Row<K>, b: &Row<K>) -> Ordering {
    requirement
        .order()
        .iter()
        .map(|key| match key.term {
            OrderTerm::Element(index) => present_first(
                a.keys.get(index).and_then(Option::as_ref),
                b.keys.get(index).and_then(Option::as_ref),
                key.descending,
            ),
            OrderTerm::AnchorTime => present_first(
                a.anchor.interval().as_ref(),
                b.anchor.interval().as_ref(),
                key.descending,
            ),
        })
        .find(|ordering| ordering.is_ne())
        .unwrap_or(Ordering::Equal)
        .then_with(|| {
            present_first(
                a.anchor.interval().as_ref(),
                b.anchor.interval().as_ref(),
                true,
            )
        })
        .then_with(|| a.version.cmp(&b.version))
        .then_with(|| a.entry_position.cmp(&b.entry_position))
        .then_with(|| a.event_position.cmp(&b.event_position))
}

/// Compares two keys, an absent one after every present one in either
/// direction (master06 `ORDER_KEY.Ordered_type`).
fn present_first<T: Ord>(a: Option<&T>, b: Option<&T>, descending: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) if descending => b.cmp(a),
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Keeps the one row a reduction chooses from `rows` in order, the first in
/// order on a tie (step 8).
fn reduce<K>(reduction: Option<Reduction>, rows: Vec<Row<K>>) -> Vec<Row<K>> {
    // NOTE: no specification governs comparing two partial anchors: our own design, by the
    // first instant each covers and then the last.
    let chosen = match reduction {
        None => return rows,
        Some(Reduction::First) => rows.into_iter().next(),
        Some(Reduction::Latest) => rows.into_iter().reduce(|best, row| {
            if row.anchor.interval() > best.anchor.interval() {
                row
            } else {
                best
            }
        }),
        Some(Reduction::Earliest) => rows.into_iter().reduce(|best, row| {
            if row.anchor.interval() < best.anchor.interval() {
                row
            } else {
                best
            }
        }),
    };
    chosen.into_iter().collect()
}
