// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Evaluating a compiled guideline for one subject at one instant
//! (`docs/architecture.md` section 6).
//!
//! The steps of section 6.1 run in order: bind the inputs through the
//! [`DataPort`], gate on the pre-conditions (GDL2 §4.3.2), run the default
//! actions, run the rules once each by priority, and collect the outputs and
//! the renderings. The core reads no clock: `$currentDateTime` is the
//! instant the caller passes in. Every evaluation returns its decision
//! record (section 8.4), and an output whose value is unknown is named
//! there and never handed on as a value.

mod bind;
mod run;
pub(crate) mod value;

use crate::halt::{Halted, Halts};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;

use jiff::ZonedDateTime;
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::data_types::text::dv_coded_text::DvCodedText;

use crate::decision::digest::KeyRing;
use crate::decision::{
    Actor, ArtefactRef, Automation, Cause, DecisionRecord, InputState, Outcome, Output,
    OutputValue, Reason, RuleOutcome, Snapshots, TerminologyNote,
};
use crate::gdl2::evaluate::bind::{Bound, Inputs, Reading};
use crate::gdl2::evaluate::run::{Env, Stop, assemble};
use crate::gdl2::program::{Expr, Origin, Program, ReadPlan, Segment, Statement};
use crate::gdl2::types::{Attribute, RmType};
use crate::terminology::TerminologyPort;
use crate::terminology::evaluate::{IsAError, Note, Tally, Truth};

/// A failure the text leaves no value for: never a saturated or zero value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Failure {
    /// `round` of a NaN, an infinity or a value outside a 64-bit integer
    /// (GDL2 §5.3.2.7; our own design for the case the text leaves open).
    #[error("round has no 64-bit integer result for its operand")]
    Round,
    /// A `.precision` rounding with a negative precision, or of a magnitude
    /// no decimal of 28 digits holds.
    #[error("the precision rounding has no result")]
    Precision,
    /// Integer arithmetic outside a 64-bit integer.
    #[error("the integer arithmetic overflows")]
    Overflow,
}

/// One element of one entry as the CDR read gave it. Its `Debug` rendering
/// names no value.
#[derive(Clone, PartialEq)]
pub struct ElementValue {
    /// The element's value, `None` when the element holds none.
    pub value: Option<DataValue>,
    /// The element's `null_flavor`.
    pub null_flavor: Option<DvCodedText>,
    /// The canonical JSON of what was read, which the record digests.
    pub canonical: Vec<u8>,
}

impl fmt::Debug for ElementValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ElementValue").finish_non_exhaustive()
    }
}

/// One entry a binding's read returned: its composition version and the
/// elements at the paths the read selected.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The composition version uid.
    pub composition_version_uid: String,
    /// The element at each selected path; a path with no element is absent.
    pub elements: BTreeMap<String, ElementValue>,
}

/// What a binding's read returned.
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    /// The entries, with the plan's filter applied.
    Entries(Vec<Entry>),
    /// The CDR answered `404` for the EHR: the inputs are absent (9.1).
    NotAvailable,
    /// An earlier member of a guideline set left the value unknown (6.5).
    Unknown,
}

/// The CDR reads an evaluation makes.
pub trait DataPort {
    /// A read that failed: every refusal other than the EHR's `404`.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Reads the entries of `plan` for the EHR `ehr_id`, applying the plan's
    /// filter and selecting its paths; the engine applies its `is_a` tests
    /// and its `max` or `min`.
    fn read(
        &self,
        ehr_id: &str,
        plan: &ReadPlan,
    ) -> impl Future<Output = Result<Read, Self::Error>> + Send;
}

/// One evaluation's inputs besides the ports.
#[derive(Debug, Clone)]
pub struct Evaluation<'a> {
    /// The compiled program.
    pub program: &'a Program,
    /// The artefact as the record names it.
    pub artefact: ArtefactRef,
    /// The subject's EHR id.
    pub ehr_id: &'a str,
    /// The evaluation instant, `$currentDateTime`.
    pub instant: &'a ZonedDateTime,
    /// The digest keys.
    pub keys: &'a KeyRing,
    /// Whether value snapshots are kept.
    pub snapshots: Snapshots,
    /// The automation class and grant.
    pub automation: Automation,
    /// Who the evaluation acts for.
    pub actor: Actor,
    /// The halts in force when it starts (section 25.10).
    pub halts: &'a Halts,
}

/// What one output came to. Its `Debug` rendering names no value.
#[derive(Clone, PartialEq)]
pub enum OutputData {
    /// A value, which may be committed, applied or sent.
    Known(Box<DataValue>),
    /// Unknown, never committed, applied or sent (section 6.3).
    Unknown {
        /// What made it unknown.
        because_of: Cause,
    },
}

impl fmt::Debug for OutputData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Known(_) => f.write_str("Known"),
            Self::Unknown { because_of } => write!(f, "Unknown({because_of:?})"),
        }
    }
}

/// One output element and what it came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Collected {
    /// The element's gt-code.
    pub element: String,
    /// The element's path.
    pub path: String,
    /// The value.
    pub data: OutputData,
}

/// One rendering of an output template, in the order made. Its `Debug`
/// rendering names no value.
#[derive(Clone, PartialEq)]
pub struct Rendering {
    /// The template's gt-code.
    pub template: String,
    /// The rendered object, or the binding that left a mention unknown, in
    /// which case it is never sent.
    pub text: Result<String, String>,
}

impl fmt::Debug for Rendering {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rendering")
            .field("template", &self.template)
            .field("known", &self.text.is_ok())
            .finish()
    }
}

/// What one evaluation returns.
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluated {
    /// Whether every pre-condition held (GDL2 §4.3.2).
    pub applies: bool,
    /// The outputs the guideline assigned, by binding and element order.
    pub outputs: Vec<Collected>,
    /// The renderings, in the order made.
    pub renderings: Vec<Rendering>,
    /// Whether each `INPUT` binding was read present, by gt-code.
    pub inputs: BTreeMap<String, InputState>,
    /// The decision record.
    pub record: DecisionRecord,
    /// The counts of section 25.7 the evaluation adds to.
    pub tally: Tally,
}

/// Why an evaluation has no result.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EvalError<D: std::error::Error + 'static, T: std::error::Error + 'static> {
    /// The artefact is halted, so the evaluation reads nothing (section
    /// 25.10).
    #[error(transparent)]
    Halted(#[from] Halted),
    /// A binding's read failed.
    #[error("the read of the binding {binding} failed")]
    Data {
        /// The binding's gt-code.
        binding: String,
        /// The failed read.
        #[source]
        source: D,
    },
    /// A terminology call failed (section 5.4).
    #[error(transparent)]
    Terminology(IsAError<T>),
    /// A predicate's selection named an entry its read did not return.
    #[error("the predicate selection of the binding {binding} does not match its read")]
    Selection {
        /// The binding's gt-code.
        binding: String,
        /// The mismatch.
        #[source]
        source: crate::decision::SelectionMismatch,
    },
    /// An expression has no value the text allows.
    #[error("{rule}: {failure}")]
    Failure {
        /// The rule's gt-code, `pre_conditions` or `default_actions`.
        rule: String,
        /// The failure.
        #[source]
        failure: Failure,
    },
}

/// Evaluates one compiled guideline.
///
/// # Errors
///
/// Returns [`EvalError::Halted`] for a halted artefact before anything is
/// read, and [`EvalError`] for a failed read, a failed terminology call, a
/// selection that does not match its read, or an expression with no value
/// the text allows.
pub async fn evaluate<D, T>(
    evaluation: Evaluation<'_>,
    data: &D,
    terminology: &T,
) -> Result<Evaluated, EvalError<D::Error, T::Error>>
where
    D: DataPort + Sync,
    T: TerminologyPort + Sync,
{
    evaluation.halts.admit(&evaluation.artefact.content_hash)?;
    let program = evaluation.program;
    let mut record = DecisionRecord::new(
        evaluation.artefact.clone(),
        evaluation.instant.clone(),
        evaluation.automation.clone(),
        evaluation.actor.clone(),
    );
    record
        .terminology_versions
        .insert(program.mapping_version().to_owned());
    let mut tally = Tally::default();
    let reading = Reading {
        program,
        ehr_id: evaluation.ehr_id,
        keys: evaluation.keys,
        snapshots: evaluation.snapshots,
    };
    let inputs: Inputs = bind::read(&reading, data, terminology, &mut record, &mut tally).await?;
    let mut env = Env::new(program, &inputs, evaluation.instant);
    let mut evaluated = Evaluated {
        applies: true,
        inputs: presence(program, &inputs),
        outputs: Vec::new(),
        renderings: Vec::new(),
        record,
        tally,
    };
    for (index, pre) in program.pre_conditions.iter().enumerate() {
        let name = format!("pre_conditions/{index}");
        let outcome = condition(&mut env, std::slice::from_ref(pre), &name, &mut evaluated)
            .map_err(|failure| EvalError::Failure {
                rule: "pre_conditions".to_owned(),
                failure,
            })?;
        if outcome != Outcome::Fired {
            evaluated.applies = false;
            record_skipped(&mut env, evaluation.ehr_id, &mut evaluated);
            return Ok(evaluated);
        }
    }
    for assign in &program.default_actions {
        env.assign(assign).map_err(|failure| EvalError::Failure {
            rule: "default_actions".to_owned(),
            failure,
        })?;
    }
    record_ambiguous(&mut env, "default_actions", &mut evaluated);
    for rule in &program.rules {
        let fail = |failure| EvalError::Failure {
            rule: rule.id.clone(),
            failure,
        };
        // NOTE: FerroTASK #48, GDL2 §5.2.2.3: a rule with no `when` fires in its
        // place, and an assertion that is not True raises nothing.
        let outcome = match &rule.when {
            None => {
                evaluated.record.rules.push(RuleOutcome {
                    rule: rule.id.clone(),
                    outcome: Outcome::Fired,
                    reason: Reason::NoCondition,
                });
                Outcome::Fired
            }
            Some(when) => condition(&mut env, when, &rule.id, &mut evaluated).map_err(fail)?,
        };
        if outcome != Outcome::Fired {
            continue;
        }
        env.fired.insert(rule.id.clone());
        for statement in &rule.then {
            match statement {
                Statement::Assign(assign) => env.assign(assign).map_err(fail)?,
                Statement::UseTemplate {
                    template,
                    assignments,
                } => {
                    let segments = template_segments(program, template);
                    let text = env.render(segments, assignments).map_err(fail)?;
                    evaluated.renderings.push(Rendering {
                        template: template.clone(),
                        text,
                    });
                }
            }
        }
        record_ambiguous(&mut env, &rule.id, &mut evaluated);
    }
    record_skipped(&mut env, evaluation.ehr_id, &mut evaluated);
    collect(&env, &evaluation, &mut evaluated).map_err(|failure| EvalError::Failure {
        rule: "outputs".to_owned(),
        failure,
    })?;
    Ok(evaluated)
}

/// Returns whether each `INPUT` binding was read present: an entry kept and
/// a value at every element path it names, in some kept entry.
fn presence(program: &Program, inputs: &Inputs) -> BTreeMap<String, InputState> {
    program
        .bindings
        .values()
        .filter(|binding| binding.input)
        .map(|binding| {
            let state = match inputs.bindings.get(&binding.id) {
                Some(Bound::Unknown) => InputState::Unknown,
                Some(Bound::Entries(entries))
                    if !entries.is_empty()
                        && binding.elements.values().all(|path| {
                            entries.iter().any(|entry| {
                                entry.elements.get(path).is_some_and(|e| e.value.is_some())
                            })
                        }) =>
                {
                    InputState::Present
                }
                _ => InputState::Absent,
            };
            (binding.id.clone(), state)
        })
        .collect()
}

/// Evaluates the assertions of one rule or pre-condition, combined with
/// Kleene's AND (GDL2 §4.3.3), and records the outcome.
fn condition(
    env: &mut Env<'_>,
    assertions: &[Expr],
    name: &str,
    evaluated: &mut Evaluated,
) -> Result<Outcome, Failure> {
    let mut false_at = None;
    let mut ambiguous = None;
    let mut unknown_at: Option<(usize, Vec<String>, Cause)> = None;
    for (index, assertion) in assertions.iter().enumerate() {
        env.reads.clear();
        env.notes.clear();
        let truth = env.truth(assertion);
        for note in std::mem::take(&mut env.notes) {
            evaluated
                .tally
                .count(&env.program.id, &note.binding, &note.note);
            let (unknown, missing) = match note.note {
                Note::Unknown(unknown) => (Some(unknown), None),
                Note::Missing(missing) => (None, Some(missing)),
            };
            evaluated.record.notes.push(TerminologyNote::Condition {
                rule: name.to_owned(),
                unknown,
                missing,
            });
        }
        match truth {
            Ok((Truth::True, _)) => {}
            Ok((Truth::False, _)) => {
                false_at.get_or_insert(index);
            }
            Ok((Truth::Unknown, cause)) => {
                unknown_at.get_or_insert_with(|| {
                    (
                        index,
                        env.reads.iter().cloned().collect(),
                        cause.unwrap_or(Cause::Incomparable),
                    )
                });
            }
            Err(Stop::Ambiguous { binding, entries }) => {
                ambiguous.get_or_insert((binding, entries));
            }
            Err(Stop::Fail(failure)) => return Err(failure),
        }
    }
    let (outcome, reason) = match (false_at, ambiguous, unknown_at) {
        (Some(assertion), _, _) => (Outcome::NotFired, Reason::False { assertion }),
        (None, Some((binding, entries)), _) => {
            (Outcome::Ambiguous, Reason::Ambiguous { binding, entries })
        }
        (None, None, Some((assertion, inputs, cause))) => (
            Outcome::Unknown,
            Reason::Unknown {
                assertion,
                inputs,
                cause,
            },
        ),
        (None, None, None) => (Outcome::Fired, Reason::Held),
    };
    evaluated.record.rules.push(RuleOutcome {
        rule: name.to_owned(),
        outcome,
        reason,
    });
    Ok(outcome)
}

/// Collects every assigned output element: its value, rounded to its
/// `.precision` as it leaves the evaluation (section 6.6), or unknown with
/// what made it so.
fn collect(
    env: &Env<'_>,
    evaluation: &Evaluation<'_>,
    evaluated: &mut Evaluated,
) -> Result<(), Failure> {
    let program = evaluation.program;
    for binding in program.bindings.values().filter(|b| !b.input) {
        for (element, path) in &binding.elements {
            let Some(slot) = env.slots.get(element) else {
                continue;
            };
            let types = output_types(program, element);
            let whole = match &slot.whole {
                Some(value) => value.clone(),
                None => assemble(slot, types, element),
            };
            let committed = match value::commit(&whole, types) {
                Some(data) => precise(data, slot.attributes.get(&Attribute::Precision))?,
                None => Err(whole.cause().unwrap_or(Cause::Binding {
                    binding: element.clone(),
                })),
            };
            let data = match committed {
                Ok(data) => data,
                Err(because_of) => {
                    evaluated.record.outputs.push(Output {
                        element: element.clone(),
                        path: path.clone(),
                        value: OutputValue::Unknown {
                            because_of: because_of.clone(),
                        },
                    });
                    evaluated.outputs.push(Collected {
                        element: element.clone(),
                        path: path.clone(),
                        data: OutputData::Unknown { because_of },
                    });
                    continue;
                }
            };
            let canonical = canonical_json(&data);
            evaluated.record.outputs.push(Output {
                element: element.clone(),
                path: path.clone(),
                value: OutputValue::Known {
                    digest: evaluation.keys.digest(&canonical),
                },
            });
            evaluated.outputs.push(Collected {
                element: element.clone(),
                path: path.clone(),
                data: OutputData::Known(Box::new(data)),
            });
        }
    }
    Ok(())
}

/// Returns the RM types of an output element.
#[expect(
    clippy::expect_used,
    reason = "every element of an OUTPUT binding is an output variable of the program"
)]
fn output_types<'p>(program: &'p Program, element: &str) -> &'p [RmType] {
    program
        .variables
        .get(element)
        .filter(|i| matches!(i.origin, Origin::Output { .. }))
        .map(|i| i.types.as_slice())
        .expect("an output element should be an output variable")
}

/// Returns the segments of a template a `use_template` names.
#[expect(
    clippy::expect_used,
    reason = "the compiler refuses a use_template that names no template"
)]
fn template_segments<'p>(program: &'p Program, template: &str) -> &'p [Segment] {
    program
        .templates
        .get(template)
        .map(|t| t.segments.as_slice())
        .expect("a use_template should name a template of the program")
}

/// The RM's `precision` that sets no limit.
const NO_LIMIT: i64 = -1;

/// Applies a quantity's precision as it leaves the evaluation: an assigned
/// `.precision`, else the quantity's own; -1 sets no limit, as in the RM.
/// An unknown `.precision` leaves the output unknown.
fn precise(
    data: DataValue,
    precision: Option<&value::Value>,
) -> Result<Result<DataValue, Cause>, Failure> {
    let DataValue::DvQuantity(mut quantity) = data else {
        return Ok(Ok(data));
    };
    let places = match precision {
        Some(value::Value::Integer(places)) => Some(*places),
        Some(other) => return Ok(Err(other.cause().unwrap_or(Cause::Incomparable))),
        None => quantity.precision.map(i64::from),
    };
    if let Some(places) = places.filter(|p| *p != NO_LIMIT) {
        quantity.magnitude = value::round_places(quantity.magnitude, places)?;
    }
    if let Some(places) = places {
        quantity.precision = i32::try_from(places).ok();
    }
    Ok(Ok(DataValue::DvQuantity(quantity)))
}

/// Returns the canonical JSON of an output value, which its digest keys.
#[expect(
    clippy::expect_used,
    reason = "a data value serialises with string keys only, so serde_json cannot fail on it"
)]
pub(crate) fn canonical_json(data: &DataValue) -> Vec<u8> {
    serde_json::to_vec(data).expect("a data value should serialise to JSON")
}

/// Records each repeated binding an assignment of `rule` read outside an
/// aggregate, with its entry count, as the rule's `then` outcome (6.4).
fn record_ambiguous(env: &mut Env<'_>, rule: &str, evaluated: &mut Evaluated) {
    for (binding, entries) in std::mem::take(&mut env.ambiguous) {
        evaluated.record.rules.push(RuleOutcome {
            rule: format!("{rule}/then"),
            outcome: Outcome::Ambiguous,
            reason: Reason::Ambiguous { binding, entries },
        });
    }
}

/// Records each entry an aggregate left out for an absent element (6.4).
fn record_skipped(env: &mut Env<'_>, ehr_id: &str, evaluated: &mut Evaluated) {
    for (binding, uid, path) in std::mem::take(&mut env.skipped) {
        evaluated.record.notes.push(TerminologyNote::Skipped {
            binding,
            entry: crate::decision::EntryRef {
                ehr_id: ehr_id.to_owned(),
                composition_version_uid: uid,
                path,
            },
        });
    }
}
