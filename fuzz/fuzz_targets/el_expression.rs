// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Arbitrary text into the EL check FerroTASK reads conditions with: the
//! `openehr-lang` parser, the drafts' profile and the type check, in a scope
//! of context variables of the kinds the drafts' examples declare, against
//! each declared type a condition or a definition takes. A refusal is the
//! correct answer; a panic is the bug.

#![no_main]

use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_tp::source::{ExpressionCheck, ExpressionScope};
use libfuzzer_sys::fuzz_target;

/// The declared types an expression is checked against.
const DECLARED: [&str; 4] = ["Boolean", "Integer", "Real", "Iso8601_date_time"];

fuzz_target!(|data: &[u8]| {
    let Ok(expression) = std::str::from_utf8(data) else {
        return;
    };
    let scope = ExpressionScope {
        variables: [
            ("flag", "Boolean"),
            ("count", "Integer"),
            ("score", "Real"),
            ("label", "String"),
            ("lactate", "DV_QUANTITY"),
            ("diagnosis", "DV_CODED_TEXT"),
            ("onset", "Iso8601_date_time"),
            ("birth", "Iso8601_date"),
            ("task", "HIER_OBJECT_ID"),
        ]
        .into_iter()
        .map(|(name, ty)| (name.to_owned(), ty.to_owned()))
        .collect(),
    };
    for declared in DECLARED {
        let _checked = ProcExpressions.check(expression, declared, &scope);
    }
});
