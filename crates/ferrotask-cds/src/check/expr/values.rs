// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Parameter values (`L-PARAM`) and the values actions set (`L-ACTION`):
//! literals checked against their type and constraint, and dynamic values
//! against the template node or the work plan's parameter variable.

use ferrotask_engine::expression::check as check_expression;
use ferrotask_engine::expression::check;
use ferrotask_engine::expression::scope::Scope;
use ferrotask_engine::expression::types::parse_type;
use openehr_cds::draft::cds_3_0::module::parameter_definition::ParameterDefinition;
use openehr_cds::draft::cds_3_0::output::action_definition::ActionDefinition;
use openehr_cds::draft::cds_3_0::output::action_kind::ActionKind;
use openehr_lang::v1_1::el::ast::{Expr, ExprKind, parse_expression};
use openehr_lang::v1_1::el::eval::evaluate;
use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::value::{ElEvalError, ElValue, ValueEnv, ValueScope};
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;

use crate::check::data::rm_conforms;
use crate::check::expr::scope::declared;
use crate::check::expr::{Expect, Pass, Site, refuse};
use crate::check::outputs::target_types;
use crate::check::{Ctx, items};
use crate::refusal::LoadCode;

/// The empty value environment a parameter's default and constraint are
/// evaluated in: it holds `value` and nothing else.
struct ParameterEnv(Option<ElValue>);

impl ValueEnv for ParameterEnv {
    fn feature(
        &self,
        scope: ValueScope<'_>,
        name: &str,
        args: Option<&[Option<ElValue>]>,
        _at: usize,
    ) -> Result<Option<ElValue>, ElEvalError> {
        Ok(match (scope, name, args) {
            (ValueScope::Context, "value", None) => self.0.clone(),
            _ => None,
        })
    }
}

/// Whether `text` is a literal (`L-PARAM`): one EL literal or literal
/// structure, which a deployment can set and a constraint can read.
fn literal(text: &str) -> Option<Expr> {
    parse_expression(text)
        .ok()
        .filter(|expr| matches!(expr.kind, ExprKind::Literal(_) | ExprKind::Structure(_)))
}

/// Checks one parameter value, the default at load or a deployed value:
/// a literal of the parameter's type for which the constraint is `True`.
pub(crate) fn parameter_value(ctx: &mut Ctx<'_>, index: usize, value: &str, at: &str) {
    let Some(parameter) = items(&ctx.module.parameters).get(index) else {
        return;
    };
    match accepts(parameter, value) {
        Accepted::Yes => {}
        Accepted::NotALiteral => ctx.refuse(
            LoadCode::Param,
            at,
            format!("`{value}` is no literal of `{}`", parameter.r#type),
        ),
        Accepted::FailsConstraint => ctx.refuse(
            LoadCode::Param,
            at,
            format!("the value fails the constraint of `{}`", parameter.name),
        ),
    }
}

/// Whether a parameter takes a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Accepted {
    /// A literal of the parameter's type that meets its constraint.
    Yes,
    /// No literal of the parameter's type.
    NotALiteral,
    /// A literal for which the constraint is not `True`.
    FailsConstraint,
}

/// Judges `value` for `parameter`: a literal of its type for which its
/// constraint is `True` (master03, `PARAMETER_DEFINITION`).
pub(crate) fn accepts(parameter: &ParameterDefinition, value: &str) -> Accepted {
    let Some(t) = declared(&parameter.r#type) else {
        return Accepted::NotALiteral;
    };
    let empty = Scope::default();
    if literal(value).is_none() || check_expression(value, &empty, &t).is_err() {
        return Accepted::NotALiteral;
    }
    let value = literal(value).and_then(|expr| evaluate(&expr, &ParameterEnv(None)).ok().flatten());
    if meets_constraint(parameter, value) {
        Accepted::Yes
    } else {
        Accepted::FailsConstraint
    }
}

/// Whether `value` meets the parameter's constraint, `True` when it has
/// none (master03, `PARAMETER_DEFINITION.constraint`).
pub(crate) fn meets_constraint(parameter: &ParameterDefinition, value: Option<ElValue>) -> bool {
    let Some(constraint) = &parameter.constraint else {
        return true;
    };
    let held = parse_expression(constraint)
        .ok()
        .and_then(|expr| evaluate(&expr, &ParameterEnv(value)).ok().flatten());
    held == Some(ElValue::Boolean(true))
}

/// `L-PARAM` for each default, and the constraint typed over `value`.
pub(super) fn parameters(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    for (index, parameter) in items(&module.parameters).iter().enumerate() {
        if let (Some(constraint), Some(t)) = (&parameter.constraint, declared(&parameter.r#type)) {
            let mut scope = Scope::default();
            scope.variable("value", t);
            if let Err(error) = check(constraint, &scope, &ElType::Boolean) {
                refuse(
                    ctx,
                    &format!("/parameters/{index}/constraint"),
                    &error,
                    LoadCode::ExprType,
                );
                continue;
            }
        }
        let value = ctx.parameters.get(&parameter.name).cloned();
        match value {
            Some(deployed) => {
                parameter_value(ctx, index, &deployed, &format!("/parameters/{index}"));
            }
            None => parameter_value(
                ctx,
                index,
                &parameter.default_value,
                &format!("/parameters/{index}/default_value"),
            ),
        }
    }
}

/// The dynamic values of each action: of a type the target node conforms
/// to (`draft_entry`) or the plan parameter variable takes (`plan_activation`).
pub(super) fn actions(ctx: &mut Ctx<'_>, pass: &mut Pass<'_>) {
    let module = ctx.module;
    let scope = pass.scope;
    for (i, action) in items(&module.actions).iter().enumerate() {
        for (j, value) in items(&action.values).iter().enumerate() {
            let at = format!("/actions/{i}/values/{j}/expression");
            let site = Site {
                at: at.clone(),
                source: &value.expression,
                expect: Expect::Any,
                mismatch: LoadCode::ExprType,
            };
            let Some(found) = pass.site(ctx, site, scope) else {
                continue;
            };
            let fits = match (&action.kind, &action.template_id, &action.plan_id) {
                (ActionKind::DraftEntry, Some(template), _) => {
                    target_types(ctx, template, &value.target).is_ok_and(|types| {
                        types
                            .iter()
                            .all(|rm| rm_conforms(rm, &found) || found == ElType::Model(rm.clone()))
                    })
                }
                (ActionKind::PlanActivation, _, Some(plan)) => {
                    plan_parameter(ctx, plan, &value.target).is_some_and(|t| {
                        openehr_lang::v1_1::el::check::conforms(&found, &t, &NoModel)
                    })
                }
                _ => true,
            };
            if !fits {
                ctx.refuse(
                    LoadCode::Action,
                    at,
                    format!(
                        "a value of type {found} does not fit the target `{}`",
                        value.target
                    ),
                );
            }
        }
    }
}

/// A type environment with no model of its own, for plain conformance.
struct NoModel;

impl openehr_lang::v1_1::el::types::TypeEnv for NoModel {
    fn feature(
        &self,
        _scope: openehr_lang::v1_1::el::types::Scope<'_>,
        _name: &str,
        _args: Option<&[ElType]>,
    ) -> Option<ElType> {
        None
    }

    fn model_conforms(&self, sub: &str, sup: &str) -> bool {
        openehr_rm::v1_2::model::is_a(sub, sup)
    }
}

/// The type of the parameter variable `name` of the work plan `plan`.
fn plan_parameter(ctx: &Ctx<'_>, plan: &str, name: &str) -> Option<ElType> {
    let Some(ProcDefinition::WorkPlan(work_plan)) = ctx.context.definitions.definition(plan) else {
        return None;
    };
    items(&work_plan.context)
        .iter()
        .find_map(|variable| match variable {
            ContextVariable::ParameterVariable(p) if p.name == name => parse_type(&p.r#type).ok(),
            _ => None,
        })
}

/// The `plan_activation` part of `L-ACTION`: the plan is a loaded work plan
/// definition whose subject is no group, and every target names one of its
/// parameter variables.
pub(crate) fn plan_checks(ctx: &mut Ctx<'_>, at: &str, action: &ActionDefinition, plan: &str) {
    match ctx.context.definitions.definition(plan) {
        Some(ProcDefinition::WorkPlan(work_plan)) => {
            if work_plan.subject_kind == Some(SubjectKind::Group) {
                ctx.refuse(
                    LoadCode::Action,
                    format!("{at}/plan_id"),
                    format!("the subject of `{plan}` is a group"),
                );
            }
            for (i, value) in items(&action.values).iter().enumerate() {
                if plan_parameter(ctx, plan, &value.target).is_none() {
                    ctx.refuse(
                        LoadCode::Action,
                        format!("{at}/values/{i}/target"),
                        format!("`{}` names no parameter variable of `{plan}`", value.target),
                    );
                }
            }
        }
        Some(_) => ctx.refuse(
            LoadCode::Action,
            format!("{at}/plan_id"),
            format!("`{plan}` names no work plan"),
        ),
        None => ctx.refuse(
            LoadCode::Action,
            format!("{at}/plan_id"),
            format!("no definition `{plan}` is loaded"),
        ),
    }
}
