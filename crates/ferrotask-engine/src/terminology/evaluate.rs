// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One `is_a` or `!is_a`, answered for one tested value.
//!
//! A value is tested only against the codes bound under its own system, and
//! the result is true when any code answers true. A value in a terminology
//! the gt-code does not bind, or under a terminology id the mapping does not
//! name, gives unknown with no call. An uncoded or absent element makes no
//! call: a data-binding predicate drops its entry under `is_a` and `!is_a`
//! alike, and a `when` or pre-condition reads unknown. A failed call is a
//! typed failure, never false (`docs/architecture.md` sections 5.4 and 6.3).

use std::collections::BTreeMap;

use crate::terminology::TerminologyPort;
use crate::terminology::compile::{BoundCode, CompiledBindings};
use crate::terminology::mapping::LOCAL;

/// The element an `is_a` tests, as the CDR read gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tested<'a> {
    /// No element was read.
    Absent,
    /// A `DV_TEXT` with no `defining_code`.
    Uncoded,
    /// A coded term: its `defining_code`.
    Coded {
        /// `defining_code.terminology_id`.
        terminology_id: &'a str,
        /// `defining_code.code_string`.
        code: &'a str,
    },
}

/// Why an element was tested without a call: it names no concept.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    /// The element is a `DV_TEXT` with no `defining_code`.
    Uncoded,
    /// No element was read.
    Absent,
}

/// Why a coded value's `is_a` is unknown.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Unknown {
    /// The mapping does not name the value's terminology id.
    UnmappedTerminology {
        /// The value's terminology id.
        terminology_id: String,
    },
    /// The gt-code binds nothing in the value's terminology.
    NoBinding {
        /// The value's terminology id.
        terminology_id: String,
    },
}

/// What one `is_a` found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The value is the bound concept or below it.
    True,
    /// Every code bound in the value's system answered no.
    False,
    /// The value could not be tested against the bindings.
    Unknown(Unknown),
    /// The element names no concept; no call was made.
    Missing(Missing),
}

/// The operation a failed call was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// `CodeSystem/$subsumes`.
    Subsumes,
    /// `ValueSet/$validate-code`.
    ValidateCode,
    /// `ConceptMap/$translate`.
    Translate,
}

/// An `is_a` whose answer rests on a call that failed.
///
/// The display names the operation and the system or value set, never the
/// tested value.
#[derive(Debug, thiserror::Error)]
#[error("the terminology call {operation:?} against {target} failed")]
pub struct IsAError<E: std::error::Error + 'static> {
    operation: Operation,
    target: String,
    #[source]
    source: E,
}

impl<E: std::error::Error + 'static> IsAError<E> {
    /// Returns the operation that failed.
    #[must_use]
    pub fn operation(&self) -> Operation {
        self.operation
    }

    /// Returns the system or value set the call named.
    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Returns the failed call.
    #[must_use]
    pub fn call(&self) -> &E {
        &self.source
    }
}

/// Answers `value is_a gt_code` against the compiled bindings.
///
/// # Errors
///
/// Returns [`IsAError`] when no code answered true and a call failed.
pub async fn is_a<P: TerminologyPort + Sync>(
    bindings: &CompiledBindings,
    gt_code: &str,
    value: Tested<'_>,
    port: &P,
) -> Result<Answer, IsAError<P::Error>> {
    let (terminology_id, code) = match value {
        Tested::Absent => return Ok(Answer::Missing(Missing::Absent)),
        Tested::Uncoded => return Ok(Answer::Missing(Missing::Uncoded)),
        Tested::Coded {
            terminology_id,
            code,
        } => (terminology_id, code),
    };
    let systems = bindings.systems_of(gt_code);
    if terminology_id == LOCAL {
        let bound = systems
            .and_then(|systems| systems.get(LOCAL))
            .is_some_and(|codes| {
                codes
                    .iter()
                    .any(|c| matches!(c, BoundCode::Code { code: b, .. } if b == code))
            });
        return Ok(if bound || code == gt_code {
            Answer::True
        } else {
            Answer::False
        });
    }
    let Some(system) = bindings.mapping().system(terminology_id) else {
        return Ok(Answer::Unknown(Unknown::UnmappedTerminology {
            terminology_id: terminology_id.to_owned(),
        }));
    };
    let no_binding = || {
        Answer::Unknown(Unknown::NoBinding {
            terminology_id: terminology_id.to_owned(),
        })
    };
    if let Some(codes) = systems.and_then(|systems| systems.get(system)) {
        return any_of(codes, system, code, port).await;
    }
    if !bindings.translates() {
        return Ok(no_binding());
    }
    let Some(systems) = systems else {
        return Ok(no_binding());
    };
    translated(systems, system, code, port)
        .await
        .map(|answer| answer.unwrap_or_else(no_binding))
}

/// Answers a value translated into each bound system, `None` when no
/// translation exists.
async fn translated<P: TerminologyPort + Sync>(
    systems: &BTreeMap<String, Vec<BoundCode>>,
    system: &str,
    code: &str,
    port: &P,
) -> Result<Option<Answer>, IsAError<P::Error>> {
    let mut answered = false;
    let mut failure = None;
    for (target, codes) in systems
        .iter()
        .filter(|(target, _)| target.as_str() != LOCAL)
    {
        let translations = match port.translate(system, code, target).await {
            Ok(translations) => translations,
            Err(source) => {
                failure.get_or_insert(IsAError {
                    operation: Operation::Translate,
                    target: target.clone(),
                    source,
                });
                continue;
            }
        };
        for translation in translations {
            match any_of(codes, target, &translation, port).await {
                Ok(Answer::True) => return Ok(Some(Answer::True)),
                Ok(_) => answered = true,
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(answered.then_some(Answer::False)),
    }
}

/// Asks each code bound in `system` about `code`: true when any answers
/// true, a failure when none does and a call failed, otherwise false.
async fn any_of<P: TerminologyPort + Sync>(
    codes: &[BoundCode],
    system: &str,
    code: &str,
    port: &P,
) -> Result<Answer, IsAError<P::Error>> {
    let mut failure = None;
    for bound in codes {
        let answer = match bound {
            BoundCode::Code { code: bound, .. } => port
                .subsumes(system, bound, code)
                .await
                .map(super::Subsumption::is_a)
                .map_err(|source| (Operation::Subsumes, system, source)),
            BoundCode::ImplicitValueSet(url) | BoundCode::ValueSet(url) => port
                .validate_code(url, system, code)
                .await
                .map_err(|source| (Operation::ValidateCode, url.as_str(), source)),
        };
        match answer {
            Ok(true) => return Ok(Answer::True),
            Ok(false) => {}
            Err((operation, target, source)) => {
                failure.get_or_insert(IsAError {
                    operation,
                    target: target.to_owned(),
                    source,
                });
            }
        }
    }
    failure.map_or(Ok(Answer::False), Err)
}

/// What an `is_a` or `!is_a` in a data-binding predicate does to one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// The predicate holds: the entry is kept.
    Kept,
    /// The predicate does not hold: the entry is dropped.
    Dropped,
    /// The tested element names no concept: the entry is dropped under
    /// `is_a` and `!is_a` alike, recorded and counted.
    Excluded(Missing),
    /// The entry could not be tested: no entry is kept as a match and the
    /// bound variable is unknown.
    Unknown(Unknown),
}

/// Applies an `is_a` (or with `negated`, an `!is_a`) predicate to one entry.
///
/// # Errors
///
/// Returns [`IsAError`] when the answer rests on a failed call.
pub async fn predicate<P: TerminologyPort + Sync>(
    bindings: &CompiledBindings,
    gt_code: &str,
    negated: bool,
    value: Tested<'_>,
    port: &P,
) -> Result<Selection, IsAError<P::Error>> {
    Ok(match is_a(bindings, gt_code, value, port).await? {
        Answer::True if !negated => Selection::Kept,
        Answer::False if negated => Selection::Kept,
        Answer::True | Answer::False => Selection::Dropped,
        Answer::Unknown(unknown) => Selection::Unknown(unknown),
        Answer::Missing(missing) => Selection::Excluded(missing),
    })
}

/// The entries a data-binding predicate selected, by their index in the
/// read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selected {
    kept: Vec<usize>,
    dropped: Vec<usize>,
    excluded: Vec<(usize, Missing)>,
    unknown: Vec<(usize, Unknown)>,
}

impl Selected {
    /// Returns the entries the predicate kept.
    #[must_use]
    pub fn kept(&self) -> &[usize] {
        &self.kept
    }

    /// Returns the entries the predicate answered false for.
    #[must_use]
    pub fn dropped(&self) -> &[usize] {
        &self.dropped
    }

    /// Returns the entries dropped because their element names no concept,
    /// each named in the decision record and counted.
    #[must_use]
    pub fn excluded(&self) -> &[(usize, Missing)] {
        &self.excluded
    }

    /// Returns the entries that could not be tested, each named in the
    /// decision record.
    #[must_use]
    pub fn unknown(&self) -> &[(usize, Unknown)] {
        &self.unknown
    }

    /// Returns whether the bound variable is unknown for this evaluation,
    /// `== null` of it included.
    #[must_use]
    pub fn is_unknown(&self) -> bool {
        !self.unknown.is_empty()
    }
}

/// Applies an `is_a` (or with `negated`, an `!is_a`) predicate to every
/// entry the binding's read returned, in read order.
///
/// # Errors
///
/// Returns [`IsAError`] for the first entry whose answer rests on a failed
/// call; a failed call fails the evaluation.
pub async fn select<P: TerminologyPort + Sync>(
    bindings: &CompiledBindings,
    gt_code: &str,
    negated: bool,
    values: &[Tested<'_>],
    port: &P,
) -> Result<Selected, IsAError<P::Error>> {
    let mut selected = Selected::default();
    for (index, value) in values.iter().enumerate() {
        match predicate(bindings, gt_code, negated, *value, port).await? {
            Selection::Kept => selected.kept.push(index),
            Selection::Dropped => selected.dropped.push(index),
            Selection::Excluded(missing) => selected.excluded.push((index, missing)),
            Selection::Unknown(unknown) => selected.unknown.push((index, unknown)),
        }
    }
    Ok(selected)
}

/// A three-valued truth, Kleene's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Truth {
    /// True.
    True,
    /// False.
    False,
    /// Unknown: at a rule or a pre-condition, not satisfied.
    Unknown,
}

/// Why a condition's `is_a` read unknown, for the decision record and the
/// metrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// The element names no concept.
    Missing(Missing),
    /// The coded value could not be tested.
    Unknown(Unknown),
}

/// Evaluates an `is_a` (or with `negated`, an `!is_a`) in a `when` or a
/// pre-condition.
///
/// The truth is unknown, with its [`Note`], for an uncoded or absent element
/// and for a value that could not be tested.
///
/// # Errors
///
/// Returns [`IsAError`] when the answer rests on a failed call.
pub async fn condition<P: TerminologyPort + Sync>(
    bindings: &CompiledBindings,
    gt_code: &str,
    negated: bool,
    value: Tested<'_>,
    port: &P,
) -> Result<(Truth, Option<Note>), IsAError<P::Error>> {
    Ok(match is_a(bindings, gt_code, value, port).await? {
        Answer::True if !negated => (Truth::True, None),
        Answer::False if negated => (Truth::True, None),
        Answer::True | Answer::False => (Truth::False, None),
        Answer::Unknown(unknown) => (Truth::Unknown, Some(Note::Unknown(unknown))),
        Answer::Missing(missing) => (Truth::Unknown, Some(Note::Missing(missing))),
    })
}

/// The counts of section 25.7 an evaluation adds to: values under a
/// terminology id the mapping does not name, per id, and entries an `is_a`
/// found uncoded or absent, per artefact and binding.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    unmapped: BTreeMap<String, u64>,
    missing: BTreeMap<(String, String, Missing), u64>,
}

impl Tally {
    /// Counts what `note` says, for the binding `binding` of `artefact`.
    pub fn count(&mut self, artefact: &str, binding: &str, note: &Note) {
        match note {
            Note::Unknown(Unknown::UnmappedTerminology { terminology_id }) => {
                *self.unmapped.entry(terminology_id.clone()).or_default() += 1;
            }
            Note::Unknown(Unknown::NoBinding { .. }) => {}
            Note::Missing(missing) => {
                *self
                    .missing
                    .entry((artefact.to_owned(), binding.to_owned(), *missing))
                    .or_default() += 1;
            }
        }
    }

    /// Counts every entry a predicate excluded or could not test.
    pub fn count_selected(&mut self, artefact: &str, binding: &str, selected: &Selected) {
        for (_, missing) in &selected.excluded {
            self.count(artefact, binding, &Note::Missing(*missing));
        }
        for (_, unknown) in &selected.unknown {
            self.count(artefact, binding, &Note::Unknown(unknown.clone()));
        }
    }

    /// Returns how many values carried the unmapped terminology id `id`.
    #[must_use]
    pub fn unmapped(&self, id: &str) -> u64 {
        self.unmapped.get(id).copied().unwrap_or_default()
    }

    /// Returns how many entries of `binding` in `artefact` were `missing`.
    #[must_use]
    pub fn missing(&self, artefact: &str, binding: &str, missing: Missing) -> u64 {
        self.missing
            .get(&(artefact.to_owned(), binding.to_owned(), missing))
            .copied()
            .unwrap_or_default()
    }
}
