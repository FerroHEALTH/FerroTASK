// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One TP expression compiled at load: parsed by `openehr-lang`, typed
//! against the plan context, its free variables classified.

use std::collections::BTreeMap;

use openehr_lang::v1_1::el::ElError;
use openehr_lang::v1_1::el::ast::{Expr, parse_expression};
use openehr_lang::v1_1::el::check::check;
use openehr_lang::v1_1::el::eval::evaluate;
use openehr_lang::v1_1::el::types::{ElType, ElTypeError};
use openehr_lang::v1_1::el::value::{ElEvalError, ElValue};

use crate::condition::context::{Origin, PlanContext, VariableName};
use crate::condition::values::ContextValues;
use crate::condition::walk;

/// What an expression must type as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Expect {
    /// Any type: a `CONTEXT_EXPRESSION` such as `CHOICE_GROUP.selector`.
    Any,
    /// `Boolean`: a `BOOLEAN_CONTEXT_EXPRESSION`.
    Boolean,
}

/// A Task Planning expression compiled against a [`PlanContext`]: never run before it
/// type-checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    source: String,
    tree: Expr,
    ty: ElType,
    free: BTreeMap<VariableName, Origin>,
}

impl Condition {
    /// Compiles `source`, an expression of any type (PROC 2.0.0 draft,
    /// `CONTEXT_EXPRESSION`), such as a `CHOICE_GROUP.selector`.
    ///
    /// # Errors
    ///
    /// [`ConditionError::Parse`] when `openehr-lang` does not read it,
    /// [`ElError::Unsupported`] included for a production it does not
    /// realise, and [`ConditionError::Type`] when it does not type-check.
    pub fn compile(source: &str, context: &PlanContext) -> Result<Self, ConditionError> {
        let tree = parse_expression(source).map_err(ConditionError::Parse)?;
        Self::from_tree(source.to_owned(), tree, Expect::Any, context)
    }

    /// Compiles `source`, a Boolean expression (PROC 2.0.0 draft,
    /// `BOOLEAN_CONTEXT_EXPRESSION`): a precondition, a branch condition, a
    /// state trigger.
    ///
    /// The EL grammar has no Boolean-only production (`docs/architecture.md`
    /// section 5.1), so the expression is read as any expression and must
    /// type as `Boolean`.
    ///
    /// # Errors
    ///
    /// As for [`Self::compile`], and [`ConditionError::NotBoolean`] when it
    /// types as anything else.
    pub fn compile_boolean(source: &str, context: &PlanContext) -> Result<Self, ConditionError> {
        let tree = parse_expression(source).map_err(ConditionError::Parse)?;
        Self::from_tree(source.to_owned(), tree, Expect::Boolean, context)
    }

    pub(super) fn from_tree(
        source: String,
        tree: Expr,
        expect: Expect,
        context: &PlanContext,
    ) -> Result<Self, ConditionError> {
        let ty = check(&tree, context).map_err(ConditionError::Type)?;
        if expect == Expect::Boolean && ty != ElType::Boolean {
            return Err(ConditionError::NotBoolean { found: ty });
        }
        let mut free = BTreeMap::new();
        for written in walk::free_variables(&tree) {
            let classified = VariableName::new(&written)
                .ok()
                .and_then(|name| context.origin_of(&name).map(|origin| (name, origin)));
            let Some((name, origin)) = classified else {
                return Err(ConditionError::Unclassified { name: written });
            };
            free.insert(name, origin);
        }
        Ok(Self {
            source,
            tree,
            ty,
            free,
        })
    }

    /// Returns the expression as written.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Returns `openehr-lang`'s tree of the expression.
    #[must_use]
    pub fn tree(&self) -> &Expr {
        &self.tree
    }

    /// Returns the type the expression checked as.
    #[must_use]
    pub fn ty(&self) -> &ElType {
        &self.ty
    }

    /// Returns every free variable of the expression with its origin.
    #[must_use]
    pub fn free_variables(&self) -> &BTreeMap<VariableName, Origin> {
        &self.free
    }

    /// Returns [`Origin::Patient`] when any free variable reads patient data,
    /// the trigger classification of `docs/architecture.md` section 10.1.
    #[must_use]
    pub fn origin(&self) -> Origin {
        self.free
            .values()
            .copied()
            .max()
            .unwrap_or(Origin::Workflow)
    }

    /// Returns the value of the expression over `values`, or `None` when it
    /// is unknown because a value it reads is absent.
    ///
    /// # Errors
    ///
    /// The [`ElEvalError`] `openehr-lang`'s evaluator reports: a division by
    /// zero, an overflow, an undefined temporal function and the like.
    pub fn evaluate(&self, values: &ContextValues<'_>) -> Result<Option<ElValue>, ElEvalError> {
        evaluate(&self.tree, values)
    }

    /// Returns whether a Boolean expression holds over `values`: `Some(true)`,
    /// `Some(false)`, or `None` when it is unknown.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::Eval`] as for [`Self::evaluate`], and
    /// [`EvaluationError::NotBoolean`] for an expression of another type.
    pub fn holds(&self, values: &ContextValues<'_>) -> Result<Option<bool>, EvaluationError> {
        if self.ty != ElType::Boolean {
            return Err(EvaluationError::NotBoolean {
                found: self.ty.clone(),
            });
        }
        match self.evaluate(values).map_err(EvaluationError::Eval)? {
            None => Ok(None),
            Some(ElValue::Boolean(holds)) => Ok(Some(holds)),
            Some(_) => Err(EvaluationError::NotBoolean {
                found: self.ty.clone(),
            }),
        }
    }
}

/// An expression that does not compile, which refuses its artefact.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ConditionError {
    /// `openehr-lang` does not read the expression, located by byte offset.
    #[error("the expression does not parse")]
    Parse(#[source] ElError),
    /// The expression does not type-check against the plan context.
    #[error("the expression does not type-check")]
    Type(#[source] ElTypeError),
    /// A Boolean expression of another type.
    #[error("expected a Boolean expression, found {found}")]
    NotBoolean {
        /// The type the expression checked as.
        found: ElType,
    },
    /// A free variable the context does not classify.
    #[error("the free variable `{name}` is no context value")]
    Unclassified {
        /// The name as written.
        name: String,
    },
}

/// A Boolean expression that cannot be evaluated.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EvaluationError {
    /// The evaluator failed.
    #[error("the expression does not evaluate")]
    Eval(#[source] ElEvalError),
    /// The expression is not Boolean.
    #[error("expected a Boolean expression, found {found}")]
    NotBoolean {
        /// The type the expression checked as.
        found: ElType,
    },
}
