// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's PROC 2.0.0 conformance cases (`conformance/tp-cases/`), one
//! or more per rule of the draft's Conformance chapter, held by the pass
//! list `scripts/checks/conformance.sh` renders as the "TP cases" badge.
//!
//! A case is our own format, no specification governs it: a rule, a title,
//! the decision modules it loads (a CDS worked module by `source`, the
//! paired `sepsis_screen` unless it names another, with JSON Patch
//! `edits`), the ADL2 archetypes and templates it
//! loads from `conformance/tp-cases/templates/`, and steps (`load`, `validate`,
//! `set_lifecycle_state`, and `decide`, the decision call at a pointer
//! evaluated against a stubbed service, in the `decide` module) over a
//! definition that is the draft's worked
//! example with JSON Patch edits (RFC 6902 `add`, `replace`, `remove`) or a
//! document of its own, each with the outcome it expects: `accepted`, the
//! refusals by rule, invariant and JSON pointer, or the member the reader
//! refuses. The execution steps `create`, `update`, `activate`,
//! `transition`, `retry` and `replace` run the definition through `ferrotask_engine` and expect
//! the records they make: the `WORK_PLAN_EXECUTION` at JSON pointers, the
//! number of records of each class, the task executions, that no record
//! holds content of the definition, a replacement's links and the events
//! of an update. `transition_table` holds the lifecycle to the
//! transition table the draft's text gives. A `create` step may supply
//! parameter values, and `activate` resolves the focus of each task it
//! reaches against the testkit's fixture CDR, which resolves two synthetic
//! subjects and holds one composition in one EHR. `commit` applies a
//! performer's verb with the entries it committed, each placed against
//! that CDR. `exit` applies the exit the definition arms
//! on a group to the open tasks within it, and `acknowledge_hold` and
//! `expire_hold` end the hold an interrupting exit opened on a person's
//! started task; a person's own end of a held task releases its hold, and
//! an exit settles once its scope has no open task. `perform` applies a
//! performer's verb through the task operation `transition`, with the
//! performer's checks; `aggregate` reads a group's state from its members;
//! `override_choice` checks a performer's choice of another branch; and
//! `add_discretionary` checks an addition against the offer. A case whose
//! `runner` is `store` runs against PostgreSQL in `ferrotask-store`'s
//! `tp_cases` test, which holds its line of the pass list; here its rule
//! counts as covered and its line is kept as listed. A rule whose engine
//! part has not landed is a `pending` line of the pass list naming the
//! issue that builds it.
//!
//! The run is held to the committed list: a case that passes and is not
//! listed, or a listed pass that fails, fails this test, and so does a rule
//! of the draft that has neither a case nor a pending line.
//! `FERROTASK_PASS_LIST=write` rewrites the list from the run.

#![expect(
    clippy::disallowed_types,
    reason = "a case is canonical JSON that the runner edits member by member"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_tp::library::{Library, LoadError};
use ferrotask_tp::template::Templates;
use openehr_cds::draft::cds_3_0::module::module_kind::ModuleKind;
use serde_json::Value;

use ferrotask_engine::execution::{
    Act, Attempt, Caller, Concept, Loaded, OpenTask, Replace, Retry, Source, Work, replace, retry,
};
use ferrotask_engine::exit::{self, Exit, Exited, Settled, SettledItem};
use ferrotask_engine::focus;
use ferrotask_engine::group::aggregate::{self, Member, Progress, Shape};
use ferrotask_engine::group::{choice, discretionary};
use ferrotask_engine::halt::Halts;
use ferrotask_engine::history::Attribution;
use ferrotask_engine::lifecycle::Necessity;
use ferrotask_engine::lifecycle::{
    self, Cause, Commits, Enclosing, EngineMove, Item as LifecycleItem, STATES, Task, WorkedBy,
};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::hold::{self, Answerer};
use ferrotask_engine::patient;
use ferrotask_engine::perform;
use ferrotask_engine::phase::{self, plan_item, repeat_of};
use ferrotask_engine::phase::{Activate, Create, Supplied, Update, activate, create, update};
use ferrotask_engine::repeat::instances;
use ferrotask_testkit::cdr::FixtureCdr;
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::support::Modules;

mod timing;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn corpus() -> PathBuf {
    root().join("conformance/tp-cases")
}

/// Every `*.case.json` under `dir`, by its path relative to the corpus, in
/// order.
fn case_files(dir: &Path, out: &mut BTreeMap<String, PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("the case directory reads")
        .map(|entry| entry.expect("an entry reads").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            case_files(&path, out);
        } else if path.to_string_lossy().ends_with(".case.json") {
            let relative = path
                .strip_prefix(corpus())
                .expect("under the corpus")
                .to_string_lossy()
                .into_owned();
            out.insert(relative, path);
        }
    }
}

/// The rule ids of the draft's Conformance tables, such as `D1` or `E27`.
fn draft_rules() -> BTreeSet<String> {
    let text = std::fs::read_to_string(root().join("docs/drafts/proc/openehr_proc.adoc"))
        .expect("the draft reads");
    text.lines()
        .filter_map(|line| {
            let id = line.strip_prefix('|')?.split(' ').next()?;
            let (letter, number) = id.split_at_checked(1)?;
            (["D", "E", "H", "W", "S"].contains(&letter)
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit()))
            .then(|| id.to_owned())
        })
        .collect()
}

/// Applies the JSON Patch operations `edits` to `document`.
fn patch(document: &mut Value, edits: &[Value]) -> Result<(), String> {
    for edit in edits {
        let op = edit["op"].as_str().ok_or("an edit has no op")?;
        let path = edit["path"].as_str().ok_or("an edit has no path")?;
        let (parent, last) = path
            .rsplit_once('/')
            .ok_or("an edit's path has no member")?;
        let last = last.replace("~1", "/").replace("~0", "~");
        let target = document
            .pointer_mut(parent)
            .ok_or_else(|| format!("no member at {parent}"))?;
        match (op, target) {
            ("add" | "replace", Value::Object(members)) => {
                if op == "replace" && !members.contains_key(&last) {
                    return Err(format!("nothing to replace at {path}"));
                }
                members.insert(last, edit["value"].clone());
            }
            ("add", Value::Array(items)) if last == "-" => items.push(edit["value"].clone()),
            ("add", Value::Array(items)) => {
                let index: usize = last
                    .parse()
                    .map_err(|_bad| format!("bad index in {path}"))?;
                if index > items.len() {
                    return Err(format!("index past the end in {path}"));
                }
                items.insert(index, edit["value"].clone());
            }
            ("replace", Value::Array(items)) => {
                let index: usize = last
                    .parse()
                    .map_err(|_bad| format!("bad index in {path}"))?;
                *items
                    .get_mut(index)
                    .ok_or_else(|| format!("no item at {path}"))? = edit["value"].clone();
            }
            ("remove", Value::Object(members)) => {
                members
                    .remove(&last)
                    .ok_or_else(|| format!("nothing to remove at {path}"))?;
            }
            ("remove", Value::Array(items)) => {
                let index: usize = last
                    .parse()
                    .map_err(|_bad| format!("bad index in {path}"))?;
                if index >= items.len() {
                    return Err(format!("no item at {path}"));
                }
                items.remove(index);
            }
            _ => return Err(format!("the edit {op} does not apply at {path}")),
        }
    }
    Ok(())
}

/// The definition a step names, as canonical JSON bytes.
fn definition(spec: &Value) -> Result<Vec<u8>, String> {
    let mut document = match (spec.get("base"), spec.get("document")) {
        (Some(base), None) => {
            let name = base.as_str().ok_or("base is no name")?;
            let path = root().join(format!("docs/drafts/proc/examples/{name}.work_plan.json"));
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
        }
        (None, Some(document)) => document.clone(),
        _ => return Err("a definition names exactly one of base and document".to_owned()),
    };
    if let Some(edits) = spec.get("edits") {
        patch(&mut document, edits.as_array().ok_or("edits is no list")?)?;
    }
    serde_json::to_vec(&document).map_err(|e| e.to_string())
}

/// The outcome of a step as the case format writes it.
fn outcome<T>(result: Result<T, LoadError>) -> Value {
    match result {
        Ok(_) => Value::from("accepted"),
        Err(LoadError::Read(error)) => serde_json::json!({ "unread": error.pointer() }),
        Err(LoadError::Refused(refusals)) => {
            let refused: Vec<Value> = refusals
                .iter()
                .map(|refusal| {
                    let mut entry = serde_json::json!({
                        "rule": refusal.rule().to_string(),
                        "path": refusal.path,
                    });
                    if let Some(invariant) = refusal.invariant() {
                        entry["invariant"] = invariant.into();
                    }
                    entry
                })
                .collect();
            serde_json::json!({ "refused": refused })
        }
        Err(other) => serde_json::json!({ "error": other.to_string() }),
    }
}

fn module_kind(kind: &str) -> Result<ModuleKind, String> {
    match kind {
        "decision" => Ok(ModuleKind::Decision),
        "calculator" => Ok(ModuleKind::Calculator),
        "library" => Ok(ModuleKind::Library),
        other => Err(format!("no module kind {other}")),
    }
}

/// What the execution steps of one case have made so far.
#[derive(Default)]
struct Run {
    plan: Option<WorkPlan>,
    execution: Option<WorkPlanExecution>,
    plans: Vec<TaskPlanExecution>,
    groups: Vec<GroupExecution>,
    tasks: Vec<TaskExecution>,
    replacement: Option<Value>,
    events: Vec<Value>,
    holds: Vec<Hold>,
    exits: Vec<PendingExit>,
    values: Vec<Supplied>,
    timing: timing::Timing,
    bound: Vec<ContextValue>,
    next_uid: u32,
    additions: BTreeMap<(String, String), u32>,
}

/// An exit of a group whose scope still has an open task.
struct PendingExit {
    group: HierObjectId,
    outcome: ExitOutcome,
    open: Vec<HierObjectId>,
}

impl Run {
    /// Every record the steps made but the work plan execution, by class.
    fn records(&self) -> Vec<(&'static str, Value)> {
        let json = |record: Result<Value, serde_json::Error>| record.expect("a record serialises");
        self.plans
            .iter()
            .map(|plan| ("TASK_PLAN_EXECUTION", json(serde_json::to_value(plan))))
            .chain(
                self.groups
                    .iter()
                    .map(|group| ("GROUP_EXECUTION", json(serde_json::to_value(group)))),
            )
            .chain(
                self.tasks
                    .iter()
                    .map(|task| ("TASK_EXECUTION", json(serde_json::to_value(task)))),
            )
            .collect()
    }

    fn mint(&mut self) -> HierObjectId {
        self.next_uid += 1;
        HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{:012}", self.next_uid))
            .expect("a UUID is a HIER_OBJECT_ID")
    }
}

/// The members of a definition no execution record may hold (rule E1).
const DEFINITION_MEMBERS: [&str; 5] = ["plans", "body", "members", "context", "definition_id"];

/// Whether `record` holds a member of a definition anywhere.
fn holds_definition(record: &Value) -> bool {
    match record {
        Value::Object(members) => members.iter().any(|(name, value)| {
            DEFINITION_MEMBERS.contains(&name.as_str()) || holds_definition(value)
        }),
        Value::Array(items) => items.iter().any(holds_definition),
        _ => false,
    }
}

/// The outcome of an execution step: `accepted` with what the step's
/// `expect` asks to see, or the refusal.
fn records_outcome(run: &Run, expect: &Value) -> Value {
    let Some(execution) = &run.execution else {
        return Value::from("no execution");
    };
    let execution = serde_json::to_value(execution).expect("a record serialises");
    let mut got = serde_json::Map::new();
    if let Some(pointers) = expect.get("execution").and_then(Value::as_object) {
        let seen: serde_json::Map<String, Value> = pointers
            .keys()
            .map(|pointer| {
                (
                    pointer.clone(),
                    execution.pointer(pointer).cloned().unwrap_or(Value::Null),
                )
            })
            .collect();
        got.insert("execution".to_owned(), Value::Object(seen));
    }
    if expect.get("counts").is_some() {
        let mut counts = serde_json::Map::new();
        for (class, _) in &run.records() {
            let count = counts.entry((*class).to_owned()).or_insert(Value::from(0));
            *count = Value::from(count.as_u64().unwrap_or_default() + 1);
        }
        got.insert("counts".to_owned(), Value::Object(counts));
    }
    if expect.get("holds_no_definition").is_some() {
        let holds = holds_definition(&execution)
            || run
                .records()
                .iter()
                .any(|(_, record)| holds_definition(record));
        got.insert("holds_no_definition".to_owned(), Value::from(!holds));
    }
    if expect.get("tasks").is_some() {
        let mut tasks: Vec<Value> = run
            .tasks
            .iter()
            .map(|task| {
                serde_json::json!([
                    task.item_id,
                    task.execution_number,
                    task.state.as_str(),
                    task.retry_of.is_some()
                ])
            })
            .collect();
        tasks.sort_by_key(ToString::to_string);
        got.insert("tasks".to_owned(), Value::Array(tasks));
    }
    lists(run, expect, &mut got);
    timing::lists(run, expect, &mut got);
    if expect.get("events").is_some() {
        got.insert("events".to_owned(), Value::Array(run.events.clone()));
    }
    if expect.get("replacement").is_some() {
        got.insert(
            "replacement".to_owned(),
            run.replacement.clone().unwrap_or(Value::Null),
        );
    }
    Value::Object(got)
}

/// The per-record lists an execution step's `expect` asks to see: the
/// holds, the groups, the tasks' EHRs and their committed entries.
fn lists(run: &Run, expect: &Value, got: &mut serde_json::Map<String, Value>) {
    if expect.get("holds").is_some() {
        let holds = run
            .holds
            .iter()
            .map(|hold| {
                let item = run
                    .tasks
                    .iter()
                    .find(|task| task.uid == hold.task_execution)
                    .map(|task| task.item_id.clone());
                serde_json::json!([item, hold.state.as_str()])
            })
            .collect();
        got.insert("holds".to_owned(), Value::Array(holds));
    }
    if expect.get("groups").is_some() {
        let mut groups: Vec<Value> = run
            .groups
            .iter()
            .map(|group| serde_json::json!([group.item_id, group.state.as_str()]))
            .collect();
        groups.sort_by_key(ToString::to_string);
        got.insert("groups".to_owned(), Value::Array(groups));
    }
    if expect.get("ehrs").is_some() {
        let mut ehrs: Vec<Value> = run
            .tasks
            .iter()
            .map(|task| {
                serde_json::json!([task.item_id, task.ehr_id.as_ref().map(HierObjectId::value)])
            })
            .collect();
        ehrs.sort_by_key(ToString::to_string);
        got.insert("ehrs".to_owned(), Value::Array(ehrs));
    }
    if expect.get("bound").is_some() {
        let bound = run
            .bound
            .iter()
            .map(|value| {
                let instance = value.scope.as_ref().and_then(|scope| {
                    run.tasks
                        .iter()
                        .find(|task| &task.uid == scope)
                        .map(|task| (task.item_id.clone(), task.iteration))
                        .or_else(|| {
                            run.groups
                                .iter()
                                .find(|group| &group.uid == scope)
                                .map(|group| (group.item_id.clone(), group.iteration))
                        })
                });
                serde_json::json!([instance, value.variable, value.value])
            })
            .collect();
        got.insert("bound".to_owned(), Value::Array(bound));
    }
    if expect.get("entries").is_some() {
        let mut entries: Vec<Value> = run
            .tasks
            .iter()
            .filter_map(|task| {
                let entries = task.entries.as_ref()?;
                Some(serde_json::json!([task.item_id, entries.len()]))
            })
            .collect();
        entries.sort_by_key(ToString::to_string);
        got.insert("entries".to_owned(), Value::Array(entries));
    }
}

/// Runs the execution step `step` of a case.
fn execute(run: &mut Run, step: &Value, action: &str) -> Result<Value, String> {
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: step["at"]
            .as_str()
            .unwrap_or("2027-01-04T12:00:00Z")
            .to_owned(),
    };
    let act = Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    match action {
        "create" => create_step(run, step, act),
        "activate" => activate_step(run, step, act),
        "transition" => transition_step(run, step),
        "retry" => retry_step(run, step, act),
        "replace" => replace_step(run, step, act),
        "update" => update_step(run, step, act),
        "transition_table" => transition_table_step(),
        "exit" => exit_step(run, step),
        "join" => join_step(run, step),
        "acknowledge_hold" => hold_step(run, step, true),
        "expire_hold" => hold_step(run, step, false),
        "commit" => commit_step(run, step),
        "perform" => perform_step(run, step, &act),
        "aggregate" => aggregate_step(run, step),
        "override_choice" => override_step(run, step),
        "add_discretionary" => discretionary_step(run, step),
        "tick" => timing::tick(run, step),
        "notify" => timing::notify(run, step),
        "appointment" => timing::appointment(run, step),
        other => Err(format!("no action {other}")),
    }
}

/// The newest execution of the task `item`.
fn latest<'a>(run: &'a mut Run, item: &str) -> Result<&'a mut TaskExecution, String> {
    run.tasks
        .iter_mut()
        .filter(|task| task.item_id == item)
        .max_by_key(|task| task.execution_number)
        .ok_or_else(|| format!("no task execution of {item}"))
}

/// Runs a `transition` step: a performer's verb, or the engine's when the
/// step's `cause` is `availability`, on execution `number` of `item`, or its newest, held to the transition table of "Task lifecycle".
fn transition_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("a transition names its item")?;
    let verb: TaskTransition =
        serde_json::from_value(step["verb"].clone()).map_err(|e| e.to_string())?;
    let task = match step.get("number").and_then(Value::as_i64) {
        Some(number) => run
            .tasks
            .iter_mut()
            .find(|task| task.item_id == item && i64::from(task.execution_number) == number)
            .ok_or_else(|| format!("no execution {number} of {item}"))?,
        None => latest(run, item)?,
    };
    let person = LifecycleItem::Task(Task {
        worked_by: WorkedBy::Person,
        commits: Commits::NotToEhr,
    });
    // NOTE: the case format's own: `availability` is the engine's move when start conditions hold.
    let cause = match step.get("cause").and_then(Value::as_str) {
        Some("availability") => Cause::Engine(EngineMove::Availability),
        _ => Cause::Performer,
    };
    let now = now(step)?;
    match lifecycle::transition(person, &task.state, &verb, &cause) {
        Ok(to) => {
            timing::stamp_move(task, &verb, &to, &now);
            task.state = to;
            let uid = task.uid.clone();
            ended(run, &uid)?;
            timing::item_moved(run, &uid, &now)?;
            timing::iterate(run, &uid, &now)?;
            timing::moved(run, &now)?;
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(refusal) => Ok(serde_json::json!({ "error": refusal.to_string() })),
    }
}

/// The instant a case's step takes effect: its `at`, or the fixed instant.
fn now(step: &Value) -> Result<ZonedDateTime, String> {
    let at = step["at"].as_str().unwrap_or("2027-01-04T12:00:00Z");
    at.parse::<jiff::Timestamp>()
        .map_err(|e| e.to_string())?
        .in_tz("UTC")
        .map_err(|e| e.to_string())
}

/// The exit the definition arms on the plan item `item`.
fn exit_spec(run: &Run, item: &str) -> Result<ExitSpec, String> {
    fn find<'a>(value: &'a Value, item: &str) -> Option<&'a Value> {
        match value {
            Value::Object(members) => {
                if members.get("id").and_then(Value::as_str) == Some(item) {
                    return members.get("exit");
                }
                members.values().find_map(|value| find(value, item))
            }
            Value::Array(values) => values.iter().find_map(|value| find(value, item)),
            _ => None,
        }
    }
    let plan = serde_json::to_value(run.plan.as_ref().ok_or("exit before create")?)
        .map_err(|e| e.to_string())?;
    let spec = find(&plan, item).ok_or_else(|| format!("{item} arms no exit"))?;
    serde_json::from_value(spec.clone()).map_err(|e| e.to_string())
}

/// Whether the task execution `task` lies within the group execution `group`.
fn within(run: &Run, task: &TaskExecution, group: &HierObjectId) -> bool {
    let mut parent = task.parent.as_ref();
    for _ in 0..=run.groups.len() {
        let Some(uid) = parent else {
            return false;
        };
        if uid == group {
            return true;
        }
        parent = run
            .groups
            .iter()
            .find(|candidate| &candidate.uid == uid)
            .and_then(|candidate| candidate.parent.as_ref());
    }
    false
}

/// Runs an `exit` step: the exit the definition arms on the group `item`,
/// triggered by a notification, over the open tasks within it, each a
/// person's.
fn exit_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("an exit names its item")?;
    let attribution = Attribution::new(
        EventSource::Notification,
        Some(PartyProxy::PartySelf(PartySelf { external_ref: None })),
    )
    .map_err(|e| e.to_string())?;
    if let Some(error) = exit_group(run, item, attribution, &now(step)?)? {
        return Ok(serde_json::json!({ "error": error }));
    }
    Ok(records_outcome(run, &step["expect"]))
}

/// Applies the exit the definition arms on the group `item`, caused as
/// `attribution` says, at `now`; the engine's refusal when it refuses.
fn exit_group(
    run: &mut Run,
    item: &str,
    attribution: Attribution,
    now: &ZonedDateTime,
) -> Result<Option<String>, String> {
    let spec = exit_spec(run, item)?;
    let group = run
        .groups
        .iter()
        .find(|group| group.item_id == item)
        .cloned()
        .ok_or_else(|| format!("no group execution of {item}"))?;
    let execution = run.execution.clone().ok_or("exit before create")?;
    let open: Vec<TaskExecution> = run
        .tasks
        .iter()
        .filter(|task| within(run, task, &group.uid))
        .filter(|task| lifecycle::outcome(&task.state).is_ok_and(|outcome| !outcome.is_terminal()))
        .cloned()
        .collect();
    let scope: Vec<OpenTask<'_>> = open
        .iter()
        .map(|execution| OpenTask {
            execution,
            work: Work::Person,
            commits: Commits::NotToEhr,
        })
        .collect();
    let mut next = run.next_uid;
    let exited = exit::exit(
        &Exit {
            spec: &spec,
            item: Exited::Group(&group),
            scope: &scope,
            work_plan_execution: &execution.uid,
            attribution,
            proposal: None,
            now,
        },
        &mut || {
            next += 1;
            HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next:012}"))
                .expect("a UUID is a HIER_OBJECT_ID")
        },
    );
    run.next_uid = next;
    let exiting = match exited {
        Ok(exiting) => exiting,
        Err(error) => return Ok(Some(error.to_string())),
    };
    for moved in exiting.tasks {
        if let Some(task) = run.tasks.iter_mut().find(|task| task.uid == moved.uid) {
            *task = moved;
        }
    }
    run.holds.extend(exiting.holds);
    match exiting.settled {
        Some(settled) => settle(run, settled),
        None => run.exits.push(PendingExit {
            group: group.uid.clone(),
            outcome: spec.outcome,
            open: exiting.open,
        }),
    }
    Ok(None)
}

/// Runs a `join` step: the state of the parallel repeat `item` over its
/// instances, each a person's task, cancelling the open instances its end
/// closes that nobody started.
fn join_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("a join names its item")?;
    let plan = run.plan.clone().ok_or("join before create")?;
    let repeat = plan_item(&plan, item)
        .and_then(repeat_of)
        .cloned()
        .ok_or_else(|| format!("{item} is no repeat"))?;
    let mut instances: Vec<usize> = (0..run.tasks.len())
        .filter(|index| run.tasks[*index].item_id == item)
        .collect();
    instances.sort_by_key(|index| run.tasks[*index].execution_number);
    let members: Vec<Member> = instances
        .iter()
        .map(|index| {
            let task = &run.tasks[*index];
            Member {
                state: task.state.clone(),
                required: Necessity::Required,
                progress: match task.state {
                    TaskState::Planned => Progress::NotEnabled,
                    TaskState::Available => Progress::Enabled,
                    _ => Progress::Started,
                },
                ended_at: Some(i64::from(task.execution_number)),
            }
        })
        .collect();
    let joined = match instances::join(&repeat, &members) {
        Ok(joined) => joined,
        Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
    };
    let person = LifecycleItem::Task(Task {
        worked_by: WorkedBy::Person,
        commits: Commits::NotToEhr,
    });
    for closed in joined.close {
        let index = instances[closed];
        let task = &mut run.tasks[index];
        task.state = lifecycle::transition(
            person,
            &task.state,
            &TaskTransition::Cancel,
            &Cause::Engine(EngineMove::JoinCompleted),
        )
        .map_err(|e| e.to_string())?;
    }
    let mut got = records_outcome(run, &step["expect"]);
    if let Value::Object(members) = &mut got {
        members.insert("repeat".to_owned(), Value::from(joined.state.as_str()));
    }
    Ok(got)
}

/// Writes the group an exit settled.
fn settle(run: &mut Run, settled: Settled) {
    if let SettledItem::Group(exited) = settled.item
        && let Some(group) = run.groups.iter_mut().find(|group| group.uid == exited.uid)
    {
        *group = exited;
    }
}

/// The task execution `uid` may have ended: its open hold is released,
/// and each exit whose scope has no open task left settles.
fn ended(run: &mut Run, uid: &HierObjectId) -> Result<(), String> {
    let terminal = |run: &Run, uid: &HierObjectId| {
        run.tasks.iter().any(|task| {
            &task.uid == uid
                && lifecycle::outcome(&task.state).is_ok_and(lifecycle::Outcome::is_terminal)
        })
    };
    if !terminal(run, uid) {
        return Ok(());
    }
    let now = now(&Value::Null)?;
    for hold in run
        .holds
        .iter_mut()
        .filter(|hold| &hold.task_execution == uid && hold.state == HoldState::Open)
    {
        let released = hold::release(
            hold,
            Stamp {
                sequence: 0,
                now: &now,
            },
        )
        .map_err(|e| e.to_string())?;
        *hold = released.hold;
    }
    let mut pending = std::mem::take(&mut run.exits);
    let mut settled = Vec::new();
    pending.retain(|exit| {
        let done = exit.open.iter().all(|open| terminal(run, open));
        if done {
            settled.push((exit.group.clone(), exit.outcome.clone()));
        }
        !done
    });
    run.exits = pending;
    for (uid, outcome) in settled {
        let group = run
            .groups
            .iter()
            .find(|group| group.uid == uid)
            .cloned()
            .ok_or("no exited group")?;
        let done =
            exit::settle(Exited::Group(&group), &outcome, &now).map_err(|e| e.to_string())?;
        settle(run, done);
    }
    Ok(())
}

/// Runs an `acknowledge_hold` step by the held task's owner, or an
/// `expire_hold` step at the step's `at`, on the open hold of the newest
/// execution of `item`.
fn hold_step(run: &mut Run, step: &Value, acknowledge: bool) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("a hold step names its item")?;
    let task = latest(run, item)?.clone();
    let index = run
        .holds
        .iter()
        .position(|hold| hold.task_execution == task.uid && hold.state == HoldState::Open)
        .ok_or_else(|| format!("no open hold on {item}"))?;
    let now = now(step)?;
    let stamp = Stamp {
        sequence: 0,
        now: &now,
    };
    let person = Task {
        worked_by: WorkedBy::Person,
        commits: Commits::NotToEhr,
    };
    let hold = &run.holds[index];
    let result = if acknowledge {
        hold::acknowledge(
            hold,
            Answerer::Owner,
            PartyProxy::PartySelf(PartySelf { external_ref: None }),
            person,
            &task.state,
            stamp,
        )
    } else {
        hold::expire(hold, person, &task.state, stamp)
    };
    let ended_hold = match result {
        Ok(ended_hold) => ended_hold,
        Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
    };
    run.holds[index] = ended_hold.hold;
    if let Some(applied) = ended_hold.applied {
        latest(run, item)?.state = applied.to;
        ended(run, &task.uid)?;
    }
    Ok(records_outcome(run, &step["expect"]))
}

/// The testkit's fixture CDR.
fn fixture_cdr() -> Result<FixtureCdr, String> {
    FixtureCdr::from_dir(&root().join("tools/ferrotask-testkit/fixtures/cdr"))
        .map_err(|e| e.to_string())
}

/// Runs a `commit` step: a performer's verb on the newest execution of
/// `item` with the entries it committed, by version uid, refused when one
/// is not held in the EHR of the task's patient.
fn commit_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("a commit names its item")?;
    let verb: TaskTransition =
        serde_json::from_value(step["verb"].clone()).map_err(|e| e.to_string())?;
    let entries = step["entries"]
        .as_array()
        .ok_or("a commit lists its entries")?
        .iter()
        .map(|version| {
            serde_json::from_value::<LocatableRef>(serde_json::json!({
                "_type": "LOCATABLE_REF",
                "namespace": "local",
                "type": "OBSERVATION",
                "id": {"_type": "OBJECT_VERSION_ID", "value": version},
            }))
            .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, String>>()?;
    let execution = run.execution.clone().ok_or("commit before create")?;
    let groups = run.groups.clone();
    let task = latest(run, item)?;
    let home = patient::home(&execution, task, &groups).cloned();
    let cdr = fixture_cdr()?;
    let placement = tokio::runtime::Builder::new_current_thread()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(patient::place(&cdr, home.as_ref(), entries))
        .map_err(|e| e.to_string())?;
    let entries = match placement.into_entries() {
        Ok(entries) => entries,
        Err(refusal) => return Ok(serde_json::json!({ "error": refusal.to_string() })),
    };
    let person = LifecycleItem::Task(Task {
        worked_by: WorkedBy::Person,
        commits: Commits::ToEhr,
    });
    match lifecycle::transition(person, &task.state, &verb, &Cause::Performer) {
        Ok(to) => {
            task.state = to;
            task.entries = Some(entries);
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(refusal) => Ok(serde_json::json!({ "error": refusal.to_string() })),
    }
}

/// Runs a `perform` step: a performer's verb on the newest execution of
/// `item` through the task operation `transition` of "Service model", with
/// the step's coded `reason`, so the performer's checks the table leaves to
/// the caller apply (a `start_early` its override allows, no `cancel` of a
/// required task).
fn perform_step(run: &mut Run, step: &Value, act: &Act<'_>) -> Result<Value, String> {
    let item = step["item"]
        .as_str()
        .ok_or("a perform step names its item")?;
    let verb: TaskTransition =
        serde_json::from_value(step["verb"].clone()).map_err(|e| e.to_string())?;
    let reason: Option<DvCodedText> = step
        .get("reason")
        .map(|reason| serde_json::from_value(reason.clone()).map_err(|e| e.to_string()))
        .transpose()?;
    let plan = run.plan.clone().ok_or("perform before create")?;
    let work = perform::work_of(&plan, &[], item).ok_or_else(|| format!("{item} is no task"))?;
    let now = now(step)?;
    let task = latest(run, item)?.clone();
    let request = perform::Transition {
        task: &task,
        work: &work,
        verb: &verb,
        entries: Vec::new(),
        rights: perform::Rights::default(),
        act: Act {
            caller: act.caller,
            at: act.at,
            reason: reason.as_ref(),
        },
        comment: None,
        now: &now,
    };
    match perform::transition(&request) {
        Ok(done) => {
            let uid = done.task.uid.clone();
            *latest(run, item)? = done.task;
            ended(run, &uid)?;
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(refusal) => Ok(serde_json::json!({ "error": refusal.to_string() })),
    }
}

/// Runs an `aggregate` step: the state of each task group execution
/// `items` names, read from its member executions in the definition's
/// member order by "Aggregate state", with each open member its end closes
/// cancelled as the engine's move.
fn aggregate_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let plan = run.plan.clone().ok_or("aggregate before create")?;
    for item in step["items"]
        .as_array()
        .ok_or("an aggregate step lists its items")?
    {
        let item = item.as_str().ok_or("an item is no id")?;
        let definition = match plan_item(&plan, item) {
            Some(PlanItem::TaskGroup(group)) => group,
            Some(_) => return Err(format!("{item} is no task group")),
            None => plan
                .plans
                .iter()
                .map(|task_plan| &task_plan.body)
                .find(|body| body.id == item)
                .ok_or_else(|| format!("{item} is no task group"))?,
        };
        let group = run
            .groups
            .iter()
            .find(|group| group.item_id == item)
            .cloned()
            .ok_or_else(|| format!("no group execution of {item}"))?;
        let mut members = Vec::new();
        let mut closable = Vec::new();
        for (order, member) in definition.members.iter().enumerate() {
            let id = discretionary::item_id(member);
            let required = if plan_required(member) {
                Necessity::Required
            } else {
                Necessity::Optional
            };
            let state = if let Some(task) = run
                .tasks
                .iter()
                .filter(|task| task.item_id == id && task.parent.as_ref() == Some(&group.uid))
                .max_by_key(|task| task.execution_number)
            {
                closable.push(Some(task.uid.clone()));
                task.state.clone()
            } else if let Some(sub) = run
                .groups
                .iter()
                .find(|sub| sub.item_id == id && sub.parent.as_ref() == Some(&group.uid))
            {
                closable.push(None);
                sub.state.clone()
            } else {
                continue;
            };
            let terminal = lifecycle::outcome(&state)
                .map_err(|e| e.to_string())?
                .is_terminal();
            members.push(Member {
                progress: match state {
                    TaskState::Planned => Progress::NotEnabled,
                    TaskState::Available => Progress::Enabled,
                    _ => Progress::Started,
                },
                state,
                required,
                ended_at: terminal.then(|| i64::try_from(order).unwrap_or(i64::MAX)),
            });
        }
        let aggregate = match Shape::of(definition).map_err(|e| e.to_string())? {
            Shape::Sequential => aggregate::sequential(&members),
            Shape::Parallel(join) => aggregate::parallel(join, &members),
        }
        .map_err(|e| e.to_string())?;
        let person = LifecycleItem::Task(Task {
            worked_by: WorkedBy::Person,
            commits: Commits::NotToEhr,
        });
        for index in aggregate.close {
            let Some(Some(uid)) = closable.get(index) else {
                continue;
            };
            if let Some(task) = run.tasks.iter_mut().find(|task| &task.uid == uid) {
                task.state = lifecycle::transition(
                    person,
                    &task.state,
                    &TaskTransition::Cancel,
                    &Cause::Engine(EngineMove::ScopeEnded),
                )
                .map_err(|e| e.to_string())?;
            }
        }
        if let Some(stored) = run.groups.iter_mut().find(|stored| stored.uid == group.uid) {
            stored.state = aggregate.state;
        }
    }
    Ok(records_outcome(run, &step["expect"]))
}

/// Runs an `override_choice` step: a performer's choice of the branch
/// `requested` over the branch `chosen` of the choice group `item`, whose
/// body has got as far as `body` (`not_enabled`, `enabled` or `started`),
/// with the step's coded `reason`, checked by the group's `override`
/// (`CHOICE_GROUP`; "Aggregate state", choosing a branch).
fn override_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("an override names its item")?;
    let plan = run.plan.clone().ok_or("override before create")?;
    let Some(PlanItem::ChoiceGroup(group)) = plan_item(&plan, item) else {
        return Err(format!("{item} is no choice group"));
    };
    let reason: Option<DvCodedText> = step
        .get("reason")
        .map(|reason| serde_json::from_value(reason.clone()).map_err(|e| e.to_string()))
        .transpose()?;
    let body = match step["body"].as_str() {
        Some("not_enabled") => Progress::NotEnabled,
        Some("enabled") => Progress::Enabled,
        Some("started") => Progress::Started,
        _ => return Err("an override states how far the chosen body has got".to_owned()),
    };
    let chosen = step["chosen"]
        .as_str()
        .ok_or("an override names the chosen branch")?;
    let requested = step["requested"]
        .as_str()
        .ok_or("an override names the requested branch")?;
    Ok(
        match choice::override_branch(group, chosen, requested, body, reason.as_ref()) {
            Ok(branch) => serde_json::json!({ "chosen": branch }),
            Err(refusal) => serde_json::json!({ "error": refusal.to_string() }),
        },
    )
}

/// Runs an `add_discretionary` step: `add_discretionary_item` of the offer
/// whose item is `offer` to the open execution of the task group `item`, by
/// a performer holding `roles` (each `value`, `terminology` and `code`) who
/// is the group's performer when `performs_group` is true, checked against
/// the offer's `authorised_roles` and `max_additions` (`DISCRETIONARY_ITEM`).
fn discretionary_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("an addition names its group")?;
    let offer_id = step["offer"]
        .as_str()
        .ok_or("an addition names its offer")?;
    let plan = run.plan.clone().ok_or("addition before create")?;
    let group = match plan_item(&plan, item) {
        Some(PlanItem::TaskGroup(group)) => group,
        Some(_) => return Err(format!("{item} is no task group")),
        None => plan
            .plans
            .iter()
            .map(|task_plan| &task_plan.body)
            .find(|body| body.id == item)
            .ok_or_else(|| format!("{item} is no task group"))?,
    };
    let offer = group
        .discretionary_items
        .iter()
        .flatten()
        .find(|offer| discretionary::item_id(&offer.item) == offer_id)
        .ok_or_else(|| format!("{item} offers no {offer_id}"))?;
    let execution = run
        .groups
        .iter()
        .find(|group| group.item_id == item)
        .ok_or_else(|| format!("no group execution of {item}"))?;
    let enclosing = if lifecycle::outcome(&execution.state)
        .map_err(|e| e.to_string())?
        .is_terminal()
    {
        Enclosing::Ended
    } else {
        Enclosing::Open
    };
    let roles = step["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|role| {
            serde_json::from_value::<DvCodedText>(serde_json::json!({
                "_type": "DV_CODED_TEXT",
                "value": role["value"],
                "defining_code": {
                    "_type": "CODE_PHRASE",
                    "terminology_id": {"_type": "TERMINOLOGY_ID", "value": role["terminology"]},
                    "code_string": role["code"],
                },
            }))
            .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, String>>()?;
    let requester = discretionary::Requester {
        roles: &roles,
        performs_group: if step["performs_group"].as_bool() == Some(true) {
            discretionary::Performs::Group
        } else {
            discretionary::Performs::Other
        },
    };
    let key = (execution.uid.value().to_owned(), offer_id.to_owned());
    let added = run.additions.get(&key).copied().unwrap_or_default();
    Ok(
        match discretionary::admit(offer, enclosing, None, &requester, added) {
            Ok(()) => {
                run.additions.insert(key, added + 1);
                serde_json::json!({ "added": added + 1 })
            }
            Err(refusal) => serde_json::json!({ "error": refusal.to_string() }),
        },
    )
}

/// `PLAN_ITEM._required_` of a member.
fn plan_required(item: &PlanItem) -> bool {
    match item {
        PlanItem::ChoiceGroup(item) => item.required,
        PlanItem::DecisionTask(item) => item.required,
        PlanItem::ExternalRequestTask(item) => item.required,
        PlanItem::HandOffTask(item) => item.required,
        PlanItem::PerformableTask(item) => item.required,
        PlanItem::SubPlanTask(item) => item.required,
        PlanItem::SystemRequestTask(item) => item.required,
        PlanItem::TaskGroup(item) => item.required,
    }
}

/// Whether the group execution `parent`, when there is one, is open.
fn enclosing(run: &Run, parent: Option<&HierObjectId>) -> Result<Enclosing, String> {
    let Some(parent) = parent else {
        return Ok(Enclosing::Open);
    };
    let group = run
        .groups
        .iter()
        .find(|group| &group.uid == parent)
        .ok_or("no enclosing group")?;
    Ok(
        if lifecycle::outcome(&group.state)
            .map_err(|e| e.to_string())?
            .is_terminal()
        {
            Enclosing::Ended
        } else {
            Enclosing::Open
        },
    )
}

/// Runs a `retry` step on the newest execution of `item`.
fn retry_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("a retry names its item")?;
    let old = latest(run, item)?.clone();
    let enclosing = enclosing(run, old.parent.as_ref())?;
    let attempt = if run
        .tasks
        .iter()
        .any(|task| task.retry_of.as_ref() == Some(&old.uid))
    {
        Attempt::Retried
    } else {
        Attempt::Latest
    };
    let status = run
        .execution
        .as_ref()
        .ok_or("retry before create")?
        .status
        .clone();
    let uid = run.mint();
    match retry(&Retry {
        old: &old,
        execution: &status,
        enclosing,
        attempt,
        number: old.execution_number + 1,
        uid,
        act,
    }) {
        Ok(retried) => {
            let uid = retried.execution.uid.clone();
            run.tasks.push(retried.execution);
            timing::armed_at(run, &uid, &now(step)?)?;
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(error) => Ok(serde_json::json!({ "error": error.to_string() })),
    }
}

/// Runs a `replace` step: `replace_execution` by the step's definition id,
/// recording whether the two executions and their events name each other.
fn replace_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let execution = run.execution.clone().ok_or("replace before create")?;
    let definition: DefinitionId = serde_json::from_value(serde_json::json!({
        "_type": "DEFINITION_ID",
        "value": step["definition_id"].as_str().ok_or("a replace names its definition_id")?
    }))
    .map_err(|e| e.to_string())?;
    let (uid, head) = (run.mint(), run.mint());
    let mut next = run.next_uid;
    let open: Vec<OpenTask<'_>> = run
        .tasks
        .iter()
        .filter(|task| lifecycle::outcome(&task.state).is_ok_and(|outcome| !outcome.is_terminal()))
        .map(|task| OpenTask {
            execution: task,
            work: Work::Person,
            commits: Commits::NotToEhr,
        })
        .collect();
    let replaced = replace(
        &Replace {
            old: &execution,
            plans: &run.plans,
            tasks: &open,
            definition: &definition,
            loaded: Loaded::Usable,
            concept: Concept::Same,
            manifest: None,
            modules: None,
            uid: uid.clone(),
            history_head: head,
            act,
        },
        &mut || {
            next += 1;
            HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next:012}"))
                .expect("a UUID is a HIER_OBJECT_ID")
        },
    );
    drop(open);
    run.next_uid = next;
    let replaced = match replaced {
        Ok(replaced) => replaced,
        Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
    };
    let old = &replaced.old.execution;
    let old_event_names_new = replaced.old.events.iter().any(|event| {
        let event = serde_json::to_value(event).expect("an event serialises");
        event["target"]["value"] == old.uid.value()
            && event["related_execution"]["value"] == uid.value()
    });
    run.replacement = Some(serde_json::json!({
        "old_status": old.status.as_str(),
        "new_status": replaced.new.status.as_str(),
        "old_names_new": old.replaced_by.as_ref() == Some(&uid) && old_event_names_new,
        "new_names_old": replaced.new.replaces.as_ref() == Some(&old.uid)
            && replaced.created.replaces.as_ref() == Some(&old.uid),
        "holds": replaced.old.holds.len()
    }));
    for task in &replaced.old.tasks {
        if let Some(stored) = run.tasks.iter_mut().find(|stored| stored.uid == task.uid) {
            stored.clone_from(task);
        }
    }
    run.execution = Some(replaced.old.execution);
    Ok(records_outcome(run, &step["expect"]))
}

/// The verbs of the `TASK_TRANSITION` set.
const VERBS: [&str; 12] = [
    "enable",
    "start_early",
    "commence",
    "complete",
    "finish",
    "suspend",
    "resume",
    "release",
    "cancel",
    "abandon",
    "fail",
    "mark_in_error",
];

/// The rows of the draft's transition table, read from its text: each
/// (from, verb) pair it names.
fn draft_rows() -> Result<BTreeSet<(String, String)>, String> {
    let text = std::fs::read_to_string(root().join("docs/drafts/proc/openehr_proc.adoc"))
        .map_err(|e| e.to_string())?;
    let start = text
        .find("==== Transitions")
        .ok_or("the draft has no Transitions section")?;
    let section = text
        .get(start..)
        .and_then(|rest| rest.split("==== State machine").next())
        .ok_or("the Transitions section does not end")?;
    let mut rows = BTreeSet::new();
    for line in section.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let (Some(from), Some(verb)) = (cells.get(1), cells.get(2)) else {
            continue;
        };
        let verb = verb.trim_matches('`');
        if !VERBS.contains(&verb) {
            continue;
        }
        if from.starts_with("any state but") {
            for state in STATES.iter().filter(|s| **s != TaskState::EnteredInError) {
                rows.insert((state.as_str().to_owned(), verb.to_owned()));
            }
        } else {
            rows.insert((from.trim_matches('`').to_owned(), verb.to_owned()));
        }
    }
    Ok(rows)
}

/// Runs a `transition_table` step: every (state, verb) pair outside the
/// draft's table is refused for every cause, and the step reports how many
/// rows the table has and whether every pair outside it was refused.
fn transition_table_step() -> Result<Value, String> {
    let rows = draft_rows()?;
    let causes = [Cause::Performer, Cause::Engine(EngineMove::Availability)];
    let mut refused_all = true;
    for state in &STATES {
        for verb in VERBS {
            if rows.contains(&(state.as_str().to_owned(), verb.to_owned())) {
                continue;
            }
            let verb: TaskTransition =
                serde_json::from_value(Value::from(verb)).map_err(|e| e.to_string())?;
            for item in [
                LifecycleItem::Task(Task {
                    worked_by: WorkedBy::Person,
                    commits: Commits::NotToEhr,
                }),
                LifecycleItem::Group,
            ] {
                for cause in &causes {
                    if lifecycle::transition(item, state, &verb, cause).is_ok() {
                        refused_all = false;
                    }
                }
            }
        }
    }
    Ok(serde_json::json!({
        "rows": rows.len(),
        "outside_refused": refused_all
    }))
}

/// Runs an `update` step: `update_execution` with the step's parameters
/// and `timeline_origin`, reporting the classes of the events it records.
fn update_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let (Some(plan), Some(execution)) = (run.plan.clone(), run.execution.clone()) else {
        return Err("update before create".to_owned());
    };
    let parameters: Vec<Supplied> = step
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|parameter| Supplied {
            name: parameter["name"].as_str().unwrap_or_default().to_owned(),
            r#type: parameter["type"].as_str().unwrap_or_default().to_owned(),
            value: parameter["value"].clone(),
        })
        .collect();
    let timeline_origin = step
        .get("timeline_origin")
        .and_then(Value::as_str)
        .map(|value| Iso8601DateTime {
            value: value.to_owned(),
        });
    match update(&Update {
        execution: &execution,
        definition: &plan,
        parameters: &parameters,
        based_on: None,
        encounter: None,
        timeline_origin,
        act,
    }) {
        Ok(updated) => {
            run.events = updated
                .events
                .iter()
                .map(|event| {
                    serde_json::to_value(event).expect("an event serialises")["_type"].clone()
                })
                .collect();
            run.execution = Some(updated.execution);
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(error) => Ok(serde_json::json!({ "error": error.to_string() })),
    }
}

/// Runs a `create` step: `create_execution` over the step's definition.
fn create_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let plan: WorkPlan =
        serde_json::from_slice(&definition(&step["definition"])?).map_err(|e| e.to_string())?;
    let modules = step.get("modules").map(|ids| {
        ids.as_array()
            .into_iter()
            .flatten()
            .map(|id| {
                serde_json::from_value::<ModuleId>(
                    serde_json::json!({"_type": "MODULE_ID", "value": id}),
                )
                .expect("a module id")
            })
            .collect()
    });
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let parameters = step
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|parameter| {
            Ok(Supplied {
                name: parameter["name"]
                    .as_str()
                    .ok_or("a parameter has a name")?
                    .to_owned(),
                r#type: parameter["type"]
                    .as_str()
                    .ok_or("a parameter has a type")?
                    .to_owned(),
                value: parameter["value"].clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let uid = run.mint();
    let head = run.mint();
    let created = create(
        &Create {
            definition: &plan,
            content_hash: "ab",
            loaded: Loaded::Usable,
            manifest: None,
            modules,
            subject_kind: &plan.subject_kind,
            subject: &subject,
            ehr_id: (plan.subject_kind == SubjectKind::Individual).then(|| run.mint()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &parameters,
            uid,
            history_head: head,
            act,
        },
        &Halts::none(),
    );
    match created {
        Ok(created) => {
            run.execution = Some(created.execution);
            run.plan = Some(plan);
            run.values = created.values;
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(error) => Ok(serde_json::json!({ "error": error.to_string() })),
    }
}

/// Runs an `activate` step over the execution the case created.
fn activate_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let (Some(plan), Some(execution)) = (run.plan.clone(), run.execution.clone()) else {
        return Err("activate before create".to_owned());
    };
    let reach_act = act.clone();
    let origin = match phase::origin(&plan, &execution, &run.values) {
        Ok(origin) => origin,
        Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
    };
    let mut next = run.next_uid;
    let activated = activate(
        &Activate {
            execution: &execution,
            definition: &plan,
            task_definitions: &[],
            content_hash: "ab",
            origin,
            act,
        },
        &Halts::none(),
        &mut || {
            next += 1;
            HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next:012}"))
                .expect("a UUID is a HIER_OBJECT_ID")
        },
    );
    run.next_uid = next;
    match activated {
        Ok(mut activated) => {
            let cdr = fixture_cdr()?;
            let now = now(step)?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .map_err(|e| e.to_string())?;
            let mut next = run.next_uid;
            let instanced = runtime.block_on(instances::reached(
                &cdr,
                &plan,
                &run.values,
                &mut activated.reached,
                instances::Reach {
                    work_plan_execution: &execution.uid,
                    act: &reach_act,
                    task_definitions: &[],
                    now: &now,
                },
                &mut || {
                    next += 1;
                    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next:012}"))
                        .expect("a UUID is a HIER_OBJECT_ID")
                },
            ));
            run.next_uid = next;
            match instanced {
                Ok(bound) => run.bound.extend(bound),
                Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
            }
            let resolved = runtime.block_on(focus::reached(
                &cdr,
                &plan,
                &run.values,
                &mut activated.reached,
                &now,
            ));
            if let Err(error) = resolved {
                return Ok(serde_json::json!({ "error": error.to_string() }));
            }
            timing::reached(
                run,
                &plan,
                &activated.execution,
                &mut activated.reached,
                &mut activated.events,
                &activated.plans,
            )?;
            run.plans.extend(activated.plans);
            run.groups.extend(activated.reached.groups);
            run.tasks.extend(activated.reached.tasks);
            run.execution = Some(activated.execution);
            timing::moved(run, &now)?;
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(error) => Ok(serde_json::json!({ "error": error.to_string() })),
    }
}

/// Runs one case; `Ok` when every step has its expected outcome.
fn run(case: &Value) -> Result<(), String> {
    let mut modules = Modules::default();
    for module in case["modules"].as_array().ok_or("modules is no list")? {
        let id = module["id"].as_str().ok_or("a module has no id")?;
        let mut source = Modules::source(module["source"].as_str().unwrap_or("sepsis_screen"));
        if let Some(edits) = module.get("edits") {
            patch(&mut source, edits.as_array().ok_or("edits is no list")?)?;
        }
        modules.add_json(
            id,
            module_kind(module["kind"].as_str().unwrap_or_default())?,
            source,
        );
    }
    let sources = case.get("templates").map_or(Ok(Vec::new()), |names| {
        names
            .as_array()
            .ok_or("templates is no list")?
            .iter()
            .map(|name| {
                let name = name.as_str().ok_or("a template is no name")?;
                let path = corpus().join("templates").join(name);
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
            })
            .collect::<Result<Vec<_>, String>>()
    })?;
    let templates = Templates::load(sources.iter().map(String::as_str))
        .map_err(|refusal| format!("the templates do not load: {refusal:?}"))?;
    let mut library = Library::new();
    let mut execution = Run::default();
    for (index, step) in case["steps"]
        .as_array()
        .ok_or("steps is no list")?
        .iter()
        .enumerate()
    {
        let got = match step["action"].as_str().unwrap_or_default() {
            "load" => outcome(library.load(
                &definition(&step["definition"])?,
                &modules,
                &ProcExpressions,
                &templates,
            )),
            "validate" => outcome(library.validate(
                &definition(&step["definition"])?,
                &modules,
                &ProcExpressions,
                &templates,
            )),
            "decide" => {
                let bytes = definition(&step["definition"])?;
                let document: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                crate::decide::step(&document, step)?
            }
            "set_lifecycle_state" => outcome(library.set_lifecycle_state(
                step["id"].as_str().ok_or("no id")?,
                step["state"].as_str().ok_or("no state")?,
            )),
            action @ ("create" | "activate" | "transition" | "retry" | "replace" | "update"
            | "transition_table" | "commit" | "perform" | "aggregate"
            | "override_choice" | "add_discretionary" | "exit" | "join"
            | "acknowledge_hold" | "expire_hold" | "tick" | "notify" | "appointment") => {
                execute(&mut execution, step, action)
                    .map_err(|error| format!("step {index}: {error}"))?
            }
            other => return Err(format!("step {index}: no action {other}")),
        };
        if got != step["expect"] {
            return Err(format!(
                "step {index}: expected {}, got {got}",
                step["expect"]
            ));
        }
    }
    Ok(())
}

/// The line a store case not yet listed is written with.
const STORE_RUN: &str = "runs in ferrotask-store's tp_cases under FERROTASK_E2E=1";

/// The pass list as written: each case path with its listed result, the
/// pending lines by rule, and the total.
#[derive(Debug, Default)]
struct PassList {
    passes: BTreeSet<String>,
    fails: BTreeMap<String, String>,
    pending: BTreeMap<String, String>,
    total: Option<usize>,
}

fn read_pass_list(text: &str) -> PassList {
    let mut list = PassList::default();
    for line in text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if let Some(total) = line.strip_prefix("total ") {
            list.total = total.parse().ok();
        } else if let Some(rest) = line.strip_prefix("fail ") {
            let (path, reason) = rest.split_once(": ").unwrap_or((rest, ""));
            list.fails.insert(path.to_owned(), reason.to_owned());
        } else if let Some(rest) = line.strip_prefix("pending ") {
            let (rule, reason) = rest.split_once(": ").unwrap_or((rest, ""));
            list.pending.insert(rule.to_owned(), reason.to_owned());
        } else {
            list.passes.insert(line.to_owned());
        }
    }
    list
}

fn write_pass_list(
    results: &BTreeMap<String, Result<(), String>>,
    pending: &BTreeMap<String, String>,
) -> String {
    let mut out = String::from(
        "# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: BUSL-1.1\n",
    );
    for (path, result) in results {
        match result {
            Ok(()) => writeln!(out, "{path}"),
            Err(reason) => writeln!(out, "fail {path}: {}", reason.replace('\n', " ")),
        }
        .expect("writes to a string");
    }
    for (rule, reason) in pending {
        writeln!(out, "pending {rule}: {reason}").expect("writes to a string");
    }
    writeln!(out, "total {}", results.len() + pending.len()).expect("writes to a string");
    out
}

#[test]
fn the_cases_hold_to_the_pass_list() {
    let mut files = BTreeMap::new();
    case_files(&corpus().join("cases"), &mut files);
    let mut results = BTreeMap::new();
    let mut stored = BTreeSet::new();
    let mut covered = BTreeSet::new();
    for (path, file) in &files {
        let case: Value = serde_json::from_slice(&std::fs::read(file).expect("the case reads"))
            .unwrap_or_else(|error| panic!("{path} is no JSON: {error}"));
        covered.insert(case["rule"].as_str().unwrap_or_default().to_owned());
        if case["runner"] == "store" {
            stored.insert(path.clone());
        } else {
            results.insert(path.clone(), run(&case));
        }
    }
    let list_path = corpus().join("pass-list.txt");
    let committed = std::fs::read_to_string(&list_path).unwrap_or_default();
    let list = read_pass_list(&committed);
    // NOTE: the case format's own: a store case runs in ferrotask-store's `tp_cases`, which holds its line.
    for path in &stored {
        let listed = match list.fails.get(path) {
            Some(reason) => Err(reason.clone()),
            None if list.passes.contains(path) => Ok(()),
            None => Err(STORE_RUN.to_owned()),
        };
        results.insert(path.clone(), listed);
    }
    let expected = write_pass_list(&results, &list.pending);
    if std::env::var("FERROTASK_PASS_LIST").as_deref() == Ok("write") {
        std::fs::write(&list_path, &expected).expect("the pass list writes");
        return;
    }
    let mut problems = Vec::new();
    for (path, result) in results.iter().filter(|(path, _)| !stored.contains(*path)) {
        match (result, list.passes.contains(path)) {
            (Ok(()), false) => problems.push(format!("{path} passes and is not listed as a pass")),
            (Err(reason), true) => {
                problems.push(format!("{path} is listed as a pass and fails: {reason}"));
            }
            _ => {}
        }
    }
    for listed in list.passes.iter().chain(list.fails.keys()) {
        if !results.contains_key(listed) {
            problems.push(format!("{listed} is listed and has no case file"));
        }
    }
    for rule in list.pending.keys() {
        if covered.contains(rule) {
            problems.push(format!("{rule} has a case and is still pending"));
        }
    }
    for rule in draft_rules() {
        if !covered.contains(&rule) && !list.pending.contains_key(&rule) {
            problems.push(format!("{rule} has neither a case nor a pending line"));
        }
    }
    if list.total != Some(results.len() + list.pending.len()) {
        problems.push(format!(
            "the total {:?} is not the {} cases and pending rules",
            list.total,
            results.len() + list.pending.len()
        ));
    }
    assert!(
        problems.is_empty(),
        "the TP cases disagree with {}; rerun with FERROTASK_PASS_LIST=write after review:\n{}",
        list_path.display(),
        problems.join("\n")
    );
}
