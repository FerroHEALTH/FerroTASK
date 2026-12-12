// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The checks of a bulk operation (PROC 2.0.0 draft, "Worklist
//! operations", rule W3): a list names at least one task and none twice,
//! and admits only coordination tasks.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::bulk::{BulkRefusal, Member, admit, members};
use ferrotask_engine::perform::work;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use serde_json::{Value, json};

fn member(n: u32, version: i64) -> Member<u32> {
    Member {
        task: n,
        preceding_version: version,
    }
}

fn task(extra: &Value) -> PlanItem {
    let mut item = json!({
        "_type": "PERFORMABLE_TASK",
        "id": "call_back",
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": "call back"},
        "required": true
    });
    if let (Some(item), Some(extra)) = (item.as_object_mut(), extra.as_object()) {
        item.extend(extra.clone());
    }
    serde_json::from_value(item).unwrap()
}

#[test]
fn a_list_names_at_least_one_task_and_none_twice() {
    assert_eq!(Err(BulkRefusal::Empty), members::<u32>(&[]));
    assert_eq!(
        Err(BulkRefusal::Twice(2)),
        members(&[member(1, 0), member(2, 3), member(1, 4)])
    );
    assert_eq!(Ok(()), members(&[member(1, 0), member(2, 3)]));
}

#[test]
fn only_a_coordination_task_is_admitted() {
    let coordination = work(&task(&json!({})), None).unwrap();
    assert_eq!(Ok(()), admit(&coordination));
    let committing = work(
        &task(&json!({"action": {
            "_type": "ENTRY_ACTION",
            "template_id": {"_type": "TEMPLATE_ID", "value": "fluids.administration.v1"}
        }})),
        None,
    )
    .unwrap();
    assert_eq!(
        Err(BulkRefusal::NotCoordination),
        admit(&committing),
        "a task that commits to an EHR needs its performer's own act"
    );
}
