// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load-time check of a `DATA_REQUIREMENT` and its compiled AQL query
//! (CDS 3.0.0 draft, master06 "The compiled query" and "Classes").

mod check;
pub mod definition;
mod query;

use std::collections::BTreeSet;
use std::str::FromStr;

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::archetype_id::ArchetypeId;
use openehr_base::v1_3::base_types::identification::lexical::IdError;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::data::cardinality_kind::CardinalityKind;
use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_cds::draft::cds_3_0::data::reduction_kind::ReductionKind;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::result::data_requirement_readout::DataRequirementReadout;
use openehr_query::ast::SelectQuery;
use openehr_rm::Generation;

use crate::cdr::{EhrId, Parameter, Query, QueryRequest, StoredQuery};
use crate::retrieve::templates::Templates;
use crate::temporal::{self, Duration, DurationFault, OutOfRange};

/// The name of the query's parameter naming the EHR it reads.
pub const EHR_PARAMETER: &str = "ehr_id";

/// The name of the parameter the time predicate's lower literal fills.
pub const FROM_PARAMETER: &str = "anchor_from";

/// The name of the parameter the time predicate's upper literal fills.
pub const BEFORE_PARAMETER: &str = "anchor_before";

/// The feature name a row's anchor time takes, which no element may take.
const ANCHOR_TIME: &str = "anchor_time";

/// The RM entry classes a requirement may read (master06, `Entry_class`).
pub const ENTRY_CLASSES: [&str; 5] = [
    "OBSERVATION",
    "EVALUATION",
    "INSTRUCTION",
    "ACTION",
    "ADMIN_ENTRY",
];

/// Who reads a requirement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// A decision module, or a Task Planning variable populated by a
    /// `DECISION_CALL`: the full CDS retrieve.
    Retrieve,
    /// A Task Planning `EXTERNAL_VARIABLE` populated by a `QUERY_CALL` or a
    /// non-decision `SYSTEM_CALL`, whose requirements only say which changes
    /// concern it (PROC 2.0.0 draft, "Data requirements and change
    /// detection").
    Watch,
}

/// Why a requirement is refused at load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Fault {
    /// The archetype identifier does not read.
    #[error("the archetype identifier does not read")]
    ArchetypeId(#[source] IdError),
    /// The archetype is of no RM entry class (`Entry_class`).
    #[error("{0} is no RM entry class")]
    EntryClass(String),
    /// Two requirements of one list share a name.
    #[error("the name {0:?} is taken by an earlier requirement")]
    DuplicateRequirement(String),
    /// Two elements share a name, or one is named `anchor_time`
    /// (`Elements_unique`).
    #[error("the element name {0:?} is taken")]
    ElementName(String),
    /// A path does not match the `entry-path` rule (master A, "Paths").
    #[error("{0:?} is no entry path")]
    Path(String),
    /// An element's RM type is no `DATA_VALUE` of the module's RM release.
    #[error("{0} is no DATA_VALUE type")]
    ElementType(String),
    /// A duration is refused (master05, "Durations").
    #[error(transparent)]
    Duration(#[from] DurationFault),
    /// The window can be empty (`TIME_WINDOW.Ordered`).
    #[error("the window can be empty")]
    WindowEmpty,
    /// The currency is negative (`Currency_positive`).
    #[error("the currency is negative")]
    CurrencyNegative,
    /// An order key names neither an element nor `anchor_time`.
    #[error("the order key {0:?} names no element")]
    OrderElement(String),
    /// An order key's element is of a type that is not ordered
    /// (`Ordered_type`).
    #[error("the order key {0:?} is of an unordered type")]
    OrderType(String),
    /// A value outside its enumeration.
    #[error("{0:?} is no value of its enumeration")]
    Enumeration(String),
    /// Reduction `first` with no order (`First_needs_order`).
    #[error("reduction first needs an order")]
    FirstNeedsOrder,
    /// A watched requirement sets what only the CDS retrieve reads.
    #[error("a requirement of a query or system call sets {0}")]
    NotWatched(&'static str),
    /// A watched requirement is not of cardinality `many`.
    #[error("a requirement of a query or system call is of cardinality many")]
    WatchCardinality,
    /// The named template is not among the deployment's templates.
    #[error("the template {0} is not deployed")]
    TemplateUnknown(String),
    /// No template the requirement is judged by holds the archetype.
    #[error("no deployed template holds the archetype {0}")]
    ArchetypeUnknown(String),
    /// A path names no node of the archetype or template.
    #[error("{0:?} names no node")]
    PathUnresolved(String),
    /// A path can match more than one node within a row.
    #[error("{0:?} can match more than one node within a row")]
    PathRepeats(String),
    /// An element's RM type is neither the constrained type nor its ancestor.
    #[error("{rm_type} does not admit the constrained type {constrained}")]
    TypeMismatch {
        /// The element's RM type.
        rm_type: String,
        /// A type the archetype or template constrains at the path.
        constrained: String,
    },
    /// The anchor path ends at a type other than `DV_DATE_TIME` or `DV_DATE`.
    #[error("the anchor path ends at {0}")]
    AnchorType(String),
    /// The bound paths of an `OBSERVATION` do not all name one events node.
    #[error("{0:?} does not name the events node the other paths name")]
    EventsNodes(String),
}

/// A requirement refused at load, with the JSON pointer of what refused it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {fault}")]
pub struct RequirementError {
    path: String,
    #[source]
    fault: Fault,
}

impl RequirementError {
    fn new(path: String, fault: impl Into<Fault>) -> Self {
        Self {
            path,
            fault: fault.into(),
        }
    }

    /// Returns the JSON pointer of the refused member.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns why it is refused.
    #[must_use]
    pub fn fault(&self) -> &Fault {
        &self.fault
    }
}

/// One element a row reads, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    name: String,
    path: String,
    rm_type: String,
}

impl Element {
    /// Returns the feature name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the archetype path from the entry root.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns the RM type of the value.
    #[must_use]
    pub fn rm_type(&self) -> &str {
        &self.rm_type
    }
}

/// What one order key sorts by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderTerm {
    /// The element at this index of [`CompiledRequirement::elements`].
    Element(usize),
    /// The row's anchor time.
    AnchorTime,
}

/// One order key, checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderKey {
    /// What it sorts by.
    pub term: OrderTerm,
    /// Whether the greatest comes first.
    pub descending: bool,
}

/// How many rows a requirement's value holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cardinality {
    /// One row.
    One,
    /// A list of rows.
    Many,
}

/// How one row is chosen from several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reduction {
    /// The greatest anchor time.
    Latest,
    /// The least anchor time.
    Earliest,
    /// The first in order.
    First,
}

/// A requirement's window, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    anchor_path: Option<String>,
    start: Option<Duration>,
    end: Option<Duration>,
}

impl Window {
    /// Returns the path that replaces the default anchor, when one is given.
    #[must_use]
    pub fn anchor_path(&self) -> Option<&str> {
        self.anchor_path.as_deref()
    }

    /// Returns the bounds at `now`: the lower one, `None` when unbounded,
    /// and the upper one (master05, "Windows and currency").
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRange`] when a bound leaves the range of a date-time.
    pub fn bounds(
        &self,
        now: &ZonedDateTime,
    ) -> Result<(Option<ZonedDateTime>, ZonedDateTime), OutOfRange> {
        let lower = self
            .start
            .as_ref()
            .map(|start| temporal::plus(now, start))
            .transpose()?;
        let upper = match &self.end {
            Some(end) => temporal::plus(now, end)?,
            None => now.clone(),
        };
        Ok((lower, upper))
    }
}

/// The time predicate of master06 "The time predicate": which bounds it
/// compares, on which anchor path, and to which precision its lower
/// literal is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimePredicate {
    root: &'static str,
    path: String,
    lower: bool,
    upper: bool,
    day: bool,
}

impl TimePredicate {
    /// Returns the variable the anchor path starts at: `c`, `e` or `v`.
    #[must_use]
    pub fn root(&self) -> &'static str {
        self.root
    }

    /// Returns the anchor's `value` path from [`Self::root`], with no
    /// leading slash.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns whether the lower bound is compared.
    #[must_use]
    pub fn lower(&self) -> bool {
        self.lower
    }

    /// Returns whether the upper bound is compared.
    #[must_use]
    pub fn upper(&self) -> bool {
        self.upper
    }

    /// Returns whether the lower literal is written to the day, the
    /// templates constraining the anchor to at least a full date.
    #[must_use]
    pub fn day(&self) -> bool {
        self.day
    }

    /// Returns the literals at `now` for a requirement with `window` and
    /// `currency`: `>= 'l'` and `< 'u'`, each `None` when it is not compared.
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRange`] when a bound leaves the range of a date-time.
    pub fn literals_at(
        &self,
        window: Option<&Window>,
        currency: Option<&Duration>,
        now: &ZonedDateTime,
    ) -> Result<(Option<String>, Option<String>), OutOfRange> {
        let bounds = window.map(|window| window.bounds(now)).transpose()?;
        let stale = currency
            .map(|currency| temporal::minus(now, currency))
            .transpose()?;
        let lower = match (bounds.as_ref().and_then(|(lower, _)| lower.as_ref()), stale) {
            (Some(lower), Some(stale)) => Some(lower.clone().max(stale)),
            (lower, stale) => lower.cloned().or(stale),
        };
        let upper = bounds.map(|(_, upper)| upper).filter(|_| self.upper);
        literals(
            lower.filter(|_| self.lower).as_ref(),
            upper.as_ref(),
            self.day,
        )
    }
}

/// The time predicate's literals for the bounds `lower` (`L`) and `upper`
/// (`U`): `minus(L, P2D)` in UTC to the day when `day`, else to the year,
/// and `plus(U, P2D)` in UTC to the day (master06, "The time predicate").
///
/// # Errors
///
/// Returns [`OutOfRange`] when a literal leaves the range of a date.
pub fn literals(
    lower: Option<&ZonedDateTime>,
    upper: Option<&ZonedDateTime>,
    day: bool,
) -> Result<(Option<String>, Option<String>), OutOfRange> {
    let utc_day = |t: &ZonedDateTime, days: i64| {
        t.timestamp()
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .date()
            .checked_add(jiff::Span::new().days(days))
            .map_err(OutOfRange::from)
    };
    let from = lower
        .map(|lower| {
            utc_day(lower, -2).map(|date| {
                date.strftime(if day { "%Y-%m-%d" } else { "%Y" })
                    .to_string()
            })
        })
        .transpose()?;
    let before = upper
        .map(|upper| utc_day(upper, 2).map(|date| date.strftime("%Y-%m-%d").to_string()))
        .transpose()?;
    Ok((from, before))
}

/// A requirement checked at load, with its compiled AQL query.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledRequirement {
    name: String,
    path: String,
    reader: Reader,
    rm_class: String,
    archetype_id: String,
    template_id: Option<String>,
    elements: Vec<Element>,
    selection: Vec<String>,
    window: Option<Window>,
    currency: Option<Duration>,
    order: Vec<OrderKey>,
    cardinality: Cardinality,
    reduction: Option<Reduction>,
    events: Option<String>,
    time: Option<TimePredicate>,
    query: SelectQuery,
    aql: String,
}

impl CompiledRequirement {
    /// Checks `requirement`, found at the JSON pointer `path` of its
    /// artefact, as `reader` reads it against the RM release `rm` and the
    /// deployment's `templates`, and compiles its query.
    ///
    /// # Errors
    ///
    /// Returns a [`RequirementError`] naming the member the CDS draft
    /// (master06, "Classes") or, for [`Reader::Watch`], the PROC draft
    /// ("Data requirements and change detection") refuses.
    pub fn compile(
        requirement: &DataRequirement,
        reader: Reader,
        rm: Generation,
        templates: &Templates,
        path: &str,
    ) -> Result<Self, RequirementError> {
        let at = |member: &str| format!("{path}/{member}");
        if reader == Reader::Watch {
            check::watched(requirement, path)?;
        }
        let archetype = ArchetypeId::from_str(&requirement.archetype_id).map_err(|source| {
            RequirementError::new(at("archetype_id"), Fault::ArchetypeId(source))
        })?;
        let rm_class = archetype.rm_entity().to_owned();
        if !ENTRY_CLASSES.contains(&rm_class.as_str()) {
            return Err(RequirementError::new(
                at("archetype_id"),
                Fault::EntryClass(rm_class),
            ));
        }
        let elements = check::elements(requirement, rm, path)?;
        let window = check::window(requirement, path)?;
        let currency = check::currency(requirement, path)?;
        let order = check::order(requirement, &elements, rm, path)?;
        let cardinality = match &requirement.cardinality {
            CardinalityKind::One => Cardinality::One,
            CardinalityKind::Many => Cardinality::Many,
            CardinalityKind::Other(value) => {
                return Err(RequirementError::new(
                    at("cardinality"),
                    Fault::Enumeration(value.clone()),
                ));
            }
        };
        let reduction = requirement
            .reduction
            .as_ref()
            .map(|reduction| match reduction {
                ReductionKind::Latest => Ok(Reduction::Latest),
                ReductionKind::Earliest => Ok(Reduction::Earliest),
                ReductionKind::First if order.is_empty() => Err(RequirementError::new(
                    at("reduction"),
                    Fault::FirstNeedsOrder,
                )),
                ReductionKind::First => Ok(Reduction::First),
                ReductionKind::Other(value) => Err(RequirementError::new(
                    at("reduction"),
                    Fault::Enumeration(value.clone()),
                )),
            })
            .transpose()?;
        let checked = definition::check(requirement, &rm_class, &elements, templates, rm, path)?;
        let events = checked.events;
        let time = (reader == Reader::Retrieve)
            .then(|| {
                time_predicate(
                    &rm_class,
                    window.as_ref(),
                    currency.as_ref(),
                    events.as_deref(),
                )
            })
            .flatten()
            .map(|time| TimePredicate {
                day: checked.anchor_full_date,
                ..time
            });
        let query = query::build(
            &rm_class,
            &requirement.archetype_id,
            requirement.template_id.as_deref(),
            (time.as_ref(), events.as_deref()),
        );
        let aql = openehr_query::printer::to_aql(&query, None);
        Ok(Self {
            name: requirement.name.clone(),
            path: path.to_owned(),
            reader,
            rm_class,
            archetype_id: requirement.archetype_id.clone(),
            template_id: requirement.template_id.clone(),
            elements,
            selection: requirement.selection.clone().unwrap_or_default(),
            window,
            currency,
            order,
            cardinality,
            reduction,
            events,
            time,
            query,
            aql,
        })
    }

    /// Checks and compiles every requirement of one list, found at the JSON
    /// pointer `path`, refusing a name an earlier requirement took.
    ///
    /// # Errors
    ///
    /// Returns the first [`RequirementError`] of
    /// [`CompiledRequirement::compile`], or [`Fault::DuplicateRequirement`].
    pub fn compile_all(
        requirements: &[DataRequirement],
        reader: Reader,
        rm: Generation,
        templates: &Templates,
        path: &str,
    ) -> Result<Vec<Self>, RequirementError> {
        let mut names = BTreeSet::new();
        requirements
            .iter()
            .enumerate()
            .map(|(index, requirement)| {
                let at = format!("{path}/{index}");
                if !names.insert(requirement.name.as_str()) {
                    return Err(RequirementError::new(
                        format!("{at}/name"),
                        Fault::DuplicateRequirement(requirement.name.clone()),
                    ));
                }
                Self::compile(requirement, reader, rm, templates, &at)
            })
            .collect()
    }

    /// Returns the requirement's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns who reads it.
    #[must_use]
    pub fn reader(&self) -> Reader {
        self.reader
    }

    /// Returns the RM class the archetype identifier names.
    #[must_use]
    pub fn rm_class(&self) -> &str {
        &self.rm_class
    }

    /// Returns the archetype identifier of the entries.
    #[must_use]
    pub fn archetype_id(&self) -> &str {
        &self.archetype_id
    }

    /// Returns the template the compositions conform to, when one is named.
    #[must_use]
    pub fn template_id(&self) -> Option<&str> {
        self.template_id.as_deref()
    }

    /// Returns the elements each row reads.
    #[must_use]
    pub fn elements(&self) -> &[Element] {
        &self.elements
    }

    /// Returns the selection expressions, as written.
    #[must_use]
    pub fn selection(&self) -> &[String] {
        &self.selection
    }

    /// Returns the window, when one is given.
    #[must_use]
    pub fn window(&self) -> Option<&Window> {
        self.window.as_ref()
    }

    /// Returns the currency, when one is given.
    #[must_use]
    pub fn currency(&self) -> Option<&Duration> {
        self.currency.as_ref()
    }

    /// Returns the order keys.
    #[must_use]
    pub fn order(&self) -> &[OrderKey] {
        &self.order
    }

    /// Returns the cardinality.
    #[must_use]
    pub fn cardinality(&self) -> Cardinality {
        self.cardinality
    }

    /// Returns the reduction, when one is given.
    #[must_use]
    pub fn reduction(&self) -> Option<Reduction> {
        self.reduction
    }

    /// Returns the events node of an `OBSERVATION` requirement that gives one
    /// row per event, as the path from the entry root, such as
    /// `/data[at0001]/events[at0002]`; `None` for one row per entry.
    #[must_use]
    pub fn events(&self) -> Option<&str> {
        self.events.as_deref()
    }

    /// Returns the compiled query as an `openehr-query` tree.
    #[must_use]
    pub fn query(&self) -> &SelectQuery {
        &self.query
    }

    /// Returns the compiled query as `openehr-query`'s canonical AQL text.
    #[must_use]
    pub fn aql(&self) -> &str {
        &self.aql
    }

    /// Returns the JSON pointer of the requirement in its artefact.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns the stored query a deployment registers for the requirement
    /// of the artefact whose content hash is `artefact_hash`: the compiled
    /// AQL under the name [`Query::derived`] gives its path.
    #[must_use]
    pub fn stored_query(&self, artefact_hash: &[u8; 32]) -> StoredQuery {
        StoredQuery::new(Query::derived(artefact_hash, &self.path), self.aql.clone())
    }

    /// Returns the time predicate compiled into the query, when the
    /// requirement has a window or a currency.
    #[must_use]
    pub fn time(&self) -> Option<&TimePredicate> {
        self.time.as_ref()
    }

    /// Returns the request that runs the requirement's stored query, as a
    /// deployment of the artefact `artefact_hash` registered it, for the
    /// EHR `ehr` at the instant `now`, the time predicate's literals among
    /// its parameters.
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRange`] when a window bound leaves the range of a
    /// date-time.
    pub fn request(
        &self,
        artefact_hash: &[u8; 32],
        ehr: &EhrId,
        now: &ZonedDateTime,
    ) -> Result<QueryRequest, OutOfRange> {
        let mut request = QueryRequest::new(Query::derived(artefact_hash, &self.path));
        request.ehr = Some(ehr.clone());
        request.parameters.insert(
            EHR_PARAMETER.to_owned(),
            Parameter::Text(ehr.as_str().to_owned()),
        );
        if let Some(time) = &self.time {
            let (from, before) =
                time.literals_at(self.window.as_ref(), self.currency.as_ref(), now)?;
            for (name, literal) in [(FROM_PARAMETER, from), (BEFORE_PARAMETER, before)] {
                if let Some(literal) = literal {
                    request
                        .parameters
                        .insert(name.to_owned(), Parameter::Text(literal));
                }
            }
        }
        Ok(request)
    }

    /// Returns the requirement's compiled query and window bounds at `now`
    /// for the module `module`, the deployer's view of master06 "The
    /// compiled query".
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRange`] when a window bound leaves the range of a
    /// date-time.
    pub fn readout(
        &self,
        module: ModuleId,
        now: &ZonedDateTime,
    ) -> Result<DataRequirementReadout, OutOfRange> {
        let iso = |t: &ZonedDateTime| {
            Box::new(Iso8601DateTime {
                value: t.timestamp().display_with_offset(t.offset()).to_string(),
            })
        };
        let (lower, upper) = match &self.window {
            Some(window) => {
                let (lower, upper) = window.bounds(now)?;
                (lower.as_ref().map(iso), Some(iso(&upper)))
            }
            None => (None, None),
        };
        Ok(DataRequirementReadout {
            module,
            requirement: self.name.clone(),
            query: self.aql.clone(),
            window_lower: lower,
            window_upper: upper,
        })
    }
}

/// The time predicate of a requirement of `rm_class` with `window` and
/// `currency`, its rows per event when `events` names the events node, its
/// lower literal written to the year until the templates are checked.
fn time_predicate(
    rm_class: &str,
    window: Option<&Window>,
    currency: Option<&Duration>,
    events: Option<&str>,
) -> Option<TimePredicate> {
    let lower = window.is_some_and(|window| window.start.is_some()) || currency.is_some();
    let upper = window.is_some_and(|window| window.end.is_some());
    if !lower && !upper {
        return None;
    }
    let explicit = window.and_then(Window::anchor_path);
    // NOTE: no specification governs this: our own design; a path predicate other than a node code is never compiled, so the predicate is left out.
    if explicit.is_some_and(|anchor| {
        anchor
            .split('/')
            .filter_map(|segment| segment.split_once('[').map(|(_, rest)| rest))
            .any(|predicate| {
                !predicate
                    .strip_suffix(']')
                    .is_some_and(|code| code.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
            })
    }) {
        return None;
    }
    let (root, path) = match (explicit, events) {
        (Some(anchor), Some(events)) => match anchor.strip_prefix(events) {
            Some(rest) => ("v", rest.trim_start_matches('/').to_owned()),
            None => ("e", anchor.trim_start_matches('/').to_owned()),
        },
        (Some(anchor), None) => ("e", anchor.trim_start_matches('/').to_owned()),
        (None, Some(_)) => ("v", "time".to_owned()),
        (None, None) => match rm_class {
            "OBSERVATION" => ("e", "data/origin".to_owned()),
            "ACTION" => ("e", "time".to_owned()),
            _ => ("c", "context/start_time".to_owned()),
        },
    };
    Some(TimePredicate {
        root,
        path: format!("{path}/value"),
        lower,
        upper,
        day: false,
    })
}
