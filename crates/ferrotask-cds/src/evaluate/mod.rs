// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation of a loaded decision module.
//!
//! CDS 3.0.0 draft master02, "Execution model": one subject, one instant
//! and zone, the data the compiled queries return, and the terminology
//! server's answers give one `EVALUATION_RESULT` (master10).
//!
//! [`request::admit`] checks the request. [`evaluate`] reads the data
//! requirements over the subject's [`retrieve::Ehr`], fills the inputs,
//! tests applicability, evaluates the outputs, decision tables and rule
//! sets, and collects the result. The evaluation is a pure function of the
//! module, the request, the data and the answers: it reads no clock, and
//! asks the [`terminology::TerminologyServer`] its questions between runs,
//! never inside one.

mod compare;
mod context;
mod expr;
mod logic;
mod number;
pub mod request;
pub mod retrieve;
pub mod terminology;
mod time;
mod value;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::condition_outcome::ConditionOutcome;
use openehr_cds::draft::cds_3_0::result::condition_state::ConditionState;
use openehr_cds::draft::cds_3_0::result::emitted_item::EmittedItem;
use openehr_cds::draft::cds_3_0::result::evaluation_context::EvaluationContext;
use openehr_cds::draft::cds_3_0::result::evaluation_message::EvaluationMessage;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_cds::draft::cds_3_0::result::exclusion_record::ExclusionRecord;
use openehr_cds::draft::cds_3_0::result::input_record::InputRecord;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
use openehr_cds::draft::cds_3_0::result::output_value::OutputValue;
use openehr_cds::draft::cds_3_0::result::requirement_state::RequirementState;
use openehr_cds::draft::cds_3_0::result::rule_outcome::RuleOutcome;
use openehr_cds::draft::cds_3_0::result::table_outcome::TableOutcome;
use openehr_cds::draft::cds_3_0::result::terminology_answer::TerminologyAnswer;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_lang::v1_1::el::value::ElValue;
use uuid::Uuid;

use crate::check::items;
use crate::evaluate::expr::{Fault, Reasons, Run, Shared, literal_value, truth};
use crate::evaluate::request::Admitted;
use crate::evaluate::retrieve::{Basis, Ehr, value_state};
use crate::evaluate::terminology::{Answers, TerminologyServer};
use crate::evaluate::time::Clock;
use crate::evaluate::value::State;
use crate::left_out::{Gathered, LeftOut};
use crate::set::LoadedModule;
use ferrotask_engine::retrieve::rows;
use ferrotask_tp::canonical::DigestAlgorithm;

/// What the result records of the engine itself (master10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine {
    /// The result's `uid`, a UUID the caller makes for the result.
    pub uid: Uuid,
    /// The name and version of the evaluating engine.
    pub name: String,
    /// The IANA time zone database version the engine uses.
    pub tzdb_version: String,
}

/// What one run of the module gives, before the result is built.
#[derive(Default)]
struct Outcome {
    status: Option<EvaluationStatus>,
    unmet: Vec<String>,
    applicability: Vec<ConditionOutcome>,
    outputs: Vec<OutputValue>,
    tables: Vec<TableOutcome>,
    rules: Vec<RuleOutcome>,
    actions: Vec<Emitted>,
    cards: Vec<Emitted>,
    placeholders: Placeholders,
    inputs_present: bool,
}

/// The display form of each placeholder an emitted card's detail holds.
///
/// Keyed by the name it holds, `None` for a value absent or unknown
/// (master07, "Placeholders in card texts"). A card is rendered from these
/// and its term texts in any language ([`crate::render`]).
pub type Placeholders = BTreeMap<String, Option<String>>;

/// An evaluation with what its cards are rendered from.
#[derive(Debug)]
pub struct Evaluation {
    /// The result.
    pub result: EvaluationResult,
    /// The display form of each placeholder of an emitted card.
    pub placeholders: Placeholders,
    /// Whether every input and every data requirement was read present and
    /// none unknown, which an unattended act needs (master03, "Automation
    /// ceiling and action classes"; master13, `A-INPUTS`).
    pub inputs_present: bool,
    /// The committed versions the evaluation rests on.
    pub basis: Basis,
    /// What the retrieve left out of what the module asked for.
    pub left_out: LeftOut,
}

/// An emitted action or card: its name, the rules that emitted it, and for
/// an action the dynamic value targets left unset.
struct Emitted {
    name: String,
    rules: Vec<String>,
    unset: Vec<String>,
}

/// The records a run collects over the modules it reads.
#[derive(Default)]
pub(crate) struct Collected {
    requirements: Vec<RequirementState>,
    exclusions: Vec<ExclusionRecord>,
    inputs: Vec<InputRecord>,
    left_out: Gathered,
}

/// Evaluates `module` for the admitted request over the subject's `ehr`,
/// asking `terminology` each question the module asks.
///
/// A failed terminology call or an engine fault gives a result with status
/// `failed` and its message (master10, "Status"); every other outcome is a
/// result of its own status.
pub async fn evaluate<T: TerminologyServer + Sync>(
    module: &LoadedModule,
    admitted: &Admitted,
    ehr: &Ehr,
    terminology: &T,
    engine: &Engine,
) -> EvaluationResult {
    evaluate_reading(module, admitted, ehr, terminology, engine)
        .await
        .0
        .result
}

/// Evaluates as [`evaluate`] does, and also returns the display form of
/// every placeholder of an emitted card, which the CDS Hooks rendering
/// substitutes (master09, "Card rendering to CDS Hooks").
pub async fn evaluate_rendering<T: TerminologyServer + Sync>(
    module: &LoadedModule,
    admitted: &Admitted,
    ehr: &Ehr,
    terminology: &T,
    engine: &Engine,
) -> Evaluation {
    evaluate_reading(module, admitted, ehr, terminology, engine)
        .await
        .0
}

/// Evaluates as [`evaluate`] does, and also returns whether every input and
/// every data requirement was read present and none unknown, which an
/// unattended act needs (master03, "Automation ceiling and action
/// classes").
pub(crate) async fn evaluate_reading<T: TerminologyServer + Sync>(
    module: &LoadedModule,
    admitted: &Admitted,
    ehr: &Ehr,
    terminology: &T,
    engine: &Engine,
) -> (Evaluation, bool) {
    let mut answers = Answers::default();
    loop {
        let shared = Shared {
            clock: Clock {
                now: admitted.now.clone(),
            },
            answers: &answers,
            pending: RefCell::new(BTreeSet::new()),
            used: RefCell::new(BTreeSet::new()),
            messages: RefCell::new(Vec::new()),
            collected: RefCell::default(),
        };
        let mut outcome = run(module, admitted, ehr, &shared);
        let pending = shared.pending.take();
        if pending.is_empty() {
            let mut collected = shared.collected.take();
            let gathered = std::mem::take(&mut collected.left_out);
            let messages = shared.messages.take();
            let used = shared.used.take();
            // NOTE: master06, "The composition being edited": a row of a draft is no basis of an unattended act.
            let present = outcome.as_ref().is_ok_and(|outcome| outcome.inputs_present)
                && collected
                    .inputs
                    .iter()
                    .all(|input| input.draft_index.is_none())
                && !collected
                    .exclusions
                    .iter()
                    .any(|left| [rows::UNFINISHED, rows::INACTIVE].contains(&left.reason.as_str()));
            let placeholders = outcome
                .as_mut()
                .map_or_default(|outcome| std::mem::take(&mut outcome.placeholders));
            let result = build(
                module, admitted, engine, outcome, collected, messages, &used, &answers,
            );
            return (
                Evaluation {
                    left_out: gathered.of(&result),
                    result,
                    placeholders,
                    inputs_present: present,
                    basis: ehr.basis().clone(),
                },
                present,
            );
        }
        for question in pending {
            match terminology.ask(&question).await {
                Ok(answer) => answers.insert(question, answer),
                Err(error) => {
                    let fault = Fault {
                        code: "terminology_failure",
                        detail: format!(
                            "{} for `{}`: {error}",
                            operation(&question),
                            question.reference()
                        ),
                    };
                    let result = build(
                        module,
                        admitted,
                        engine,
                        Err(fault),
                        Collected::default(),
                        Vec::new(),
                        &BTreeSet::new(),
                        &answers,
                    );
                    return (
                        Evaluation {
                            result,
                            placeholders: Placeholders::new(),
                            inputs_present: false,
                            basis: ehr.basis().clone(),
                            left_out: LeftOut::default(),
                        },
                        false,
                    );
                }
            }
        }
    }
}

/// Returns the result of an evaluation of `module` that failed before it
/// ran, with the failure message `code` of master10's table and its
/// `detail`, such as `cdr_failure` when a compiled query was not answered.
#[must_use]
pub fn failed(
    module: &LoadedModule,
    admitted: &Admitted,
    engine: &Engine,
    code: Failure,
    detail: String,
) -> EvaluationResult {
    build(
        module,
        admitted,
        engine,
        Err(Fault {
            code: code.code(),
            detail,
        }),
        Collected::default(),
        Vec::new(),
        &BTreeSet::new(),
        &Answers::default(),
    )
}

/// A failure message of master10 that ends an evaluation before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// `cdr_failure`: the CDR failed to answer a compiled query.
    Cdr,
    /// `engine_fault`: the engine could not finish for a reason of its own.
    Engine,
}

impl Failure {
    /// Returns the message code of master10.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Cdr => "cdr_failure",
            Self::Engine => "engine_fault",
        }
    }
}

/// The FHIR operation a question is asked with.
fn operation(question: &terminology::Question) -> &'static str {
    match question.function {
        terminology::Function::InValueSet => "ValueSet/$validate-code",
        _ => "CodeSystem/$subsumes",
    }
}

/// Starts the run of `module`: its parameters, its requirements read, and
/// its inputs filled (master02, "Execution model", steps 2 and 3).
pub(crate) fn start<'a>(
    module: &'a LoadedModule,
    shared: &'a Shared<'a>,
    ehr: &'a Ehr,
    supplied: &BTreeMap<String, State>,
    parameters: Option<BTreeMap<String, ElValue>>,
) -> Result<Run<'a>, Fault> {
    let parameters = match parameters {
        Some(parameters) => parameters,
        None => items(&module.module().parameters)
            .iter()
            .filter_map(|p| {
                let expr = openehr_lang::v1_1::el::ast::parse_expression(&p.default_value).ok()?;
                match expr.kind {
                    openehr_lang::v1_1::el::ast::ExprKind::Literal(literal) => {
                        Some((p.name.clone(), literal_value(&literal)))
                    }
                    _ => None,
                }
            })
            .collect(),
    };
    let mut run = Run {
        module,
        shared,
        inputs: BTreeMap::new(),
        parameters,
        requirements: BTreeMap::new(),
        definitions: RefCell::default(),
        tables: RefCell::default(),
        outputs: RefCell::default(),
        imports: RefCell::default(),
        ehr,
    };
    let mut retrieved = Vec::new();
    for requirement in module.requirements() {
        let found = retrieve::retrieve(&run, requirement)?;
        run.requirements
            .insert(requirement.name().to_owned(), found.state.clone());
        retrieved.push(found);
    }
    {
        let mut collected = shared.collected.borrow_mut();
        for found in retrieved {
            let mut left = found.left_out;
            // NOTE: no specification governs this: our own design; an entry about somebody else never answers for the patient, so it is no reason for silence.
            if left.withholds() && found.record.state != ValueState::Present {
                left.unread.insert(found.record.requirement.clone());
            }
            collected.left_out.extend(left);
            collected.requirements.push(found.record);
            collected.exclusions.extend(found.exclusions);
            collected.inputs.extend(found.inputs);
        }
    }
    for input in items(&module.module().inputs) {
        let state = match supplied.get(&input.name) {
            Some(state) => state.clone(),
            None => match (&input.data_requirement, &input.element) {
                (Some(requirement), Some(element)) => fill(
                    run.requirements
                        .get(requirement)
                        .cloned()
                        .unwrap_or(State::Absent),
                    element,
                ),
                _ => State::Absent,
            },
        };
        if !supplied.contains_key(&input.name)
            && !matches!(state, State::Present(_))
            && let Some(requirement) = &input.data_requirement
        {
            let mut collected = shared.collected.borrow_mut();
            if collected.left_out.unread.contains(requirement) {
                collected.left_out.unread.insert(input.name.clone());
            }
        }
        run.inputs.insert(input.name.clone(), state);
    }
    Ok(run)
}

/// The value a requirement fills an input with (master03, "Inputs,
/// parameters and the signature").
fn fill(requirement: State, element: &str) -> State {
    match requirement {
        State::Present(ElValue::Object(object)) => {
            value::feature(&object, element).unwrap_or(State::Unknown)
        }
        State::Present(ElValue::List(rows)) => {
            let mut values = Vec::with_capacity(rows.len());
            for row in rows {
                let ElValue::Object(object) = row else {
                    return State::Unknown;
                };
                match value::feature(&object, element) {
                    Some(State::Present(v)) => values.push(v),
                    // NOTE: CDS master04 rule 2: a list input that would hold an absent or
                    // unknown element is unknown, never a shorter list.
                    _ => return State::Unknown,
                }
            }
            State::Present(ElValue::List(values))
        }
        State::Present(_) | State::Unknown => State::Unknown,
        State::Absent => State::Absent,
    }
}

/// Whether every input and every data requirement of `run` was read
/// present.
fn read_present(run: &Run<'_>) -> bool {
    // NOTE: CDS 3.0.0 draft master13, A-INPUTS: a data requirement of cardinality many with no row is not read present.
    let empty =
        |state: &State| matches!(state, State::Present(ElValue::List(rows)) if rows.is_empty());
    run.inputs
        .values()
        .chain(run.requirements.values())
        .all(|state| matches!(state, State::Present(_)))
        && !run.requirements.values().any(empty)
}

/// One run of the module over the answers held (master02, "Execution
/// model", steps 2 to 5).
fn run(
    module: &LoadedModule,
    admitted: &Admitted,
    ehr: &Ehr,
    shared: &Shared<'_>,
) -> Result<Outcome, Fault> {
    let run = start(
        module,
        shared,
        ehr,
        &admitted.inputs,
        Some(admitted.parameters.clone()),
    )?;
    let mut outcome = Outcome {
        inputs_present: read_present(&run),
        ..Outcome::default()
    };
    for input in items(&module.module().inputs) {
        let state = run.inputs.get(&input.name).unwrap_or(&State::Absent);
        let min = input.min.unwrap_or(0);
        let unmet = match state {
            State::Absent => min > 0,
            State::Present(ElValue::List(values)) => {
                usize::try_from(min).is_ok_and(|min| values.len() < min)
            }
            _ => false,
        };
        if unmet {
            outcome.unmet.push(input.name.clone());
        }
    }
    if !outcome.unmet.is_empty() {
        outcome.status = Some(EvaluationStatus::DataRequired);
        return Ok(outcome);
    }
    let mut applies = true;
    for (index, _) in items(&module.module().applicability).iter().enumerate() {
        let mut why = Reasons::new();
        let state = run.at(&format!("/applicability/{index}"), &Vec::new(), &mut why)?;
        let condition = match (&state, truth(&state)) {
            (_, Some(true)) => ConditionState::True,
            (_, Some(false)) => ConditionState::False,
            (State::Absent, None) => ConditionState::Absent,
            _ => ConditionState::Unknown,
        };
        applies &= condition == ConditionState::True;
        outcome.applicability.push(ConditionOutcome {
            position: i32::try_from(index + 1).unwrap_or(i32::MAX),
            reasons: (condition != ConditionState::True
                && condition != ConditionState::False
                && !why.is_empty())
            .then(|| why.into_iter().collect()),
            outcome: condition,
        });
    }
    if !applies {
        outcome.status = Some(EvaluationStatus::NotApplicable);
        return Ok(outcome);
    }
    for (index, output) in items(&module.module().outputs).iter().enumerate() {
        let kept = run.output(index)?;
        let precision = output.precision.and_then(|p| u32::try_from(p).ok());
        let written = match kept.state.present() {
            None => None,
            Some(v) => Some(Box::new(
                value::canonical(module.module(), v, precision)
                    .ok_or_else(|| Fault::engine("an output value with no canonical form"))?,
            )),
        };
        outcome.outputs.push(OutputValue {
            name: output.name.clone(),
            state: value_state(&kept.state),
            value: written,
            reasons: (!matches!(kept.state, State::Present(_)) && !kept.reasons.is_empty())
                .then(|| kept.reasons.into_iter().collect()),
        });
    }
    for table in items(&module.module().decision_tables) {
        outcome
            .tables
            .push(run.table(&table.name)?.outcome(&table.name));
    }
    let decided = logic::rule_sets(&run)?;
    outcome.rules = decided.outcomes;
    for (name, rules) in decided.emitted {
        if items(&module.module().cards)
            .iter()
            .any(|card| card.name == name)
        {
            outcome.cards.push(Emitted {
                name,
                rules,
                unset: Vec::new(),
            });
        } else {
            let unset = unset_targets(&run, &name)?;
            outcome.actions.push(Emitted { name, rules, unset });
        }
    }
    outcome.placeholders = placeholder_values(&run, &outcome.cards)?;
    outcome.status = Some(EvaluationStatus::Completed);
    Ok(outcome)
}

/// The display form of every placeholder the details of the emitted
/// `cards` hold, in every language (master07, "Placeholders in card
/// texts").
fn placeholder_values(run: &Run<'_>, cards: &[Emitted]) -> Result<Placeholders, Fault> {
    let module = run.module.module();
    let mut values = Placeholders::new();
    for emitted in cards {
        let Some(detail) = items(&module.cards)
            .iter()
            .find(|card| card.name == emitted.name)
            .and_then(|card| card.detail.as_ref())
        else {
            continue;
        };
        let texts = module
            .terminology
            .term_definitions
            .iter()
            .flat_map(|set| set.terms.iter())
            .filter(|term| &term.code == detail);
        for term in texts {
            // NOTE: master13 L-CARD-TEXT: a loaded module's card texts follow the card-text rule.
            let names = crate::card_text::placeholders(&term.text).unwrap_or_default();
            for name in names {
                if values.contains_key(&name) {
                    continue;
                }
                let precision = items(&module.outputs)
                    .iter()
                    .find(|output| output.name == name)
                    .and_then(|output| output.precision)
                    .and_then(|places| u32::try_from(places).ok());
                let state = run.name(&name, &mut Reasons::new())?;
                let shown = state
                    .present()
                    .and_then(|value| value::display(value, precision));
                values.insert(name, shown);
            }
        }
    }
    Ok(values)
}

/// The dynamic value targets of the action `name` whose expression is
/// absent or unknown, which the action leaves unset (master09, "Actions").
fn unset_targets(run: &Run<'_>, name: &str) -> Result<Vec<String>, Fault> {
    let Some((i, action)) = items(&run.module.module().actions)
        .iter()
        .enumerate()
        .find(|(_, action)| action.name == name)
    else {
        return Err(Fault::engine(format!(
            "a rule emits `{name}`, no action or card"
        )));
    };
    let mut unset = Vec::new();
    for (j, value) in items(&action.values).iter().enumerate() {
        let state = run.at(
            &format!("/actions/{i}/values/{j}/expression"),
            &Vec::new(),
            &mut Reasons::new(),
        )?;
        if !matches!(state, State::Present(_)) {
            unset.push(value.target.clone());
        }
    }
    Ok(unset)
}

/// Builds the `EVALUATION_RESULT` (master10).
#[expect(
    clippy::too_many_arguments,
    reason = "the result gathers every part an evaluation produced, each from its own source"
)]
fn build(
    module: &LoadedModule,
    admitted: &Admitted,
    engine: &Engine,
    outcome: Result<Outcome, Fault>,
    collected: Collected,
    mut messages: Vec<EvaluationMessage>,
    used: &BTreeSet<terminology::Question>,
    answers: &Answers,
) -> EvaluationResult {
    let request = &admitted.request;
    let definition = module.module();
    let today = admitted.now.date();
    let review = definition
        .lifecycle
        .as_ref()
        .and_then(|l| l.next_review_date.as_deref())
        .and_then(|d| d.value.parse::<jiff::civil::Date>().ok());
    let mut warnings = Vec::new();
    if review.is_some_and(|review| today > review) {
        warnings.push(warning("review_date_passed"));
    }
    // NOTE: CDS 3.0.0 draft master03, "Lifecycle", and master10: a deprecated module, declared or moved, is evaluated and every result records `module_deprecated`.
    if module.state() == ferrotask_operator_api::lifecycle::LifecycleState::Deprecated {
        warnings.push(warning("module_deprecated"));
    }
    let (outcome, status) = match outcome {
        Ok(outcome) => {
            let status = outcome.status.clone().unwrap_or(EvaluationStatus::Failed);
            (outcome, status)
        }
        Err(fault) => {
            messages.push(EvaluationMessage {
                severity: MessageSeverity::Failure,
                code: fault.code.to_owned(),
                subject: None,
                detail: Some(fault.detail),
            });
            (Outcome::default(), EvaluationStatus::Failed)
        }
    };
    warnings.extend(messages);
    let emitted = |items: Vec<Emitted>| -> Vec<EmittedItem> {
        items
            .into_iter()
            .filter_map(|item| {
                Some(EmittedItem {
                    uuid: Uuid::new_v5(&engine.uid, item.name.as_bytes()).to_string(),
                    rules: openehr_base::containers::NonEmptyVec::try_from(item.rules).ok()?,
                    unset_targets: some(item.unset),
                    name: item.name,
                })
            })
            .collect()
    };
    let mut terminology: BTreeMap<(String, String), i32> = BTreeMap::new();
    for question in used {
        let version = answers
            .get(question)
            .map_or_default(|answer| answer.version.clone());
        *terminology
            .entry((question.reference().to_owned(), version))
            .or_default() += 1;
    }
    EvaluationResult {
        uid: hier_object_id(&engine.uid),
        module: module.module().id.clone(),
        module_digest: module.digest(DigestAlgorithm::Sha256),
        request_id: request.request_id.clone(),
        requested_by: request.requested_by.clone(),
        clinical_use: request.clinical_use,
        subject: request.subject.clone(),
        instant: Iso8601DateTime {
            value: request.instant.value.clone(),
        },
        time_zone: request.time_zone.clone(),
        tzdb_version: engine.tzdb_version.clone(),
        engine: engine.name.clone(),
        parameters: some(admitted.in_force.clone()),
        supplied_inputs: request.inputs.clone().filter(|inputs| !inputs.is_empty()),
        inputs: some(collected.inputs),
        exclusions: some(collected.exclusions),
        requirement_states: some(collected.requirements),
        unmet_requirements: some(outcome.unmet),
        applicability: some(outcome.applicability),
        rule_outcomes: some(outcome.rules),
        table_outcomes: some(outcome.tables),
        outputs: some(outcome.outputs),
        actions: some(emitted(outcome.actions)),
        cards: some(emitted(outcome.cards)),
        terminology: some(
            terminology
                .into_iter()
                .map(|((reference, version), calls)| TerminologyAnswer {
                    reference,
                    version,
                    calls,
                })
                .collect(),
        ),
        messages: some(warnings),
        status,
        context: request.context.as_ref().map(|context| {
            Box::new(EvaluationContext {
                draft_compositions: None,
                ..(**context).clone()
            })
        }),
    }
}

/// A list member of the result: absent when empty.
fn some<T>(list: Vec<T>) -> Option<Vec<T>> {
    (!list.is_empty()).then_some(list)
}

/// A warning message of master10's table.
fn warning(code: &str) -> EvaluationMessage {
    EvaluationMessage {
        severity: MessageSeverity::Warning,
        code: code.to_owned(),
        subject: None,
        detail: None,
    }
}

/// The result's `uid` as a `HIER_OBJECT_ID`.
#[expect(
    clippy::expect_used,
    reason = "a UUID in its hyphenated form is a HIER_OBJECT_ID by BASE's UID_BASED_ID rule"
)]
fn hier_object_id(uid: &Uuid) -> HierObjectId {
    HierObjectId::new(uid.to_string()).expect("a UUID should be a valid HIER_OBJECT_ID")
}
