// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A module's own test cases (CDS 3.0.0 draft master11).
//!
//! Each case is evaluated at its instant and zone over its compositions,
//! with its terminology answers as the server, and compared with its
//! expectations by master11's comparison rules. [`report`] answers the
//! evaluation service's `run_tests` (master10) with the `TEST_REPORT` of
//! every case.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use ferrotask_engine::automation::unattended;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId;
use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_cds::draft::cds_3_0::test::fixture_answer::FixtureAnswer;
use openehr_cds::draft::cds_3_0::test::terminology_fixture::TerminologyFixture;
use openehr_cds::draft::cds_3_0::test::terminology_function::TerminologyFunction;
use openehr_cds::draft::cds_3_0::test::test_case::TestCase;
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};
use uuid::Uuid;

use crate::check::items;
use crate::evaluate::request::admit;
use crate::evaluate::retrieve::Ehr;
use crate::evaluate::terminology::{Answer, Coding, Function, Question, TerminologyServer};
use crate::evaluate::{Engine, evaluate_reading};
use crate::service::{Results, Service};
use crate::set::LoadedModule;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_tp::canonical::DigestAlgorithm;

mod compare;

// NOTE: CDS 3.0.0 draft master11, TEST_REPORT: openehr-cds 0.19.0 generates no class of the test report, so these types write its JSON form by master12.

/// What a test case states that did not hold, and the steps of a case that
/// make it fail (master11, `TEST_EXPECTATION`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Expectation {
    /// The request is refused, or admitted, against `expected_refusal`.
    Refusal,
    /// A composition's `uid` is no `OBJECT_VERSION_ID`, or the composition
    /// does not read.
    Composition,
    /// A terminology question no fixture answers.
    Terminology,
    /// The status.
    Status,
    /// An output's state or value.
    Output,
    /// A rule's outcome or reasons.
    RuleOutcome,
    /// A table's state or rows.
    TableOutcome,
    /// The names of the emitted actions.
    Actions,
    /// The names of the emitted cards.
    Cards,
    /// The outputs the engine would act on without a person.
    Unattended,
}

/// One stated expectation of a case that did not hold (master11,
/// `TEST_DIFFERENCE`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "_type", rename = "TEST_DIFFERENCE")]
pub struct Difference {
    /// What the case states.
    pub expectation: Expectation,
    /// The output, rule or table the expectation names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the case expects and what the engine gave.
    pub message: String,
}

impl Difference {
    /// Returns the difference of `expectation`, naming `name`, that
    /// `message` says.
    fn new(expectation: Expectation, name: Option<&str>, message: String) -> Self {
        Self {
            expectation,
            name: name.map(str::to_owned),
            message,
        }
    }
}

/// The outcome of one test case (master11, `TEST_CASE_RESULT`).
#[derive(Debug, Clone, PartialEq)]
pub struct CaseReport {
    /// The case's name.
    pub case: String,
    /// Each stated expectation that did not hold, in the order the case
    /// runs (master11, "The test report"); empty when the case passes.
    pub differences: Vec<Difference>,
    /// The request refusal code the case's request was refused with.
    pub refusal: Option<String>,
    /// The result of the case's evaluation, its trace; absent when the
    /// request was refused or a composition did not read.
    pub result: Option<EvaluationResult>,
    /// The outputs the engine would act on without a person in the case.
    pub unattended: Vec<String>,
    /// The automation refusal code (master13) each output's unattended act
    /// met, by output name; an output the engine would act on is absent.
    pub refusals: BTreeMap<String, &'static str>,
}

impl CaseReport {
    /// Returns the report of the case `name` before it runs.
    fn of(name: &str) -> Self {
        Self {
            case: name.to_owned(),
            differences: Vec::new(),
            refusal: None,
            result: None,
            unattended: Vec::new(),
            refusals: BTreeMap::new(),
        }
    }

    /// Whether every stated expectation held.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.differences.is_empty()
    }

    /// What each difference says, in order.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        self.differences
            .iter()
            .map(|difference| difference.message.clone())
            .collect()
    }
}

impl Serialize for CaseReport {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("TEST_CASE_RESULT", 7)?;
        out.serialize_field("_type", "TEST_CASE_RESULT")?;
        out.serialize_field("name", &self.case)?;
        // NOTE: CDS 3.0.0 draft master11, TEST_CASE_RESULT `Inv_passed`: `passed` exactly when `differences` is empty.
        out.serialize_field("passed", &self.passed())?;
        if self.differences.is_empty() {
            out.skip_field("differences")?;
        } else {
            out.serialize_field("differences", &self.differences)?;
        }
        match &self.refusal {
            Some(refusal) => out.serialize_field("refusal", refusal)?,
            None => out.skip_field("refusal")?,
        }
        match &self.result {
            Some(result) => out.serialize_field("result", result)?,
            None => out.skip_field("result")?,
        }
        if self.unattended.is_empty() {
            out.skip_field("unattended")?;
        } else {
            out.serialize_field("unattended", &self.unattended)?;
        }
        out.end()
    }
}

/// Every test case of one module, run (master11, `TEST_REPORT`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "_type", rename = "TEST_REPORT")]
pub struct TestReport {
    /// The module whose cases ran.
    pub module: ModuleId,
    /// The name and version of the engine that ran them.
    pub engine: String,
    /// The IANA time zone database version the engine used.
    pub tzdb_version: String,
    /// One per test case, in the module's order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cases: Vec<CaseReport>,
}

/// Runs every test case of `module` on `engine` and answers the
/// `TEST_REPORT` of `run_tests` (master10, "The evaluation service").
pub async fn report(module: &LoadedModule, engine: &Engine) -> TestReport {
    TestReport {
        module: module.module().id.clone(),
        engine: engine.name.clone(),
        tzdb_version: engine.tzdb_version.clone(),
        cases: run(module, engine).await,
    }
}

/// Runs every test case of `module` (master11, "How a case runs"), with
/// `engine` naming the engine and its time zone database.
pub async fn run(module: &LoadedModule, engine: &Engine) -> Vec<CaseReport> {
    let mut reports = Vec::new();
    for case in items(&module.module().test_cases) {
        reports.push(run_case(module, case, engine).await);
    }
    reports
}

/// Runs one case: its differences in the order it runs (master11, "The
/// test report"), its result, and the automation refusal each output's
/// unattended act met.
async fn run_case(module: &LoadedModule, case: &TestCase, engine: &Engine) -> CaseReport {
    let mut report = CaseReport::of(&case.name);
    let request = EvaluationRequest {
        module: Some(module.module().id.clone()),
        subject: synthetic_subject(),
        instant: case.instant.clone(),
        time_zone: case.time_zone.clone(),
        inputs: case.inputs.clone(),
        parameters: case.parameters.clone(),
        clinical_use: case.clinical_use,
        requested_by: "test-suite".to_owned(),
        requested_time: case.instant.clone(),
        request_id: Some(case.name.clone()),
        record: None,
        context: None,
    };
    let admitted = match admit(module, request, &BTreeMap::new()) {
        Ok(admitted) => admitted,
        Err(refusal) => {
            let code = refusal.code();
            let message = match &case.expected_refusal {
                Some(expected) if expected == code => None,
                Some(expected) => Some(format!("refused with {code}, expected {expected}")),
                None => Some(format!("refused with {code}")),
            };
            report.differences.extend(
                message.map(|message| Difference::new(Expectation::Refusal, None, message)),
            );
            report.refusal = Some(code.to_owned());
            return report;
        }
    };
    if let Some(code) = &case.expected_refusal {
        report.differences.push(Difference::new(
            Expectation::Refusal,
            None,
            format!("admitted, expected the refusal {code}"),
        ));
        return report;
    }
    let mut ehr = Ehr::default();
    for (index, composition) in items(&case.compositions).iter().enumerate() {
        // NOTE: CDS 3.0.0 draft master11, TEST_CASE.compositions: each `uid` is the version's OBJECT_VERSION_ID.
        let Some(version) = composition
            .uid
            .as_ref()
            .and_then(|uid| ObjectVersionId::new(uid.value().to_owned()).ok())
        else {
            report.differences.push(Difference::new(
                Expectation::Composition,
                None,
                format!("composition {index} has no version id as its uid"),
            ));
            return report;
        };
        if let Err(error) = ehr.add(&version, composition) {
            report.differences.push(Difference::new(
                Expectation::Composition,
                None,
                error.to_string(),
            ));
            return report;
        }
    }
    let fixtures = Fixtures::of(case);
    let (evaluation, inputs_present) =
        evaluate_reading(module, &admitted, &ehr, &fixtures, engine).await;
    let result = evaluation.result;
    // NOTE: CDS 3.0.0 draft master11, "How a case runs" step 3: a call that no answer matches makes the case fail.
    for question in fixtures.unanswered() {
        report.differences.push(Difference::new(
            Expectation::Terminology,
            None,
            format!("no terminology fixture answers {question}"),
        ));
    }
    report.differences.extend(compare::compare(case, &result));
    let (mismatch, acting, refusals) = unattended(module, case, &result, inputs_present);
    report.differences.extend(mismatch);
    report.unattended = acting;
    report.refusals = refusals;
    report.result = Some(result);
    report
}
/// The module's content digest under each algorithm master12 admits.
fn module_digests(module: &LoadedModule) -> [ContentDigest; 2] {
    [DigestAlgorithm::Sha256, DigestAlgorithm::Sha3_512].map(|algorithm| ContentDigest {
        algorithm: algorithm.name().to_owned(),
        value: algorithm.hex(module.canonical()),
    })
}

/// Compares the outputs the engine would act on without a person with the
/// case's `expected_unattended` (master11, "Comparison rules", Unattended
/// acts): an authorisation covers exactly `authorised_outputs` and is bound
/// to the module as loaded, and master03's checks run against the case's
/// ceiling without acting, with the refusal each output that does not act
/// met, with the outputs that would act.
fn unattended(
    module: &LoadedModule,
    case: &TestCase,
    result: &EvaluationResult,
    inputs_present: bool,
) -> (
    Option<Difference>,
    Vec<String>,
    BTreeMap<String, &'static str>,
) {
    let definition = module.module();
    let digests = module_digests(module);
    let template_pins: Vec<Option<ContentDigest>> = items(&definition.dependencies.artefacts)
        .iter()
        .filter(|pin| pin.kind == ArtefactKind::OperationalTemplate)
        .map(|pin| pin.digest.clone())
        .collect();
    let template_digests: Vec<ContentDigest> = template_pins.iter().flatten().cloned().collect();
    let facts = unattended::Module {
        id: &definition.id,
        digests: &digests,
        template_pins: &template_pins,
        ceiling: definition.automation_ceiling.as_ref(),
    };
    let outputs = items(&case.authorised_outputs).to_vec();
    let authorisations = [unattended::Authorisation {
        outputs: &outputs,
        module: &definition.id,
        module_digest: &digests[0],
        template_digests: &template_digests,
    }];
    let authorised: &[unattended::Authorisation<'_>] = if outputs.is_empty() {
        &[]
    } else {
        &authorisations
    };
    let mut acting = Vec::new();
    let mut refusals = BTreeMap::new();
    for output in items(&definition.outputs) {
        let value = items(&result.outputs)
            .iter()
            .find(|found| found.name == output.name)
            .map_or(ValueState::Unknown, |found| found.state.clone());
        let act = unattended::Act {
            output: &output.name,
            class: output.action_class.as_ref(),
            value: &value,
            inputs_present,
        };
        match unattended::judge(&facts, case.deployment_ceiling.as_ref(), authorised, &act) {
            Ok(_authorisation) => acting.push(output.name.clone()),
            Err(refusal) => {
                refusals.insert(output.name.clone(), refusal.code());
            }
        }
    }
    let mut expected = items(&case.expected_unattended).to_vec();
    expected.sort();
    acting.sort();
    let difference = (acting != expected).then(|| {
        Difference::new(
            Expectation::Unattended,
            None,
            format!("unattended {acting:?}, expected {expected:?}"),
        )
    });
    (difference, acting, refusals)
}

/// The subject of every case: its compositions are synthetic.
#[expect(
    clippy::expect_used,
    reason = "the nil UUID in its hyphenated form is a HIER_OBJECT_ID by BASE's UID_BASED_ID rule"
)]
fn synthetic_subject() -> HierObjectId {
    HierObjectId::new(Uuid::nil().to_string()).expect("a UUID should be a valid HIER_OBJECT_ID")
}

/// A case its service could not evaluate: refused, its EHR unread, or a
/// composition with no version id.
#[derive(Debug, thiserror::Error)]
#[error("the case could not be evaluated through the service")]
pub struct CaseUnevaluated(#[source] Box<dyn std::error::Error + Send + Sync>);

/// Evaluates `case` of `module` through `service` as a request for it runs.
///
/// The request is admitted with drafts checked through `cdr`, the EHR is
/// read from the case's compositions, and the module is evaluated asking
/// the case's terminology answers.
///
/// # Errors
///
/// Returns [`CaseUnevaluated`] for a refused request, a composition with no
/// version id or one that does not read.
pub async fn evaluate_case<R, C>(
    service: &Service<R>,
    module: &LoadedModule,
    case: &TestCase,
    cdr: &C,
) -> Result<EvaluationResult, CaseUnevaluated>
where
    R: Results + Sync,
    C: CdrPort + Sync,
{
    let unevaluated = |error: Box<dyn std::error::Error + Send + Sync>| CaseUnevaluated(error);
    let request = EvaluationRequest {
        module: Some(module.module().id.clone()),
        subject: synthetic_subject(),
        instant: case.instant.clone(),
        time_zone: case.time_zone.clone(),
        inputs: case.inputs.clone(),
        parameters: case.parameters.clone(),
        clinical_use: case.clinical_use,
        requested_by: "test-suite".to_owned(),
        requested_time: case.instant.clone(),
        request_id: None,
        record: None,
        context: None,
    };
    let prepared = service
        .prepare::<C, R::Error>(request, cdr)
        .await
        .map_err(|error| unevaluated(Box::new(error)))?;
    let mut ehr = Ehr::default();
    for composition in items(&case.compositions) {
        let version = composition
            .uid
            .as_ref()
            .and_then(|uid| ObjectVersionId::new(uid.value().to_owned()).ok())
            .ok_or_else(|| unevaluated("a case composition has no version id".into()))?;
        ehr.add(&version, composition)
            .map_err(|error| unevaluated(Box::new(error)))?;
    }
    Ok(prepared.evaluate(&ehr, &Fixtures::of(case)).await.result)
}

/// A case's terminology answers, the server of the case (master11), with
/// each question no answer matched.
#[derive(Debug)]
pub struct Fixtures {
    answers: Vec<TerminologyFixture>,
    unanswered: Mutex<Vec<String>>,
}

impl Fixtures {
    /// Returns the server whose answers are `case`'s.
    #[must_use]
    pub fn of(case: &TestCase) -> Self {
        Self {
            answers: items(&case.terminology).to_vec(),
            unanswered: Mutex::new(Vec::new()),
        }
    }

    /// Each question asked that no fixture answered, written as a
    /// `TERMINOLOGY_FIXTURE` states one, in the order asked.
    #[must_use]
    pub fn unanswered(&self) -> Vec<String> {
        self.unanswered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Why a case's server gave no answer.
#[derive(Debug, thiserror::Error)]
pub enum FixtureError {
    /// No fixture answers the question: the case fails (master11).
    #[error("no terminology fixture answers the question")]
    Unanswered,
    /// The fixture's answer is `failure`.
    #[error("the fixture's server fails")]
    Failure,
}

impl TerminologyServer for Fixtures {
    type Error = FixtureError;

    fn ask(&self, question: &Question) -> impl Future<Output = Result<Answer, Self::Error>> + Send {
        let found = self
            .answers
            .iter()
            .find(|fixture| matches(fixture, question));
        let version = question
            .value_set
            .as_ref()
            .and_then(|set| set.version.clone())
            .or_else(|| question.code_a.version.clone())
            .unwrap_or_default();
        let answer = match found.map(|fixture| &fixture.answer) {
            None => {
                self.unanswered
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(stated(question));
                Err(FixtureError::Unanswered)
            }
            Some(FixtureAnswer::True) => Ok(Answer {
                holds: true,
                version,
            }),
            Some(FixtureAnswer::False) => Ok(Answer {
                holds: false,
                version,
            }),
            Some(FixtureAnswer::Failure | FixtureAnswer::Other(_)) => Err(FixtureError::Failure),
        };
        std::future::ready(answer)
    }
}

/// A code as a `TERMINOLOGY_FIXTURE` writes it: the canonical URI of its
/// system, a `|`, and the code (master11).
fn written(coding: &Coding) -> String {
    format!("{}|{}", coding.system, coding.code)
}

/// `question` as a `TERMINOLOGY_FIXTURE` would state it: its function, its
/// codes and its value set (master11).
fn stated(question: &Question) -> String {
    let function = match question.function {
        Function::InValueSet => "in_value_set",
        Function::Subsumes => "subsumes",
        Function::SubsumedBy => "subsumed_by",
        Function::Equivalent => "equivalent",
    };
    let code_b = question
        .code_b
        .as_ref()
        .map_or_default(|code| format!(" `{}`", written(code)));
    let value_set = question
        .value_set
        .as_ref()
        .map_or_default(|set| format!(" in `{}`", set.name));
    format!(
        "{function} `{}`{code_b}{value_set}",
        written(&question.code_a)
    )
}
/// Whether a fixture answers a question: the same function, codes and
/// value set (master11, `TERMINOLOGY_FIXTURE`).
fn matches(fixture: &TerminologyFixture, question: &Question) -> bool {
    let function = match fixture.function {
        TerminologyFunction::InValueSet => Function::InValueSet,
        TerminologyFunction::Subsumes => Function::Subsumes,
        TerminologyFunction::SubsumedBy => Function::SubsumedBy,
        TerminologyFunction::Equivalent => Function::Equivalent,
        TerminologyFunction::Other(_) => return false,
    };
    function == question.function
        && fixture.code_a == written(&question.code_a)
        && fixture.code_b.as_deref() == question.code_b.as_ref().map(written).as_deref()
        && fixture.value_set.as_deref() == question.value_set.as_ref().map(|set| set.name.as_str())
}
