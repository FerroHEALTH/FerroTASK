// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The plan's context values and the EL type environment over them.
//!
//! A work plan declares its variables, constants and expressions in its
//! `PLAN_DATA_CONTEXT` (TP §5.2), and every expression refers to them as
//! `$name` (TP §5.4). FerroTASK types each value with a BASE foundation type
//! or an RM `DATA_VALUE` type, as an [`ElType`] the populating call declares
//! (`docs/architecture.md` section 5.1): our own design, since TP §5.2 types
//! them with an `EL_TYPE_DEF` no specification defines further.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use openehr_lang::v1_1::el::ast::{Expr, parse_expression};
use openehr_lang::v1_1::el::check::conforms;
use openehr_lang::v1_1::el::types::{ElType, Scope, TypeEnv};
use openehr_lang::v1_1::el::value::ElValue;

use crate::condition::compile::{Condition, ConditionError, Expect};
use crate::condition::{rm, values, walk};

/// Where the data of a context value comes from, the trigger classification
/// of the automation policy (`docs/architecture.md` section 10.1).
///
/// The order puts [`Origin::Patient`] above [`Origin::Workflow`], so the
/// origin of an expression is the greatest origin among its free variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    /// Plan state, a timer, a transition or a constant of the definition.
    Workflow,
    /// Data read from the CDR: an `EXTERNAL_VARIABLE` with a `QUERY_CALL`,
    /// or a variable a built-in call binds.
    Patient,
}

/// The name of a context value, compared in its snake-case form.
///
/// TP §5.4 makes `$var_name` and `$varName` the same variable, so the name
/// keeps the snake-case spelling of what was written: every upper-case
/// letter becomes `_` and its lower case.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VariableName(String);

impl VariableName {
    /// Returns the name `written` denotes.
    ///
    /// # Errors
    ///
    /// [`ContextError::InvalidName`] when `written` is not an identifier: a
    /// letter followed by letters, digits and underscores.
    pub fn new(written: &str) -> Result<Self, ContextError> {
        let mut chars = written.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(ContextError::InvalidName {
                name: written.to_owned(),
            });
        }
        let mut snake = String::with_capacity(written.len() + 4);
        // NOTE: TP §5.4: "The 'camel-case' and 'snake-case' variants of a
        // variable name are treated as equivalents".
        for (index, c) in written.chars().enumerate() {
            if c.is_ascii_uppercase() {
                if index > 0 {
                    snake.push('_');
                }
                snake.push(c.to_ascii_lowercase());
            } else {
                snake.push(c);
            }
        }
        Ok(Self(snake))
    }

    /// Returns the snake-case spelling.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VariableName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The variables every work plan defines (TP §5.4, the "Work plan-defined
/// variables"), each a `String` of plan state.
pub const BUILT_IN_VARIABLES: [&str; 5] = [
    "work_plan_id",
    "task_plan_id",
    "task_group_id",
    "task_id",
    "subject_id",
];

/// A context value as the context holds it.
#[derive(Debug, Clone)]
pub(super) enum Declared {
    /// A variable whose value the caller supplies.
    Variable { ty: ElType, origin: Origin },
    /// A constant with its value.
    Constant { ty: ElType, value: ElValue },
    /// An expression over other context values, compiled.
    Expression(Box<Condition>),
}

impl Declared {
    fn ty(&self) -> &ElType {
        match self {
            Self::Variable { ty, .. } | Self::Constant { ty, .. } => ty,
            Self::Expression(condition) => condition.ty(),
        }
    }

    fn origin(&self) -> Origin {
        match self {
            Self::Variable { origin, .. } => *origin,
            Self::Constant { .. } => Origin::Workflow,
            Self::Expression(condition) => condition.origin(),
        }
    }
}

/// The plan's context values, typed: the EL type environment every
/// condition of the plan is checked against.
#[derive(Debug, Clone)]
pub struct PlanContext {
    declared: BTreeMap<VariableName, Declared>,
}

impl PlanContext {
    /// Returns a builder holding the built-in variables only.
    #[must_use]
    pub fn builder() -> PlanContextBuilder {
        let built_in = BUILT_IN_VARIABLES.iter().map(|name| {
            (
                VariableName((*name).to_owned()),
                Pending::Variable {
                    ty: ElType::String,
                    origin: Origin::Workflow,
                },
            )
        });
        PlanContextBuilder {
            pending: built_in.collect(),
        }
    }

    /// Returns the type of the context value `name`, or `None` when the plan
    /// declares no such value.
    #[must_use]
    pub fn type_of(&self, name: &VariableName) -> Option<&ElType> {
        self.declared.get(name).map(Declared::ty)
    }

    /// Returns the origin of the context value `name`, or `None` when the
    /// plan declares no such value.
    #[must_use]
    pub fn origin_of(&self, name: &VariableName) -> Option<Origin> {
        self.declared.get(name).map(Declared::origin)
    }

    pub(super) fn declared(&self, name: &VariableName) -> Option<&Declared> {
        self.declared.get(name)
    }

    /// Returns whether `condition` reads `variable`, as a free variable of
    /// its own or of a context expression it reads.
    #[must_use]
    pub fn reads(&self, condition: &Condition, variable: &VariableName) -> bool {
        let mut seen = BTreeSet::new();
        let mut pending: Vec<&VariableName> = condition.free_variables().keys().collect();
        while let Some(name) = pending.pop() {
            if name == variable {
                return true;
            }
            if !seen.insert(name) {
                continue;
            }
            if let Some(Declared::Expression(expression)) = self.declared.get(name) {
                pending.extend(expression.free_variables().keys());
            }
        }
        false
    }
}

impl TypeEnv for PlanContext {
    fn feature(&self, scope: Scope<'_>, name: &str, args: Option<&[ElType]>) -> Option<ElType> {
        match (scope, args) {
            (Scope::Value(ElType::Model(model)), None) => rm::feature_type(model, name),
            // NOTE: PROC 2.0.0 draft, "Plan data context": an expression reads a variable by its name.
            (Scope::Context, None) => self.type_of(&VariableName::new(name).ok()?).cloned(),
            _ => None,
        }
    }

    fn bound_variable(&self, name: &str) -> Option<ElType> {
        let name = VariableName::new(name).ok()?;
        self.type_of(&name).cloned()
    }

    fn model_conforms(&self, sub: &str, sup: &str) -> bool {
        rm::conforms(sub, sup)
    }
}

/// A context value declared and not yet compiled.
#[derive(Debug, Clone)]
enum Pending {
    Variable { ty: ElType, origin: Origin },
    Constant { ty: ElType, value: ElValue },
    Expression { source: String, expect: Expect },
}

/// Collects a plan's context values and compiles its expressions.
#[derive(Debug, Clone)]
pub struct PlanContextBuilder {
    pending: BTreeMap<VariableName, Pending>,
}

impl PlanContextBuilder {
    /// Declares a variable (`CONTEXT_VARIABLE`) of type `ty` whose data comes
    /// from `origin`.
    ///
    /// # Errors
    ///
    /// [`ContextError::InvalidName`] for a name that is no identifier and
    /// [`ContextError::Duplicate`] for a name already declared, a built-in
    /// variable's included.
    pub fn variable(&mut self, name: &str, ty: ElType, origin: Origin) -> Result<(), ContextError> {
        self.declare(name, Pending::Variable { ty, origin })
    }

    /// Declares a constant (`CONTEXT_CONSTANT`) of type `ty` with `value`.
    ///
    /// # Errors
    ///
    /// [`ContextError::InvalidName`] and [`ContextError::Duplicate`] as for
    /// [`Self::variable`], and [`ContextError::ConstantType`] when `value`
    /// is not of type `ty`.
    pub fn constant(&mut self, name: &str, ty: ElType, value: ElValue) -> Result<(), ContextError> {
        let found = values::value_type(&value);
        if !conforms(&found, &ty, &NoModel) {
            return Err(ContextError::ConstantType {
                name: name.to_owned(),
                declared: ty,
                found,
            });
        }
        self.declare(name, Pending::Constant { ty, value })
    }

    /// Declares an expression (`CONTEXT_EXPRESSION`) of any type.
    ///
    /// # Errors
    ///
    /// [`ContextError::InvalidName`] and [`ContextError::Duplicate`] as for
    /// [`Self::variable`]; the expression compiles in [`Self::build`].
    pub fn expression(&mut self, name: &str, source: &str) -> Result<(), ContextError> {
        self.declare(
            name,
            Pending::Expression {
                source: source.to_owned(),
                expect: Expect::Any,
            },
        )
    }

    /// Declares a Boolean expression (`BOOLEAN_CONTEXT_EXPRESSION`).
    ///
    /// # Errors
    ///
    /// As for [`Self::expression`].
    pub fn boolean_expression(&mut self, name: &str, source: &str) -> Result<(), ContextError> {
        self.declare(
            name,
            Pending::Expression {
                source: source.to_owned(),
                expect: Expect::Boolean,
            },
        )
    }

    fn declare(&mut self, name: &str, pending: Pending) -> Result<(), ContextError> {
        let key = VariableName::new(name)?;
        if self.pending.contains_key(&key) {
            return Err(ContextError::Duplicate {
                name: name.to_owned(),
            });
        }
        self.pending.insert(key, pending);
        Ok(())
    }

    /// Compiles every expression, each after the expressions it refers to.
    ///
    /// # Errors
    ///
    /// [`ContextError::Cycle`] when expressions refer to each other in a
    /// cycle, and [`ContextError::Expression`] when one does not compile.
    pub fn build(self) -> Result<PlanContext, ContextError> {
        let mut context = PlanContext {
            declared: BTreeMap::new(),
        };
        let mut expressions = BTreeMap::new();
        for (name, pending) in self.pending {
            match pending {
                Pending::Variable { ty, origin } => {
                    context
                        .declared
                        .insert(name, Declared::Variable { ty, origin });
                }
                Pending::Constant { ty, value } => {
                    context
                        .declared
                        .insert(name, Declared::Constant { ty, value });
                }
                Pending::Expression { source, expect } => {
                    let tree =
                        parse_expression(&source).map_err(|error| ContextError::Expression {
                            name: name.to_string(),
                            source: ConditionError::Parse(error),
                        })?;
                    expressions.insert(name, (source, expect, tree));
                }
            }
        }
        let names: Vec<VariableName> = expressions.keys().cloned().collect();
        let mut visiting = BTreeSet::new();
        for name in names {
            resolve(&name, &mut expressions, &mut context, &mut visiting)?;
        }
        Ok(context)
    }
}

/// An expression parsed and not yet checked: its source, what it must type
/// as, and its tree.
type Parsed = (String, Expect, Expr);

/// Compiles the expression `name` into `context`, after every expression it
/// refers to.
fn resolve(
    name: &VariableName,
    expressions: &mut BTreeMap<VariableName, Parsed>,
    context: &mut PlanContext,
    visiting: &mut BTreeSet<VariableName>,
) -> Result<(), ContextError> {
    let Some((source, expect, tree)) = expressions.remove(name) else {
        return Ok(());
    };
    visiting.insert(name.clone());
    for free in walk::free_variables(&tree) {
        let Ok(dependency) = VariableName::new(&free) else {
            continue;
        };
        if visiting.contains(&dependency) {
            return Err(ContextError::Cycle {
                name: name.to_string(),
            });
        }
        resolve(&dependency, expressions, context, visiting)?;
    }
    visiting.remove(name);
    let condition = Condition::from_tree(source, tree, expect, context).map_err(|source| {
        ContextError::Expression {
            name: name.to_string(),
            source,
        }
    })?;
    context
        .declared
        .insert(name.clone(), Declared::Expression(Box::new(condition)));
    Ok(())
}

/// The type environment of a constant's literal value, which names no model
/// type.
struct NoModel;

impl TypeEnv for NoModel {
    fn feature(&self, _: Scope<'_>, _: &str, _: Option<&[ElType]>) -> Option<ElType> {
        None
    }

    fn model_conforms(&self, sub: &str, sup: &str) -> bool {
        rm::conforms(sub, sup)
    }
}

/// A plan context that cannot be built.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ContextError {
    /// A name that is no identifier.
    #[error("`{name}` is not a context value name")]
    InvalidName {
        /// The name as written.
        name: String,
    },
    /// A name declared twice, in either spelling of TP §5.4, or a built-in
    /// variable's name.
    #[error("the context value `{name}` is declared twice")]
    Duplicate {
        /// The name as written.
        name: String,
    },
    /// A constant whose value is not of its declared type.
    #[error("the constant `{name}` is declared {declared} and holds a {found}")]
    ConstantType {
        /// The name as written.
        name: String,
        /// The declared type.
        declared: ElType,
        /// The type of the value.
        found: ElType,
    },
    /// Expressions that refer to each other in a cycle.
    #[error("the expression `{name}` refers to itself through the context")]
    Cycle {
        /// The snake-case name of an expression on the cycle.
        name: String,
    },
    /// An expression that does not compile.
    #[error("the expression `{name}` does not compile")]
    Expression {
        /// The snake-case name of the expression.
        name: String,
        /// Why it does not compile.
        #[source]
        source: ConditionError,
    },
}

#[cfg(test)]
mod tests {
    use super::{Origin, PlanContext, VariableName};
    use openehr_lang::v1_1::el::types::ElType;

    #[test]
    fn camel_and_snake_case_name_one_variable() {
        assert_eq!(
            VariableName::new("heartRate").ok(),
            VariableName::new("heart_rate").ok()
        );
        assert_eq!(
            Some("bp_systolic"),
            VariableName::new("bpSystolic")
                .ok()
                .as_ref()
                .map(VariableName::as_str)
        );
    }

    #[test]
    fn a_name_that_is_no_identifier_is_refused() {
        assert!(VariableName::new("").is_err());
        assert!(VariableName::new("1st").is_err());
        assert!(VariableName::new("heart-rate").is_err());
    }

    #[test]
    fn the_second_spelling_of_a_declared_name_is_a_duplicate() {
        let mut builder = PlanContext::builder();
        assert!(
            builder
                .variable("heart_rate", ElType::Real, Origin::Patient)
                .is_ok()
        );
        assert!(
            builder
                .variable("heartRate", ElType::Real, Origin::Patient)
                .is_err()
        );
        assert!(
            builder
                .variable("taskId", ElType::String, Origin::Workflow)
                .is_err(),
            "a built-in variable's name is taken"
        );
    }

    #[test]
    fn the_patient_origin_outranks_the_workflow_origin() {
        assert_eq!(Origin::Patient, Origin::Workflow.max(Origin::Patient));
    }
}
