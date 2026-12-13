// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The terminology functions of CDS 3.0.0 draft master07.
//!
//! Each is one question to the deployment's FHIR terminology server at the
//! versions the module pins, through the [`TerminologyServer`] port its
//! caller injects.
//!
//! An evaluation is a pure function of its inputs and the answers, so it
//! asks nothing mid-expression: a run that meets a question it holds no
//! answer to treats the value as unknown and records the question, the
//! caller asks every recorded question, and the run repeats with the
//! answers until it records none.

use std::collections::BTreeMap;
use std::future::Future;

use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_cds::draft::cds_3_0::terminology::code_system_ref::CodeSystemRef;
use openehr_cds::draft::cds_3_0::terminology::value_set_ref::ValueSetRef;
use openehr_lang::v1_1::el::value::ElValue;

use crate::check::items;
use crate::evaluate::value::code_phrase;

/// A terminology function of master07.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Function {
    /// `in_value_set(c, vs)`: `ValueSet/$validate-code`.
    InValueSet,
    /// `subsumes(a, b)`: `CodeSystem/$subsumes`, true for `equivalent` or
    /// `subsumes`.
    Subsumes,
    /// `subsumed_by(a, b)`: `CodeSystem/$subsumes`, true for `equivalent`
    /// or `subsumed-by`.
    SubsumedBy,
    /// `equivalent(a, b)`: `CodeSystem/$subsumes`, true for `equivalent`.
    Equivalent,
}

/// A code with the code system reference it is in.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Coding {
    /// The name of the code system reference.
    pub reference: String,
    /// The code system's canonical URI.
    pub system: String,
    /// The code system version the module pins.
    pub version: Option<String>,
    /// The code.
    pub code: String,
}

impl std::fmt::Debug for Coding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Coding")
            .field("reference", &self.reference)
            .field("system", &self.system)
            .finish_non_exhaustive()
    }
}

/// A value set reference as the module pins it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ValueSet {
    /// The reference's name, which `in_value_set` takes.
    pub name: String,
    /// The canonical or implicit URL.
    pub url: String,
    /// The value set version.
    pub version: Option<String>,
}

/// One question an evaluation asks the terminology server.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Question {
    /// The function asked.
    pub function: Function,
    /// The first code.
    pub code_a: Coding,
    /// The second code of `subsumes`, `subsumed_by` and `equivalent`.
    pub code_b: Option<Coding>,
    /// The value set of `in_value_set`.
    pub value_set: Option<ValueSet>,
}

impl Question {
    /// Returns the name of the reference whose version answers: the value
    /// set's for `in_value_set`, else the code system's (master10,
    /// `TERMINOLOGY_ANSWER.reference`).
    #[must_use]
    pub fn reference(&self) -> &str {
        self.value_set
            .as_ref()
            .map_or(self.code_a.reference.as_str(), |set| set.name.as_str())
    }
}

/// What the server answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The function's result.
    pub holds: bool,
    /// The version the server reported answering with.
    pub version: String,
}

/// The FHIR terminology server as an evaluation asks it (master07).
///
/// An implementation maps each [`Question`] onto its FHIR R4 operation
/// with the versions it carries, reads `$validate-code`'s `result` by the
/// "Not a member" rule and `$subsumes`'s `outcome` by the function's table
/// row, and fails, never answers `False`, on every other response.
pub trait TerminologyServer {
    /// A question the server did not answer.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Asks `question`.
    fn ask(&self, question: &Question) -> impl Future<Output = Result<Answer, Self::Error>> + Send;
}

/// What a code argument names (master07, "Outcomes the functions share").
pub(crate) enum Code {
    /// A code in a referenced code system.
    Coded(Coding),
    /// A coded value whose `terminology_id` matches no code system
    /// reference: unknown, with the identifier recorded.
    Unmatched(String),
    /// A `DV_TEXT` with no `defining_code`: absent.
    Uncoded,
}

/// Reads a code argument: a `#name` code reference of the module, or a
/// `DV_CODED_TEXT` or `CODE_PHRASE` through its `defining_code`.
pub(crate) fn code(module: &DecisionModule, value: &ElValue) -> Option<Code> {
    let systems = items(&module.terminology.code_systems);
    let coding = |system: &CodeSystemRef, code: &str| Coding {
        reference: system.name.clone(),
        system: system.system.clone(),
        version: system.version.clone(),
        code: code.to_owned(),
    };
    match value {
        ElValue::TerminologyCode(name) => {
            let name = name.trim_start_matches('#');
            let reference = items(&module.terminology.codes)
                .iter()
                .find(|c| c.name == name)?;
            let system = systems.iter().find(|s| s.name == reference.system)?;
            Some(Code::Coded(coding(system, &reference.code)))
        }
        ElValue::Object(object) if object.type_name() == "DV_TEXT" => Some(Code::Uncoded),
        ElValue::Object(_) => {
            let (terminology, code) = code_phrase(value)?;
            Some(
                // NOTE: a CODE_PHRASE names its system by an `openehr_ids` value or, for a system with none, by its canonical URI, the form a value is written in (FerroTASK's own design).
                match systems.iter().find(|s| {
                    items(&s.openehr_ids).iter().any(|id| id == terminology)
                        || (items(&s.openehr_ids).is_empty() && s.system == terminology)
                }) {
                    Some(system) => Code::Coded(coding(system, code)),
                    None => Code::Unmatched(terminology.to_owned()),
                },
            )
        }
        _ => None,
    }
}

/// Returns the value set reference the module names `name`.
pub(crate) fn value_set(module: &DecisionModule, name: &str) -> Option<ValueSet> {
    items(&module.terminology.value_sets)
        .iter()
        .find(|set: &&ValueSetRef| set.name == name)
        .map(|set| ValueSet {
            name: set.name.clone(),
            url: set.url.clone(),
            version: set.version.clone(),
        })
}

/// The answers an evaluation holds, and the questions it met without one.
#[derive(Debug, Default)]
pub(crate) struct Answers {
    answered: BTreeMap<Question, Answer>,
}

impl Answers {
    /// Returns the answer to `question`, if it was asked.
    pub(crate) fn get(&self, question: &Question) -> Option<&Answer> {
        self.answered.get(question)
    }

    /// Records the answer to `question`.
    pub(crate) fn insert(&mut self, question: Question, answer: Answer) {
        self.answered.insert(question, answer);
    }
}
