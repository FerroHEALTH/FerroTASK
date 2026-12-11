// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The conditions a variable read again re-evaluates (PROC 2.0.0 draft,
//! "Data requirements and change detection": only the conditions that read
//! it).

use ferrotask_engine::change::reread::{Armed, reevaluate};
use ferrotask_engine::condition::compile::Condition;
use ferrotask_engine::condition::context::{Origin, PlanContext};
use ferrotask_engine::condition::values::ContextValues;
use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::value::ElValue;

fn context() -> PlanContext {
    let mut builder = PlanContext::builder();
    builder
        .variable("potassium", ElType::Real, Origin::Patient)
        .unwrap();
    builder
        .variable("sodium", ElType::Real, Origin::Patient)
        .unwrap();
    builder
        .boolean_expression("hyperkalaemia", "$potassium > 5.5")
        .unwrap();
    builder.build().unwrap()
}

#[test]
fn only_the_armed_conditions_that_read_the_variable_are_re_evaluated() {
    let context = context();
    let direct = Condition::compile_boolean("$potassium < 3.5", &context).unwrap();
    let other = Condition::compile_boolean("$sodium > 145.0", &context).unwrap();
    let through = Condition::compile_boolean("$hyperkalaemia", &context).unwrap();
    let armed = [
        Armed {
            key: "low",
            condition: &direct,
        },
        Armed {
            key: "sodium",
            condition: &other,
        },
        Armed {
            key: "high",
            condition: &through,
        },
    ];
    let mut values = ContextValues::new(&context);
    values.set("potassium", ElValue::Real(6.1)).unwrap();
    let verdicts = reevaluate(&armed, "potassium", &context, &values).unwrap();
    assert_eq!(
        vec![("low", Some(false)), ("high", Some(true))],
        verdicts
            .into_iter()
            .map(|verdict| (verdict.key, verdict.holds.unwrap()))
            .collect::<Vec<_>>(),
        "the sodium condition reads no potassium and is left alone"
    );
    assert!(
        reevaluate(&armed, "chloride", &context, &values)
            .unwrap()
            .is_empty(),
        "a variable no condition reads re-evaluates nothing"
    );
}
