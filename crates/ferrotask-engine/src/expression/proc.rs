// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The expression check the PROC 2.0.0 loader calls (rule D4).
//!
//! PROC 2.0.0 draft, "The expression profile": an inline expression is
//! checked by the CDS draft's profile and type environment, with the
//! definition's context variables as its scope.

use std::collections::BTreeSet;
use std::error::Error;

use ferrotask_tp::source::{ExpressionCheck, ExpressionScope};

use crate::expression::scope::Scope;
use crate::expression::types::parse_type;
use crate::expression::{check, type_conforms};

/// The [`ExpressionCheck`] of `ferrotask-tp`'s loader.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcExpressions;

impl ExpressionCheck for ProcExpressions {
    fn check(
        &self,
        expression: &str,
        declared: &str,
        openehr_codes: &[&str],
        scope: &ExpressionScope,
    ) -> Result<BTreeSet<String>, Box<dyn Error + Send + Sync>> {
        let mut names = Scope::default();
        for (name, ty) in &scope.variables {
            names.variable(name.clone(), parse_type(ty)?);
        }
        let declared = parse_type(declared)?;
        let checked = check(expression, &names, &declared, openehr_codes)?;
        Ok(checked.features().clone())
    }

    fn conforms(&self, sub: &str, sup: &str) -> bool {
        type_conforms(sub, sup)
    }

    fn reads(&self, expression: &str) -> BTreeSet<String> {
        crate::condition::context::reads(expression)
    }
}
