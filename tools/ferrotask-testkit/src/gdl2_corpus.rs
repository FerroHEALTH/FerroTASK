// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The GDL2 corpus runner (`docs/architecture.md` section 14).
//!
//! It reads the patched copies of the two GDL2 corpora that
//! `scripts/vendor/apply-patches.sh` makes, and gives one verdict per case:
//!
//! - each `guidelines/*.test.yml` of gdl-guideline-models: the file reads,
//!   every guideline it names reads and compiles, and every test case
//!   evaluates at the case's clock to its expected outputs;
//! - each GDL2 guideline of the bjornna/gdl2 test resources: it reads and
//!   compiles, since the vendored files carry no inputs or expected outputs.
//!
//! A guideline compiles against the OPTs of the corpus's `templates/`
//! through the fixture definitions, under the runner's terminology mapping
//! and the fixture terminology adapter. Every failing case names the issue
//! that records why. The literal forms of a case file are read as section
//! 14 settles them (Q10). No specification governs the runner: our own
//! design.

#![expect(
    clippy::disallowed_types,
    reason = "a case literal becomes a data value through its canonical JSON, built once per literal in serde_json's tree"
)]

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};

use ferrotask_engine::clock::Clock;
use ferrotask_engine::decision::digest::{DigestKey, KeyRing};
use ferrotask_engine::decision::{Actor, ArtefactRef, Automation, AutomationClass, Snapshots};
use ferrotask_engine::gdl2::compile::fault::{Diagnostic, Fault};
use ferrotask_engine::gdl2::compile::{CompileError, Context, DefinitionPort, Source, compile};
use ferrotask_engine::gdl2::evaluate::{
    DataPort, ElementValue, Entry, Evaluation, OutputData, Read, evaluate,
};
use ferrotask_engine::gdl2::program::{Program, ReadPlan};
use ferrotask_engine::gdl2::types::RmType;
use ferrotask_engine::terminology::mapping::{SystemEntry, SystemMapping};
use openehr_cds::v2_0::guideline::guideline::Guideline;
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::clock::{CaseClock, Corpus as ClockCorpus};
use crate::conformance::Case;
use crate::terminology::FixtureTerminology;

/// The workspace root, relative to this crate's manifest.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The runner's terminology mapping, in the testkit's conformance tree.
const MAPPING: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/conformance/gdl2-corpus/terminology.toml"
);

/// The guideline files of the patched corpora the reader refuses that a
/// case reaches, each with the issue that records why.
pub const REFUSED: &[(&str, u32)] = &[
    // The decision on #52: the engine fixture member test_cases is no GDL2 member.
    ("DAS28-ESR_Calculation.v1.gdl2.json", 52),
    ("BSA_Calculation_using_create2_test.v1.gdl2.json", 321),
    ("BSA_Calculation_using_create_test.v1.gdl2.json", 321),
    ("Diagnostic_criteria_for_preeclampsia.v2.3.gdl2.json", 340),
    ("aha_ap_dental_procedures.v0.gdl2.json", 340),
    ("Newsom_score_non-traumatic_chest_pain.v1.gdl2.json", 341),
    ("PEWS2_for0to3months.v1.gdl2.json", 341),
];

/// The issue of the case files that are not YAML the runner reads.
const UNREAD_CASE_FILES: u32 = 391;

/// The issue of the case files that name an absent guideline id.
const ABSENT_GUIDELINES: u32 = 389;

/// The issue that records the corpora's missing OPTs and the bindings with
/// no `template_id`.
const NO_OPT: u32 = 370;

/// The issue of the runner itself, for a case form it does not read.
const RUNNER: u32 = 52;

/// Why the runner could not run.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RunnerError {
    /// The patch script failed.
    #[error("scripts/vendor/apply-patches.sh failed: {0}")]
    Patches(String),
    /// A corpus file or directory could not be read.
    #[error("cannot read {}", path.display())]
    Io {
        /// The path.
        path: PathBuf,
        /// The failure.
        #[source]
        source: std::io::Error,
    },
    /// The runner's terminology mapping does not read or build.
    #[error("the runner's terminology mapping is refused: {0}")]
    Mapping(String),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> RunnerError + '_ {
    move |source| RunnerError::Io {
        path: path.to_owned(),
        source,
    }
}

/// The patched copies of the two GDL2 corpora, removed when dropped.
#[derive(Debug)]
pub struct Patched {
    root: PathBuf,
}

impl Patched {
    /// Applies the corpus patches into a fresh directory under `target/`.
    ///
    /// # Errors
    ///
    /// Returns [`RunnerError::Patches`] when the script fails.
    pub fn apply() -> Result<Self, RunnerError> {
        let root = Path::new(ROOT)
            .join("target")
            .join("conformance")
            .join(format!("gdl2-specs-{}", std::process::id()));
        let output = std::process::Command::new("bash")
            .arg(Path::new(ROOT).join("scripts/vendor/apply-patches.sh"))
            .arg("--into")
            .arg(&root)
            .args(["gdl-guideline-models", "gdl2-test-resources"])
            .output()
            .map_err(|e| RunnerError::Patches(e.to_string()))?;
        if !output.status.success() {
            return Err(RunnerError::Patches(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        Ok(Self { root })
    }

    /// The patched copy of the corpus `folder`.
    #[must_use]
    pub fn corpus(&self, folder: &str) -> PathBuf {
        self.root.join(folder)
    }
}

impl Drop for Patched {
    fn drop(&mut self) {
        // NOTE: a copy left behind only takes space under target/, so a failed removal is not kept.
        let _removed = std::fs::remove_dir_all(&self.root);
    }
}

/// The runner's test-only terminology mapping (`docs/architecture.md`
/// section 14): the shipped defaults and the ids of the corpora they do not
/// name.
///
/// # Errors
///
/// Returns [`RunnerError::Mapping`] when the file does not read or the
/// mapping does not build.
pub fn mapping() -> Result<SystemMapping, RunnerError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        version: String,
        systems: BTreeMap<String, String>,
    }
    let text = std::fs::read_to_string(MAPPING).map_err(io(Path::new(MAPPING)))?;
    let file: File = toml::from_str(&text).map_err(|e| RunnerError::Mapping(e.to_string()))?;
    let entries = file
        .systems
        .into_iter()
        .map(|(id, uri)| (id, SystemEntry::new(uri)))
        .collect();
    SystemMapping::deployed(Some(&file.version), entries)
        .map_err(|e| RunnerError::Mapping(e.to_string()))
}

/// The OPTs of a corpus's `templates/` that read, by the `template_id` each
/// states.
#[derive(Debug, Default)]
pub struct Definitions(BTreeMap<String, String>);

/// A template id no OPT of the corpus states.
#[derive(Debug, thiserror::Error)]
#[error("the corpus holds no OPT for the template {0}")]
pub struct NoOpt(String);

impl Definitions {
    /// Reads every `*.opt` under `dir`; one that does not read serves no
    /// template.
    ///
    /// # Errors
    ///
    /// Returns [`RunnerError::Io`] when the directory cannot be listed.
    pub fn read(dir: &Path) -> Result<Self, RunnerError> {
        let mut by_id = BTreeMap::new();
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self(by_id)),
            Err(e) => return Err(io(dir)(e)),
        };
        for entry in entries {
            let path = entry.map_err(io(dir))?.path();
            if path.extension().is_none_or(|e| e != "opt") {
                continue;
            }
            let xml = std::fs::read_to_string(&path).map_err(io(&path))?;
            // NOTE: FerroTASK #378: an OPT the reader refuses serves no template, so its guidelines fail as #370's.
            if let Ok(template) = openehr_its::opt14::from_xml(&xml) {
                by_id.insert(template.template_id.value, xml);
            }
        }
        Ok(Self(by_id))
    }
}

impl DefinitionPort for Definitions {
    type Error = NoOpt;

    fn operational_template(
        &self,
        template_id: &str,
    ) -> impl Future<Output = Result<String, NoOpt>> + Send {
        std::future::ready(
            self.0
                .get(template_id)
                .cloned()
                .ok_or_else(|| NoOpt(template_id.to_owned())),
        )
    }
}

/// A case file of gdl-guideline-models.
#[derive(Debug, Deserialize)]
struct CaseFile {
    // NOTE: docs/architecture.md section 14: the clock is the case's sidecar, so this member is read and not used.
    #[serde(default, rename = "current_datetime")]
    _current_datetime: Option<String>,
    guidelines: BTreeMap<String, String>,
    test_cases: Vec<TestCase>,
}

/// One test case: its inputs and expected outputs, by guideline index and
/// then by `gtNNNN|label` key.
#[derive(Debug, Deserialize)]
struct TestCase {
    id: String,
    #[serde(default)]
    input: BTreeMap<String, Option<BTreeMap<String, Option<String>>>>,
    #[serde(default)]
    expected_output: BTreeMap<String, Option<BTreeMap<String, Option<String>>>>,
}

/// One literal of a case file, by its written form (Q10).
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    /// `value|terminology::code|text|`, a `DV_ORDINAL`.
    Ordinal {
        /// The ordinal value.
        value: i64,
        /// The terminology id.
        terminology: String,
        /// The code.
        code: String,
        /// The text.
        text: String,
    },
    /// `terminology::code|text|`, a `DV_CODED_TEXT`.
    Coded {
        /// The terminology id.
        terminology: String,
        /// The code.
        code: String,
        /// The text.
        text: String,
    },
    /// `magnitude,units`, a `DV_QUANTITY`.
    Quantity {
        /// The magnitude.
        magnitude: f64,
        /// The units.
        units: String,
    },
    /// A number with no units, as written: a `DV_COUNT` when it is an
    /// integer, or a proportion.
    Number(String),
    /// `true` or `false`.
    Boolean(bool),
    /// Any other text: a `DV_TEXT`, a date, a date-time or a duration, as
    /// the element's type decides.
    Text(String),
}

impl Literal {
    /// Reads the written form of one case literal.
    #[must_use]
    pub fn read(text: &str) -> Self {
        let text = text.trim();
        if let Some((code_part, rest)) = coded(text) {
            let (terminology, code, label) = (code_part.0, code_part.1, rest);
            return Self::Coded {
                terminology,
                code,
                text: label,
            };
        }
        if let Some((value, rest)) = text.split_once('|')
            && let Ok(value) = value.parse::<i64>()
            && let Some(((terminology, code), label)) = coded(rest)
        {
            return Self::Ordinal {
                value,
                terminology,
                code,
                text: label,
            };
        }
        if let Some((magnitude, units)) = text.split_once(',')
            && let Ok(magnitude) = magnitude.trim().parse::<f64>()
            && !units.trim().is_empty()
        {
            return Self::Quantity {
                magnitude,
                units: units.trim().to_owned(),
            };
        }
        match text {
            "true" => return Self::Boolean(true),
            "false" => return Self::Boolean(false),
            _ => {}
        }
        if text.parse::<f64>().is_ok() {
            return Self::Number(text.to_owned());
        }
        Self::Text(text.to_owned())
    }

    /// The canonical JSON of this literal as a value of one of `types`, or
    /// `None` when it is no form of any of them.
    fn canonical(&self, types: &[RmType]) -> Option<Value> {
        types.iter().find_map(|ty| self.as_type(*ty))
    }

    fn as_type(&self, ty: RmType) -> Option<Value> {
        let code = |terminology: &str, code: &str| json!({"terminology_id": {"value": terminology}, "code_string": code});
        match (ty, self) {
            (
                RmType::DvOrdinal,
                Self::Ordinal {
                    value,
                    terminology,
                    code: c,
                    text,
                },
            ) => Some(json!({
                "_type": "DV_ORDINAL",
                "value": value,
                "symbol": {"_type": "DV_CODED_TEXT", "value": text, "defining_code": code(terminology, c)},
            })),
            (
                RmType::DvCodedText | RmType::DvText,
                Self::Coded {
                    terminology,
                    code: c,
                    text,
                },
            ) => Some(json!({
                "_type": "DV_CODED_TEXT", "value": text, "defining_code": code(terminology, c),
            })),
            (RmType::DvQuantity, Self::Quantity { magnitude, units }) => {
                Some(json!({"_type": "DV_QUANTITY", "magnitude": magnitude, "units": units}))
            }
            (RmType::DvCount, Self::Number(n)) => n
                .parse::<i64>()
                .ok()
                .map(|n| json!({"_type": "DV_COUNT", "magnitude": n})),
            (RmType::DvBoolean, Self::Boolean(b)) => {
                Some(json!({"_type": "DV_BOOLEAN", "value": b}))
            }
            (RmType::DvProportion, Self::Number(n)) => n.parse::<f64>().ok().map(|n| {
                json!({"_type": "DV_PROPORTION", "numerator": n, "denominator": 1.0, "type": 0})
            }),
            (RmType::DvDateTime, Self::Text(t)) if t.contains('T') => {
                Some(json!({"_type": "DV_DATE_TIME", "value": t}))
            }
            (RmType::DvDate, Self::Text(t)) if !t.contains('T') => {
                Some(json!({"_type": "DV_DATE", "value": t}))
            }
            (RmType::DvDuration, Self::Text(t)) if t.starts_with('P') => {
                Some(json!({"_type": "DV_DURATION", "value": t}))
            }
            (RmType::DvText, Self::Text(t)) => Some(json!({"_type": "DV_TEXT", "value": t})),
            _ => None,
        }
    }
}

/// Splits `terminology::code|text|` into its parts.
fn coded(text: &str) -> Option<((String, String), String)> {
    let label = text.strip_suffix('|')?;
    let (head, label) = label.split_once('|')?;
    let (terminology, code) = head.split_once("::")?;
    let simple = |s: &str| !s.is_empty() && !s.contains([' ', ',', '|']);
    (simple(terminology) && simple(code))
        .then(|| ((terminology.to_owned(), code.to_owned()), label.to_owned()))
}

/// The gt-code of a case key, `gtNNNN` or `gtNNNN|label`.
fn gt_code(key: &str) -> &str {
    key.split_once('|').map_or(key, |(code, _)| code).trim()
}

/// The data port of one test case: each `INPUT` binding's one entry, built
/// from the case's literals for its elements.
#[derive(Debug, Default)]
struct CaseData(Vec<(ReadPlan, Read)>);

/// A plan the case data does not hold.
#[derive(Debug, thiserror::Error)]
#[error("the case holds no read for the binding of {0}")]
struct NoRead(String);

impl DataPort for CaseData {
    type Error = NoRead;

    fn read(
        &self,
        _ehr_id: &str,
        plan: &ReadPlan,
    ) -> impl Future<Output = Result<Read, NoRead>> + Send {
        std::future::ready(
            self.0
                .iter()
                .find(|(p, _)| p == plan)
                .map(|(_, read)| read.clone())
                .ok_or_else(|| NoRead(plan.archetype_id.clone())),
        )
    }
}

/// What made a case fail, before it is put in words.
type Failure = String;

/// The case data of `inputs` for `program`.
fn case_data(
    program: &Program,
    inputs: &BTreeMap<String, Option<String>>,
) -> Result<CaseData, Failure> {
    let mut by_code = BTreeMap::new();
    for (key, literal) in inputs {
        if let Some(literal) = literal {
            by_code.insert(gt_code(key), Literal::read(literal));
        }
    }
    let mut reads = Vec::new();
    let mut used = 0;
    for binding in program.bindings.values().filter(|b| b.input) {
        let Some(plan) = &binding.read else {
            continue;
        };
        let mut elements = BTreeMap::new();
        for (code, path) in &binding.elements {
            let Some(literal) = by_code.get(code.as_str()) else {
                continue;
            };
            used += 1;
            let types = program
                .variables
                .get(code)
                .map(|v| v.types.as_slice())
                .unwrap_or_default();
            let canonical = literal.canonical(types).ok_or_else(|| {
                format!("the input {code} is written in no form of {types:?}, Q10 (#{RUNNER})")
            })?;
            let value: DataValue = serde_json::from_value(canonical.clone())
                .map_err(|e| format!("the input {code} is no RM value: {e}, Q10 (#{RUNNER})"))?;
            elements.insert(
                path.clone(),
                ElementValue {
                    canonical: canonical.to_string().into_bytes(),
                    value: Some(value),
                    null_flavor: None,
                },
            );
        }
        let read = if elements.is_empty() {
            Read::Entries(Vec::new())
        } else {
            Read::Entries(vec![Entry {
                composition_version_uid: format!("{}::corpus::1", binding.id),
                elements,
            }])
        };
        reads.push((plan.clone(), read));
    }
    if used < by_code.len() {
        let unbound: Vec<&str> = by_code
            .keys()
            .filter(|code| {
                !program
                    .bindings
                    .values()
                    .any(|b| b.input && b.elements.contains_key(**code))
            })
            .copied()
            .collect();
        return Err(format!(
            "the inputs {unbound:?} name no element of an INPUT binding (#{RUNNER})"
        ));
    }
    Ok(CaseData(reads))
}

/// Whether the output `actual` is the expected literal `expected` as a
/// value of `types`.
fn matches(actual: &DataValue, expected: &Literal, types: &[RmType]) -> bool {
    let Some(canonical) = expected.canonical(types) else {
        return false;
    };
    let Ok(actual) = serde_json::to_value(actual) else {
        return false;
    };
    let field = |v: &Value, k: &str| v.get(k).cloned();
    let number = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64);
    let code = |v: &Value| {
        v.pointer("/defining_code/code_string")
            .or_else(|| v.pointer("/symbol/defining_code/code_string"))
            .cloned()
    };
    match field(&canonical, "_type").as_ref().and_then(Value::as_str) {
        Some("DV_QUANTITY") => {
            number(&actual, "magnitude") == number(&canonical, "magnitude")
                && field(&actual, "units") == field(&canonical, "units")
        }
        Some("DV_ORDINAL") => {
            field(&actual, "value") == field(&canonical, "value")
                && code(&actual) == code(&canonical)
        }
        Some("DV_CODED_TEXT") => code(&actual) == code(&canonical),
        Some("DV_COUNT") => field(&actual, "magnitude") == field(&canonical, "magnitude"),
        Some("DV_PROPORTION") => {
            number(&actual, "numerator") == number(&canonical, "numerator")
                && number(&actual, "denominator") == number(&canonical, "denominator")
        }
        Some(_) => field(&actual, "value") == field(&canonical, "value"),
        None => false,
    }
}

/// Evaluates one test case of `program` and compares its outputs.
async fn run_case(
    program: &Program,
    case: &TestCase,
    index: &str,
    clock: &CaseClock,
) -> Result<(), Failure> {
    let empty = BTreeMap::new();
    let inputs = case
        .input
        .get(index)
        .and_then(Option::as_ref)
        .unwrap_or(&empty);
    let data = case_data(program, inputs)?;
    let keys = DigestKey::new("corpus", &[7u8; 32])
        .map(KeyRing::new)
        .map_err(|e| format!("the digest key: {e}"))?;
    let instant = clock.engine_clock().now();
    let evaluation = Evaluation {
        program,
        artefact: ArtefactRef {
            id: program.id.clone(),
            version_label: String::from("corpus"),
            content_hash: program.key.artefact.as_str().to_owned(),
        },
        ehr_id: "corpus-subject",
        instant: &instant,
        keys: &keys,
        snapshots: Snapshots::Off,
        automation: Automation {
            class: AutomationClass::A2a,
            grant: None,
        },
        actor: Actor::Process {
            process: String::from("gdl2-corpus"),
            approver: String::from("gdl2-corpus"),
        },
    };
    let evaluated = evaluate(evaluation, &data, &FixtureTerminology::new())
        .await
        .map_err(|e| format!("the evaluation fails: {e}"))?;
    let expected = case
        .expected_output
        .get(index)
        .and_then(Option::as_ref)
        .unwrap_or(&empty);
    for (key, literal) in expected {
        let code = gt_code(key);
        let Some(literal) = literal else {
            continue;
        };
        let literal = Literal::read(literal);
        let types = program
            .variables
            .get(code)
            .map(|v| v.types.as_slice())
            .unwrap_or_default();
        let found = evaluated.outputs.iter().find(|o| o.element == code);
        let ok = match found.map(|o| &o.data) {
            Some(OutputData::Known(value)) => matches(value, &literal, types),
            Some(OutputData::Unknown { .. }) | None => false,
        };
        if !ok {
            return Err(format!(
                "the output {code} differs from the expected output"
            ));
        }
    }
    Ok(())
}

/// Every GDL2 guideline file of `dir`, by the `id` member it states, the
/// identifier a case file names it by; a file that states none, or an id
/// another file states too, is left out.
fn guideline_files(dir: &Path) -> Result<BTreeMap<String, PathBuf>, RunnerError> {
    let mut files = BTreeMap::new();
    let mut twice = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io(dir))? {
        let path = entry.map_err(io(dir))?.path();
        if !path.to_string_lossy().ends_with(".json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        // NOTE: a file that is not JSON or states no id names no guideline; the reader's corpus test holds every such file.
        let id = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_owned));
        if let Some(id) = id
            && files.insert(id.clone(), path).is_some()
        {
            twice.push(id);
        }
    }
    for id in twice {
        files.remove(&id);
    }
    Ok(files)
}

/// The issue a reader refusal of `file` falls under, the runner's own when
/// [`REFUSED`] names none, which the runner's test refuses.
fn read_issue(file: &str) -> u32 {
    REFUSED
        .iter()
        .find(|(name, _)| *name == file)
        .map_or(RUNNER, |(_, issue)| *issue)
}

/// Reads and compiles the guideline at `path`.
async fn load(
    path: &Path,
    definitions: &Definitions,
    mapping: &SystemMapping,
) -> Result<(Guideline, Program), Failure> {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let text = std::fs::read_to_string(path).map_err(|e| format!("{file} does not read: {e}"))?;
    let guideline = ferrotask_gdl2::read::read_guideline(&text).map_err(|e| {
        format!(
            "{file} is refused by the reader: {e} (#{})",
            read_issue(&file)
        )
    })?;
    let canonical = ferrotask_gdl2::write::write_guideline(&guideline)
        .map_err(|e| format!("{file} does not write: {e} (#{RUNNER})"))?;
    let terminology = FixtureTerminology::new();
    let context = Context {
        definitions,
        terminology: &terminology,
        mapping,
        translate: false,
    };
    let source = Source {
        canonical: canonical.as_bytes(),
        guideline: &guideline,
    };
    match compile(source, context).await {
        Ok(program) => Ok((guideline, program)),
        Err(CompileError::Definition { template_id, .. }) => Err(format!(
            "{file} names the template {template_id}, for which the corpus holds no OPT (#{NO_OPT})"
        )),
        Err(CompileError::Refused(diagnostics)) => Err(refusal(&file, &diagnostics)),
        Err(other) => Err(format!("{file} does not load: {other} (#{RUNNER})")),
    }
}

/// The reason of a refused load: its first diagnostic and how many follow.
fn refusal(file: &str, diagnostics: &[Diagnostic]) -> Failure {
    let issue = if diagnostics
        .iter()
        .any(|d| matches!(d.fault, Fault::NoTemplate { .. }))
    {
        NO_OPT
    } else {
        RUNNER
    };
    let first = diagnostics
        .first()
        .map(ToString::to_string)
        .unwrap_or_default();
    let more = diagnostics.len().saturating_sub(1);
    format!("{file} is refused at load: {first} and {more} more (#{issue})")
}

/// Runs one case file of gdl-guideline-models.
async fn case_file(
    path: &Path,
    guidelines: &BTreeMap<String, PathBuf>,
    definitions: &Definitions,
    mapping: &SystemMapping,
) -> Result<(), Failure> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("does not read: {e}"))?;
    let file: CaseFile = serde_saphyr::from_str(&text)
        .map_err(|e| format!("the case file does not read: {e} (#{UNREAD_CASE_FILES})"))?;
    let stem = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = stem.strip_suffix(".test.yml").unwrap_or(&stem);
    let clock = CaseClock::for_case(ClockCorpus::GdlGuidelineModels, stem)
        .map_err(|e| format!("the clock sidecar: {e}"))?;
    if file.guidelines.len() != 1 {
        return Err(format!(
            "the case file names {} guidelines, a guideline set (#{RUNNER})",
            file.guidelines.len()
        ));
    }
    let mut programs = Vec::new();
    for (index, id) in &file.guidelines {
        let guideline = guidelines.get(id).ok_or_else(|| {
            format!("no corpus guideline states the id {id} (#{ABSENT_GUIDELINES})")
        })?;
        programs.push((
            index.clone(),
            load(guideline, definitions, mapping).await?.1,
        ));
    }
    for (index, program) in &programs {
        for case in &file.test_cases {
            run_case(program, case, index, &clock)
                .await
                .map_err(|e| format!("case {:?}: {e}", case.id))?;
        }
    }
    Ok(())
}

/// `reason` on one line, its whitespace runs each one space.
fn one_line(reason: &str) -> String {
    reason.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Gives the verdict of every case of both corpora.
///
/// # Errors
///
/// Returns [`RunnerError`] when the corpora or the runner's mapping cannot
/// be read.
pub async fn run(patched: &Patched) -> Result<Vec<Case>, RunnerError> {
    let mapping = mapping()?;
    let models = patched.corpus("gdl-guideline-models");
    let definitions = Definitions::read(&models.join("templates"))?;
    let guideline_dir = models.join("guidelines");
    let guidelines = guideline_files(&guideline_dir)?;
    let mut cases = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&guideline_dir)
        .map_err(io(&guideline_dir))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".test.yml"))
        .collect();
    files.sort();
    for path in files {
        let name = format!(
            "gdl-guideline-models/guidelines/{}",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        cases.push(
            match case_file(&path, &guidelines, &definitions, &mapping).await {
                Ok(()) => Case::pass(name),
                Err(reason) => Case::fail(name, one_line(&reason)),
            },
        );
    }
    let resources = patched
        .corpus("gdl2-test-resources")
        .join("src/test/resources");
    let none = Definitions::default();
    let mut resource_files: Vec<PathBuf> = std::fs::read_dir(&resources)
        .map_err(io(&resources))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".json"))
        .collect();
    resource_files.sort();
    for path in resource_files {
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        if !text.contains("\"definition\"") {
            continue;
        }
        let name = format!(
            "gdl2-test-resources/src/test/resources/{}",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        cases.push(match load(&path, &none, &mapping).await {
            Ok(_) => Case::pass(name),
            Err(reason) => Case::fail(name, one_line(&reason)),
        });
    }
    Ok(cases)
}

/// Runs one case file of gdl-guideline-models against a guideline and the
/// OPTs given, for a test of the evaluation stage.
///
/// # Errors
///
/// Returns why the case file fails, as the pass list would name it.
pub async fn run_case_file(
    case_file_path: &Path,
    guideline: &Path,
    templates: &Path,
) -> Result<(), String> {
    let definitions = Definitions::read(templates).map_err(|e| e.to_string())?;
    let mapping = mapping().map_err(|e| e.to_string())?;
    let mut guidelines = BTreeMap::new();
    let text = std::fs::read_to_string(case_file_path).map_err(|e| e.to_string())?;
    let file: CaseFile = serde_saphyr::from_str(&text).map_err(|e| e.to_string())?;
    for id in file.guidelines.values() {
        guidelines.insert(id.clone(), guideline.to_owned());
    }
    case_file(case_file_path, &guidelines, &definitions, &mapping).await
}
