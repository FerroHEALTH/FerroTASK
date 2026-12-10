// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Arbitrary bytes into every entry of the GDL2 expression grammar, and each
//! tree it reads written back and read again. A refusal is the correct
//! answer; a panic, an abort, a hang or a tree that does not read back the
//! same is the bug.

#![no_main]

use ferrotask_gdl2::expression::print::{print_assignment, print_expression, print_statement};
use ferrotask_gdl2::expression::{parse_action, parse_assignment, parse_condition, parse_predicate};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(a) = parse_condition(text) {
        let printed = print_expression(&a.expression);
        assert_eq!(parse_condition(&printed).ok(), Some(a), "{printed}");
    }
    if let Ok(a) = parse_predicate(text, "gt0001") {
        let printed = print_expression(&a.expression);
        assert_eq!(parse_predicate(&printed, "gt0001").ok(), Some(a), "{printed}");
    }
    if let Ok(a) = parse_assignment(text) {
        let printed = print_assignment(&a);
        assert_eq!(parse_assignment(&printed).ok(), Some(a), "{printed}");
    }
    if let Ok(s) = parse_action(text) {
        let printed = print_statement(&s);
        assert_eq!(parse_action(&printed).ok(), Some(s), "{printed}");
    }
});
