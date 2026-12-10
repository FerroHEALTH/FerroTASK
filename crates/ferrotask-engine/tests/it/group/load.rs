// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What section 7.4 reads of a `TASK_GROUP` at load, and what it refuses:
//! an execution rule (#137), values outside the PROC sets, an unset
//! `override_type` read as `prohibited`, a refused `CHOICE_GROUP.timeout`
//! next state, and a `prohibited` group holding a care-changing task no
//! performer can end (#112).

use ferrotask_engine::group::load::{LoadRefusal, TaskFacts, shape};
use ferrotask_engine::group::{Choice, Kind, Mode, Override};
use openehr_proc::v1_7::task_planning::definition::plan_item::PlanItem;
use openehr_proc::v1_7::task_planning::definition::task_group::TaskGroup;
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle;
fn text(value: &str) -> String {
    format!(r#"{{ "_type": "DV_TEXT", "value": "{value}" }}"#)
}

/// A performable task whose node id is `name`.
fn task(name: &str) -> String {
    format!(
        r#"{{ "_type": "PERFORMABLE_TASK", "name": {t}, "archetype_node_id": "{name}",
             "description": {t},
             "action": {{ "_type": "DEFINED_ACTION", "name": {t}, "archetype_node_id": "at0002" }} }}"#,
        t = text(name)
    )
}

fn adhoc_branch(tasks: &[&str]) -> String {
    let members: Vec<String> = tasks.iter().map(|t| task(t)).collect();
    format!(
        r#"{{ "_type": "ADHOC_BRANCH", "name": {t}, "archetype_node_id": "at0003",
             "description": {t}, "members": [{m}] }}"#,
        t = text("branch"),
        m = members.join(",")
    )
}

/// An `ADHOC_GROUP` with the attributes `extra`, a JSON member list, over
/// two branches.
fn adhoc(extra: &str) -> TaskGroup {
    let group = format!(
        r#"{{ "_type": "ADHOC_GROUP", "name": {t}, "archetype_node_id": "at0004",
             "description": {t}, {parallel}
             "members": [{a}, {b}] {extra} }}"#,
        t = text("group"),
        parallel = if extra.contains("execution_type") {
            ""
        } else {
            r#""execution_type": "parallel","#
        },
        a = adhoc_branch(&["a1", "a2"]),
        b = adhoc_branch(&["b1"]),
    );
    serde_json::from_str(&group).expect("an ADHOC_GROUP")
}

/// A plain `TASK_GROUP` with the attributes `extra` over three tasks.
fn plain(extra: &str) -> TaskGroup {
    let group = format!(
        r#"{{ "_type": "TASK_GROUP", "name": {t}, "archetype_node_id": "at0005",
             "description": {t}, "members": [{a}, {b}, {c}] {extra} }}"#,
        t = text("group"),
        a = task("a"),
        b = task("b"),
        c = task("c"),
    );
    serde_json::from_str(&group).expect("a TASK_GROUP")
}

/// The task whose node id is `name` changes care with no performer.
fn unattended(name: &'static str) -> impl Fn(&PlanItem) -> TaskFacts {
    move |item| {
        let named = match item {
            PlanItem::PerformableTask(t) => t.archetype_node_id == name,
            _ => false,
        };
        TaskFacts {
            changes_care: named,
            performer: !named,
        }
    }
}

fn attended(_: &PlanItem) -> TaskFacts {
    TaskFacts {
        changes_care: true,
        performer: true,
    }
}

#[test]
fn a_plain_group_is_sequential_or_parallel_by_its_mode() {
    let sequential = plain("");
    let read = shape(&sequential, attended).expect("loads");
    assert_eq!(read.kind, Kind::Sequential);
    assert_eq!(read.branches.len(), 1);
    assert_eq!(read.branches[0].len(), 3);
    let parallel =
        plain(r#", "execution_type": "parallel", "concurrency_mode": "or_first_completed""#);
    let read = shape(&parallel, attended).expect("loads");
    assert_eq!(read.kind, Kind::Parallel(Mode::OrFirstCompleted));
    assert_eq!(read.branches.len(), 3, "each member is a branch");
    let missing = plain(r#", "execution_type": "parallel""#);
    assert_eq!(
        shape(&missing, attended),
        Err(LoadRefusal::ConcurrencyMode(None))
    );
}

#[test]
fn an_unset_override_type_is_read_as_prohibited() {
    let group = adhoc("");
    let read = shape(&group, attended).expect("loads");
    assert_eq!(read.kind, Kind::Choice(Choice::Adhoc, Override::Prohibited));
    assert_eq!(
        read.branches.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![2, 1]
    );
    let allowed = adhoc(r#", "override_type": "allowed_with_reason""#);
    assert_eq!(
        shape(&allowed, attended).expect("loads").kind,
        Kind::Choice(Choice::Adhoc, Override::AllowedWithReason)
    );
}

#[test]
fn a_prohibited_group_with_an_unattended_care_changing_task_is_refused() {
    for extra in [r#", "override_type": "prohibited""#, ""] {
        let group = adhoc(extra);
        assert_eq!(
            shape(&group, unattended("a2")),
            Err(LoadRefusal::ProhibitedUnattended { branch: 0 }),
            "{extra}"
        );
        assert!(
            shape(&group, attended).is_ok(),
            "a performer can end every task"
        );
    }
    let allowed = adhoc(r#", "override_type": "allowed""#);
    assert!(
        shape(&allowed, unattended("b1")).is_ok(),
        "only prohibited refuses"
    );
}

#[test]
fn an_execution_rule_refuses_the_group() {
    let group = plain(r#", "execution_rules": [{ "_type": "EXECUTION_RULE" }]"#);
    assert_eq!(shape(&group, attended), Err(LoadRefusal::ExecutionRules));
}

#[test]
fn a_choice_group_is_parallel() {
    let group = adhoc(r#", "execution_type": "sequential""#);
    assert_eq!(shape(&group, attended), Err(LoadRefusal::ChoiceNotParallel));
}

#[test]
fn a_choice_group_timeout_naming_a_refused_state_is_refused() {
    let timeout = |state: TaskLifecycle| {
        format!(
            r#", "timeout": {{ "_type": "TIMER_WAIT",
                 "event": {{ "_type": "TIMER_EVENT", "name": {t}, "archetype_node_id": "at0006",
                            "duration": {{ "value": "PT1H" }} }},
                 "success_action": {{ "_type": "EVENT_ACTION",
                                     "receiver_thread_next_state": {s} }} }}"#,
            t = text("timeout"),
            s = state.value()
        )
    };
    let refused = adhoc(&timeout(TaskLifecycle::Completed));
    assert!(matches!(
        shape(&refused, attended),
        Err(LoadRefusal::TimeoutNextState(_))
    ));
    let loads = adhoc(&timeout(TaskLifecycle::Abandoned));
    assert!(shape(&loads, attended).is_ok());
}
