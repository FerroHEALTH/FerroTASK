// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The plan's context values and the EL type environment over them.
//!
//! A definition declares the named, typed variables of its context (PROC
//! 2.0.0 draft, "Plan data context", `CONTEXT_VARIABLE`), and every
//! expression reads them by name. FerroTASK holds each value's BASE or RM
//! type as the [`ElType`] the variable's `type` names
//! (`docs/architecture.md` section 5.1).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use openehr_lang::v1_1::el::ast::{Expr, parse_expression};
use openehr_lang::v1_1::el::check::conforms;
use openehr_lang::v1_1::el::types::{ElType, Scope, TypeEnv};
use openehr_lang::v1_1::el::value::ElValue;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

use crate::condition::compile::{Condition, ConditionError, Expect};
use crate::condition::{rm, values, walk};
use crate::expression::types::{TypeNameError, parse_type};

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

/// The name of a context value, matching `[a-z][a-z0-9_]*` (PROC 2.0.0
/// draft, `CONTEXT_VARIABLE.name`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VariableName(String);

impl VariableName {
    /// Returns the name `written` denotes.
    ///
    /// # Errors
    ///
    /// [`ContextError::InvalidName`] when `written` does not match
    /// `[a-z][a-z0-9_]*`.
    pub fn new(written: &str) -> Result<Self, ContextError> {
        let mut chars = written.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !valid {
            return Err(ContextError::InvalidName {
                name: written.to_owned(),
            });
        }
        Ok(Self(written.to_owned()))
    }

    /// Returns the name.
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
    /// Returns an empty builder.
    #[must_use]
    pub fn builder() -> PlanContextBuilder {
        PlanContextBuilder {
            pending: BTreeMap::new(),
        }
    }

    /// Returns the context of `plan`'s context variables, each declared with
    /// the type its `type` names and the origin `patient_derived` gives.
    ///
    /// # Errors
    ///
    /// [`PlanContextError::Type`] for a `type` that is no BMM type name and
    /// [`PlanContextError::Context`] for a context that cannot be built.
    pub fn of(plan: &WorkPlan) -> Result<Self, PlanContextError> {
        Self::with(plan, &[])
    }

    /// Returns the context of `plan`'s context variables, as [`Self::of`],
    /// with each of `bound`, a name a place in the plan binds (such as the
    /// `selected` of a value choice), declared beside them.
    ///
    /// # Errors
    ///
    /// As for [`Self::of`].
    pub fn with(
        plan: &WorkPlan,
        bound: &[(&str, ElType, Origin)],
    ) -> Result<Self, PlanContextError> {
        let mut builder = Self::builder();
        for (name, ty, origin) in bound {
            builder
                .variable(name, ty.clone(), *origin)
                .map_err(PlanContextError::Context)?;
        }
        let derived = patient_derived(plan);
        for variable in plan.context.iter().flatten() {
            let (name, ty) = match variable {
                ContextVariable::ExternalVariable(v) => (&v.name, &v.r#type),
                ContextVariable::LocalVariable(v) => (&v.name, &v.r#type),
                ContextVariable::ParameterVariable(v) => (&v.name, &v.r#type),
            };
            let patient = derived.contains(name);
            let ty = parse_type(ty).map_err(|source| PlanContextError::Type {
                name: name.clone(),
                source,
            })?;
            let origin = if patient {
                Origin::Patient
            } else {
                Origin::Workflow
            };
            builder
                .variable(name, ty, origin)
                .map_err(PlanContextError::Context)?;
        }
        builder.build().map_err(PlanContextError::Context)
    }

    /// Returns the names the plan declares, in name order.
    pub fn names(&self) -> impl Iterator<Item = &VariableName> {
        self.declared.keys()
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
        openehr_rm::v1_1::model::is_a(sub, sup)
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
        openehr_rm::v1_1::model::is_a(sub, sup)
    }
}

/// A definition's plan context that cannot be built.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PlanContextError {
    /// A context variable's type is no BMM type name.
    #[error("context variable {name} has no type the engine reads")]
    Type {
        /// The variable.
        name: String,
        /// The type name's fault.
        #[source]
        source: TypeNameError,
    },
    /// The context cannot be built.
    #[error("the plan context cannot be built")]
    Context(#[source] ContextError),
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
    /// A name declared twice (PROC 2.0.0 draft, `CONTEXT_VARIABLE.name`:
    /// unique within the definition).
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
        /// The name of an expression on the cycle.
        name: String,
    },
    /// An expression that does not compile.
    #[error("the expression `{name}` does not compile")]
    Expression {
        /// The name of the expression.
        name: String,
        /// Why it does not compile.
        #[source]
        source: ConditionError,
    },
}

/// The names of the patient-derived variables of `plan`, as a loader
/// derives them (PROC 2.0.0 draft, "Patient-derived variables").
#[must_use]
pub fn patient_derived(plan: &WorkPlan) -> BTreeSet<String> {
    ferrotask_tp::derived::patient_derived(plan, &reads)
}

/// The variable names the inline expression `source` reads; none for one
/// that does not parse.
#[must_use]
pub fn reads(source: &str) -> BTreeSet<String> {
    // NOTE: a definition whose expression does not parse is refused by rule D4, so no name is read from it.
    parse_expression(source)
        .map(|tree| walk::free_variables(&tree))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{Origin, PlanContext, VariableName};
    use openehr_lang::v1_1::el::types::ElType;

    #[test]
    fn a_name_is_lower_case_letters_digits_and_underscores() {
        assert_eq!(
            Some("bp_systolic_2"),
            VariableName::new("bp_systolic_2")
                .ok()
                .as_ref()
                .map(VariableName::as_str)
        );
        for refused in ["", "1st", "heart-rate", "heartRate", "_rate", "Rate"] {
            assert!(VariableName::new(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_name_declared_twice_is_a_duplicate() {
        let mut builder = PlanContext::builder();
        assert!(
            builder
                .variable("heart_rate", ElType::Real, Origin::Patient)
                .is_ok()
        );
        assert!(
            builder
                .variable("heart_rate", ElType::Real, Origin::Patient)
                .is_err()
        );
    }

    #[test]
    fn the_patient_origin_outranks_the_workflow_origin() {
        assert_eq!(Origin::Patient, Origin::Workflow.max(Origin::Patient));
    }
}
