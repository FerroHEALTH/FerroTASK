// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A module's own test suites (CDS 3.0.0 draft master11).
//!
//! Each case is evaluated at its instant and zone over its compositions,
//! with its terminology answers as the server, and compared with its
//! expectations by master11's comparison rules.

use std::collections::BTreeMap;

use ferrotask_engine::automation::unattended;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::output_value::OutputValue;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_cds::draft::cds_3_0::test::fixture_answer::FixtureAnswer;
use openehr_cds::draft::cds_3_0::test::terminology_fixture::TerminologyFixture;
use openehr_cds::draft::cds_3_0::test::terminology_function::TerminologyFunction;
use openehr_cds::draft::cds_3_0::test::test_case::TestCase;
use uuid::Uuid;

use crate::canonical::{DigestAlgorithm, module_bytes};
use crate::check::items;
use crate::evaluate::request::admit;
use crate::evaluate::retrieve::Ehr;
use crate::evaluate::terminology::{Answer, Function, Question, TerminologyServer};
use crate::evaluate::{Engine, evaluate_reading};
use crate::set::LoadedModule;

/// The outcome of one test case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseReport {
    /// The suite's name.
    pub suite: String,
    /// The case's name.
    pub case: String,
    /// Each expectation that did not hold; empty when the case passes.
    pub failures: Vec<String>,
    /// The automation refusal code (master13) each output's unattended act
    /// met, by output name; an output the engine would act on is absent.
    pub refusals: BTreeMap<String, &'static str>,
}

impl CaseReport {
    /// Whether every stated expectation held.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }
}

/// Runs every case of every suite of `module` (master11, "How a case
/// runs"), with `engine` naming the engine and its time zone database.
pub async fn run(module: &LoadedModule, engine: &Engine) -> Vec<CaseReport> {
    let mut reports = Vec::new();
    for suite in items(&module.module().test_suites) {
        for case in &suite.cases {
            let (failures, refusals) = run_case(module, case, engine).await;
            reports.push(CaseReport {
                suite: suite.name.clone(),
                case: case.name.clone(),
                failures,
                refusals,
            });
        }
    }
    reports
}

/// Runs one case and returns the expectations that did not hold, with the
/// automation refusal each output's unattended act met.
async fn run_case(
    module: &LoadedModule,
    case: &TestCase,
    engine: &Engine,
) -> (Vec<String>, BTreeMap<String, &'static str>) {
    let request = EvaluationRequest {
        module: module.module().id.clone(),
        subject: synthetic_subject(),
        instant: case.instant.clone(),
        time_zone: case.time_zone.clone(),
        inputs: case.inputs.clone(),
        parameters: case.parameters.clone(),
        clinical_use: case.clinical_use,
        requested_by: "test-suite".to_owned(),
        requested_time: case.instant.clone(),
        request_id: Some(case.name.clone()),
        context: None,
    };
    let admitted = match admit(module, request, &BTreeMap::new()) {
        Ok(admitted) => admitted,
        Err(refusal) => {
            let failures = match &case.expected_refusal {
                Some(code) if code == refusal.code() => Vec::new(),
                Some(code) => vec![format!("refused with {}, expected {code}", refusal.code())],
                None => vec![format!("refused with {}", refusal.code())],
            };
            return (failures, BTreeMap::new());
        }
    };
    if let Some(code) = &case.expected_refusal {
        return (
            vec![format!("admitted, expected the refusal {code}")],
            BTreeMap::new(),
        );
    }
    let mut ehr = Ehr::default();
    for composition in items(&case.compositions) {
        if let Err(error) = ehr.add(&composition.version_uid, &composition.content) {
            return (vec![error.to_string()], BTreeMap::new());
        }
    }
    let fixtures = Fixtures::of(case);
    let (evaluation, inputs_present) =
        evaluate_reading(module, &admitted, &ehr, &fixtures, engine).await;
    let result = evaluation.result;
    let mut failures = compare(case, &result);
    let (mismatch, refusals) = unattended(module, case, &result, inputs_present);
    failures.extend(mismatch);
    (failures, refusals)
}

/// The content digests a case's grant is bound to: the module's, computed
/// with that case's `grant` member removed (master11, "Comparison rules",
/// Unattended acts), under each algorithm master12 admits.
#[expect(
    clippy::disallowed_types,
    reason = "the module's JSON form is the seam its canonical form is taken over (master12)"
)]
fn granted_digests(module: &LoadedModule, case: &TestCase) -> Option<[ContentDigest; 2]> {
    let mut form: serde_json::Value = serde_json::from_slice(module.canonical()).ok()?;
    if case.grant.is_some() {
        let cases = form
            .get_mut("test_suites")?
            .as_array_mut()?
            .iter_mut()
            .filter_map(|suite| suite.get_mut("cases")?.as_array_mut())
            .flatten();
        for found in cases {
            if found.get("name").and_then(serde_json::Value::as_str) == Some(case.name.as_str())
                && let Some(members) = found.as_object_mut()
                && members.remove("grant").is_some()
            {
                break;
            }
        }
    }
    let bytes = module_bytes(&form).ok()?;
    Some(
        [DigestAlgorithm::Sha256, DigestAlgorithm::Sha3_512].map(|algorithm| ContentDigest {
            algorithm: algorithm.name().to_owned(),
            value: algorithm.hex(&bytes),
        }),
    )
}

/// Compares the outputs the engine would act on without a person with the
/// case's `expected_unattended` (master11, "Comparison rules", Unattended
/// acts), judged by master03's checks against the case's ceiling and grant
/// without acting, with the refusal each output that does not act met.
fn unattended(
    module: &LoadedModule,
    case: &TestCase,
    result: &EvaluationResult,
    inputs_present: bool,
) -> (Vec<String>, BTreeMap<String, &'static str>) {
    let definition = module.module();
    let Some(digests) = granted_digests(module, case) else {
        return (
            vec![
                "the module's form with the case's grant removed has no canonical form".to_owned(),
            ],
            BTreeMap::new(),
        );
    };
    let template_pins: Vec<_> = items(&definition.dependencies.artefacts)
        .iter()
        .filter(|pin| pin.kind == ArtefactKind::OperationalTemplate)
        .map(|pin| pin.digest.clone())
        .collect();
    let authors: Vec<String> = definition
        .description
        .iter()
        .flat_map(|description| {
            description
                .original_author
                .values()
                .chain(items(&description.other_contributors))
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect();
    let facts = unattended::Module {
        id: &definition.id,
        digests: &digests,
        template_pins: &template_pins,
        ceiling: &definition.intended_use.automation_ceiling,
        authors: &authors,
    };
    let ceiling = case
        .deployment_ceiling
        .clone()
        .unwrap_or(AutomationCeiling::Proposal);
    let grants: Vec<_> = case.grant.iter().map(|grant| (**grant).clone()).collect();
    let deployment = unattended::Deployment {
        ceiling: &ceiling,
        deployer: None,
        grants: &grants,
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
            class: &output.action_class,
            value: &value,
            inputs_present,
        };
        match unattended::judge(&facts, &deployment, &act) {
            Ok(_grant) => acting.push(output.name.clone()),
            Err(refusal) => {
                refusals.insert(output.name.clone(), refusal.code());
            }
        }
    }
    let mut expected = items(&case.expected_unattended).to_vec();
    expected.sort();
    acting.sort();
    let failures = if acting == expected {
        Vec::new()
    } else {
        vec![format!("unattended {acting:?}, expected {expected:?}")]
    };
    (failures, refusals)
}

/// The subject of every case: its compositions are synthetic.
#[expect(
    clippy::expect_used,
    reason = "the nil UUID in its hyphenated form is a HIER_OBJECT_ID by BASE's UID_BASED_ID rule"
)]
fn synthetic_subject() -> HierObjectId {
    HierObjectId::new(Uuid::nil().to_string()).expect("a UUID should be a valid HIER_OBJECT_ID")
}

/// A case's terminology answers, the server of the case (master11).
#[derive(Debug)]
pub struct Fixtures(Vec<TerminologyFixture>);

impl Fixtures {
    /// Returns the server whose answers are `case`'s.
    #[must_use]
    pub fn of(case: &TestCase) -> Self {
        Self(items(&case.terminology).to_vec())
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
        let found = self.0.iter().find(|fixture| matches(fixture, question));
        let version = question
            .value_set
            .as_ref()
            .and_then(|set| set.version.clone())
            .or_else(|| question.code_a.version.clone())
            .unwrap_or_default();
        let answer = match found.map(|fixture| &fixture.answer) {
            None => Err(FixtureError::Unanswered),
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
    let written = |coding: &crate::evaluate::terminology::Coding| {
        format!("{}|{}", coding.system, coding.code)
    };
    function == question.function
        && fixture.code_a == written(&question.code_a)
        && fixture.code_b.as_deref() == question.code_b.as_ref().map(written).as_deref()
        && fixture.value_set.as_deref() == question.value_set.as_ref().map(|set| set.name.as_str())
}

/// Compares a result with a case's stated expectations (master11,
/// "Comparison rules").
fn compare(case: &TestCase, result: &EvaluationResult) -> Vec<String> {
    let mut failures = Vec::new();
    if let Some(expected) = &case.expected_status
        && *expected != result.status
    {
        let detail = items(&result.messages)
            .iter()
            .map(|m| format!("{}: {}", m.code, m.detail.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ");
        failures.push(format!(
            "status {}, expected {} ({detail})",
            result.status.as_str(),
            expected.as_str()
        ));
    }
    for expected in items(&case.expected_outputs) {
        let actual = items(&result.outputs)
            .iter()
            .find(|o| o.name == expected.name);
        match actual {
            None => failures.push(format!("no output `{}`", expected.name)),
            Some(actual) => failures.extend(output(expected, actual)),
        }
    }
    for expected in items(&case.expected_rule_outcomes) {
        let actual = items(&result.rule_outcomes)
            .iter()
            .find(|o| o.rule_set == expected.rule_set && o.rule == expected.rule);
        match actual {
            Some(actual)
                if actual.outcome == expected.outcome
                    && (expected.reasons.is_none() || expected.reasons == actual.reasons) => {}
            Some(actual) => failures.push(format!(
                "rule `{}` {} {:?}, expected {} {:?}",
                expected.rule,
                actual.outcome.as_str(),
                actual.reasons,
                expected.outcome.as_str(),
                expected.reasons
            )),
            None => failures.push(format!("no outcome of rule `{}`", expected.rule)),
        }
    }
    for expected in items(&case.expected_table_outcomes) {
        let actual = items(&result.table_outcomes)
            .iter()
            .find(|o| o.table == expected.table);
        match actual {
            Some(actual)
                if actual.state == expected.state
                    && items(&actual.rows) == items(&expected.rows) => {}
            Some(actual) => failures.push(format!(
                "table `{}` {} {:?}, expected {} {:?}",
                expected.table,
                actual.state.as_str(),
                items(&actual.rows),
                expected.state.as_str(),
                items(&expected.rows)
            )),
            None => failures.push(format!("no outcome of table `{}`", expected.table)),
        }
    }
    let names =
        |list: &Option<Vec<openehr_cds::draft::cds_3_0::result::emitted_item::EmittedItem>>| {
            items(list)
                .iter()
                .map(|item| item.name.clone())
                .collect::<Vec<_>>()
        };
    if let Some(expected) = &case.expected_actions
        && names(&result.actions) != *expected
    {
        failures.push(format!(
            "actions {:?}, expected {expected:?}",
            names(&result.actions)
        ));
    }
    if let Some(expected) = &case.expected_cards
        && names(&result.cards) != *expected
    {
        failures.push(format!(
            "cards {:?}, expected {expected:?}",
            names(&result.cards)
        ));
    }
    failures
}

/// Compares one output (master11, "Comparison rules": output state and
/// value).
fn output(expected: &OutputValue, actual: &OutputValue) -> Vec<String> {
    let mut failures = Vec::new();
    if expected.state != actual.state {
        failures.push(format!(
            "output `{}` {}, expected {}",
            expected.name,
            actual.state.as_str(),
            expected.state.as_str()
        ));
    }
    if let Some(value) = &expected.value
        && !same_value(value, actual.value.as_deref())
    {
        failures.push(format!(
            "output `{}` is {:?}, expected {value:?}",
            expected.name, actual.value
        ));
    }
    failures
}

/// Whether two written values are equal: numbers by value, RM values by
/// their canonical JSON, others as written.
fn same_value(expected: &str, actual: Option<&str>) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    if let (Ok(a), Ok(b)) = (expected.parse::<f64>(), actual.parse::<f64>()) {
        return a.to_bits() == b.to_bits();
    }
    match (
        serde_json::from_str(expected)
            .ok()
            .and_then(|v| crate::canonical::jcs_data(&v).ok()),
        serde_json::from_str(actual)
            .ok()
            .and_then(|v| crate::canonical::jcs_data(&v).ok()),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => expected == actual,
    }
}
