// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The free variables of an EL tree.
//!
//! A free variable is every `$name` and every unscoped `Feature` with no
//! arguments that no enclosing quantifier binds (`docs/architecture.md`
//! section 5.1). Our own design: the walk is what the automation policy
//! classifies a condition by.

use std::collections::BTreeSet;

use openehr_lang::v1_1::el::ast::{Expr, ExprKind};

/// Returns the free variable names of `tree`, as written.
pub(super) fn free_variables(tree: &Expr) -> BTreeSet<String> {
    let mut walk = Walk {
        bound: Vec::new(),
        free: BTreeSet::new(),
    };
    walk.visit(tree);
    walk.free
}

/// The names the enclosing quantifiers bind, innermost last, and the free
/// names found.
struct Walk {
    bound: Vec<String>,
    free: BTreeSet<String>,
}

impl Walk {
    fn visit(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::BoundVariable(name) => {
                self.free.insert(name.clone());
            }
            ExprKind::Feature {
                scoper: None,
                name,
                args: None,
            } => {
                if !self.bound.contains(name) {
                    self.free.insert(name.clone());
                }
            }
            ExprKind::Feature { scoper, args, .. } => {
                if let Some(scoper) = scoper {
                    self.visit(scoper);
                }
                for arg in args.iter().flatten() {
                    self.visit(arg);
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.visit(left);
                self.visit(right);
            }
            ExprKind::Unary { operand, .. } | ExprKind::Attached(operand) => self.visit(operand),
            ExprKind::Quantified {
                variable,
                collection,
                condition,
                ..
            } => {
                self.visit(collection);
                self.bound.push(variable.clone());
                self.visit(condition);
                self.bound.pop();
            }
            ExprKind::Tuple(items) => {
                for item in items {
                    self.visit(item);
                }
            }
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => {
                self.visit(condition);
                self.visit(then);
                self.visit(otherwise);
            }
            ExprKind::Matches { subject, .. } => self.visit(subject),
            ExprKind::ConditionTable {
                branches,
                otherwise,
            } => {
                for (condition, result) in branches {
                    self.visit(condition);
                    self.visit(result);
                }
                if let Some(otherwise) = otherwise {
                    self.visit(otherwise);
                }
            }
            ExprKind::CaseTable {
                subject,
                branches,
                otherwise,
            } => {
                self.visit(subject);
                for (_, result) in branches {
                    self.visit(result);
                }
                if let Some(otherwise) = otherwise {
                    self.visit(otherwise);
                }
            }
            ExprKind::Literal(_)
            | ExprKind::Structure(_)
            | ExprKind::SelfRef
            | ExprKind::ResultRef
            | ExprKind::TypeRef(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::free_variables;
    use openehr_lang::v1_1::el::ast::parse_expression;
    use std::collections::BTreeSet;

    fn free(source: &str) -> BTreeSet<String> {
        let tree = parse_expression(source).expect("the test expression should parse");
        free_variables(&tree)
    }

    #[test]
    fn every_dollar_name_is_free() {
        assert_eq!(
            BTreeSet::from(["bp_diastolic".to_owned(), "bp_systolic".to_owned()]),
            free("$bp_systolic - $bp_diastolic > 40")
        );
    }

    #[test]
    fn a_quantified_name_is_bound_inside_its_condition_only() {
        assert_eq!(
            BTreeSet::from(["doses".to_owned(), "limit".to_owned()]),
            free("for_all d : $doses ¦ d < $limit")
        );
    }

    #[test]
    fn an_unscoped_feature_outside_a_quantifier_is_free() {
        assert_eq!(
            BTreeSet::from(["d".to_owned(), "doses".to_owned()]),
            free("(for_all d : $doses ¦ d > 0) and d")
        );
    }

    #[test]
    fn a_feature_of_a_value_and_a_call_are_no_free_names() {
        assert_eq!(
            BTreeSet::from(["bp".to_owned()]),
            free("$bp.magnitude > 140")
        );
    }

    #[test]
    fn every_operand_of_a_ternary_is_walked() {
        assert_eq!(
            BTreeSet::from(["a".to_owned(), "b".to_owned(), "c".to_owned()]),
            free("$a ? $b : $c")
        );
    }
}
