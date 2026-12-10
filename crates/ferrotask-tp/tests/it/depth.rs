// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nesting bound: the deepest definition of each nesting shape reads on
//! the reader's own thread, and one level more is refused before the typed
//! read with the pointer of the first container past the bound.

use ferrotask_tp::depth::MAX_DEPTH;
use ferrotask_tp::read::{ReadErrorKind, read_work_plan};

const TEXT: &str = r#"{"_type": "DV_TEXT", "value": "x"}"#;

/// A task plan whose group holds `inner`, a plan item.
fn task_plan(inner: Option<&str>) -> String {
    let members = inner.map_or_else(String::new, |i| format!(r#", "members": [{i}]"#));
    format!(
        r#"{{"_type": "TASK_PLAN", "name": {TEXT}, "archetype_node_id": "at0001", "description": {TEXT},
            "definition": {{"_type": "TASK_GROUP", "name": {TEXT}, "archetype_node_id": "at0002",
                "description": {TEXT}{members}}}}}"#
    )
}

/// One level of a shape around `inner`: a plan item holding the next level.
type Shape = fn(Option<&str>) -> String;

fn hand_off(inner: Option<&str>) -> String {
    format!(
        r#"{{"_type": "DISPATCHABLE_TASK", "name": {TEXT}, "archetype_node_id": "at0003",
            "description": {TEXT}, "wait": true, "action": {{"_type": "HAND_OFF", "name": {TEXT},
            "archetype_node_id": "at0004", "target": {}}}}}"#,
        task_plan(inner)
    )
}

fn sub_plan(inner: Option<&str>) -> String {
    format!(
        r#"{{"_type": "PERFORMABLE_TASK", "name": {TEXT}, "archetype_node_id": "at0003",
            "description": {TEXT}, "action": {{"_type": "SUB_PLAN", "name": {TEXT},
            "archetype_node_id": "at0004", "target": {}}}}}"#,
        task_plan(inner)
    )
}

fn group(inner: Option<&str>) -> String {
    let members = inner.map_or_else(String::new, |i| format!(r#", "members": [{i}]"#));
    format!(
        r#"{{"_type": "TASK_GROUP", "name": {TEXT}, "archetype_node_id": "at0005",
            "description": {TEXT}{members}}}"#
    )
}

/// A work plan nesting `levels` levels of `shape`.
fn work_plan(shape: Shape, levels: usize) -> Vec<u8> {
    let mut item: Option<String> = None;
    for _ in 0..levels {
        item = Some(shape(item.as_deref()));
    }
    format!(
        r#"{{"_type": "WORK_PLAN", "name": {TEXT}, "archetype_node_id": "at0000",
            "original_language": {{"_type": "CODE_PHRASE",
                "terminology_id": {{"_type": "TERMINOLOGY_ID", "value": "ISO_639-1"}}, "code_string": "en"}},
            "plans": [], "calendar": {{"_type": "PLAN_CALENDAR"}}, "timeline": {{"_type": "PLAN_TIMELINE"}},
            "top_level_plans": [{}]}}"#,
        task_plan(item.as_deref())
    )
    .into_bytes()
}

/// The most levels of `shape` a work plan holds within the bound.
fn deepest(shape: Shape) -> usize {
    let mut levels = 0;
    while !matches!(
        read_work_plan(&work_plan(shape, levels + 1))
            .map_err(|e| matches!(e.kind(), ReadErrorKind::TooDeep)),
        Err(true)
    ) {
        levels += 1;
    }
    levels
}

#[test]
fn the_deepest_definition_of_each_shape_reads_and_one_level_more_is_refused() {
    let shapes: [(&str, Shape); 3] = [
        ("hand-off", hand_off),
        ("sub-plan", sub_plan),
        ("group", group),
    ];
    for (name, shape) in shapes {
        let levels = deepest(shape);
        assert!(levels > 0, "{name}: the bound admits one level");
        let at = read_work_plan(&work_plan(shape, levels));
        assert!(at.is_ok(), "{name}: {levels} levels read: {:?}", at.err());
        let below = read_work_plan(&work_plan(shape, levels - 1));
        assert!(below.is_ok(), "{name}: {} levels read", levels - 1);
        let over =
            read_work_plan(&work_plan(shape, levels + 1)).expect_err("one level more is refused");
        assert!(
            matches!(over.kind(), ReadErrorKind::TooDeep),
            "{name}: {over}"
        );
        assert!(
            over.pointer()
                .starts_with("/top_level_plans/0/definition/members/0/"),
            "{name}: {}",
            over.pointer()
        );
        assert_eq!(
            over.pointer().matches('/').count(),
            MAX_DEPTH,
            "{name}: the pointer names the container at level {}",
            MAX_DEPTH + 1
        );
    }
}
