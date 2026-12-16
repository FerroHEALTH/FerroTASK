// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The steps that change records beside a move: a commit through the
//! fixture CDR, a retry and a replacement.

use super::*;

use serde_json::Value;

use ferrotask_engine::execution::{
    Act, Attempt, Concept, Loaded, OpenTask, Replace, Retry, Work, replace, retry,
};
use ferrotask_engine::lifecycle::{
    self, Cause, Commits, Enclosing, Item as LifecycleItem, Task, WorkedBy,
};
use ferrotask_engine::patient;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;

/// The testkit's fixture CDR.
pub(super) fn fixture_cdr() -> Result<FixtureCdr, String> {
    FixtureCdr::from_dir(&root().join("tools/ferrotask-testkit/fixtures/cdr"))
        .map_err(|e| e.to_string())
}

/// Runs a `commit` step: a performer's verb on the newest execution of
/// `item` with the entries it committed, by version uid, refused when one
/// is not held in the EHR of the task's patient.
pub(super) fn commit_step(run: &mut Run, step: &Value) -> Result<Value, String> {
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

/// Whether the group execution `parent`, when there is one, is open.
pub(super) fn enclosing(run: &Run, parent: Option<&HierObjectId>) -> Result<Enclosing, String> {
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
pub(super) fn retry_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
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
/// The newer version is the run's plan under that id, and the new
/// execution takes the parameter values the run was created with.
pub(super) fn replace_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let execution = run.execution.clone().ok_or("replace before create")?;
    let id: DefinitionId = serde_json::from_value(serde_json::json!({
        "_type": "DEFINITION_ID",
        "value": step["definition_id"].as_str().ok_or("a replace names its definition_id")?
    }))
    .map_err(|e| e.to_string())?;
    let mut definition = run.plan.clone().ok_or("replace before load")?;
    definition.definition_id = id;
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
            parameters: &run.values,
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
        let event = serde_json::to_value(event.event()).expect("an event serialises");
        event["target"]["value"] == old.uid.value()
            && event["change"]["replaced_by"]["value"] == uid.value()
    });
    run.replacement = Some(serde_json::json!({
        "old_status": old.status.as_str(),
        "new_status": replaced.new.status.as_str(),
        "old_names_new": old.replaced_by.as_ref() == Some(&uid) && old_event_names_new,
        "new_names_old": replaced.new.replaces.as_ref() == Some(&old.uid)
            && serde_json::to_value(replaced.created[0].event()).expect("an event serialises")
                ["change"]["replaces"]["value"]
                == old.uid.value(),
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
