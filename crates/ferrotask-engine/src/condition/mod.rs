// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task Planning conditions through `openehr-lang`'s EL.
//!
//! The PROC 2.0.0 draft keeps every condition as text in the openEHR
//! Expression Language (`CONTEXT_EXPRESSION.expression`, "The expression
//! profile"). FerroTASK has no EL parser,
//! tree, type checker or evaluator of its own (`docs/architecture.md`
//! section 5.1): [`openehr_lang::v1_1::el::ast::parse_expression`] reads the
//! text, [`openehr_lang::v1_1::el::check::check`] types it against the
//! [`context::PlanContext`], the type environment over the plan's context
//! values, and [`openehr_lang::v1_1::el::eval::evaluate`] evaluates it
//! against [`values::ContextValues`], the value environment.
//!
//! [`compile::Condition`] is one expression compiled at load: its tree, its
//! type and its free variables, each classified as patient-derived or
//! workflow for the automation policy (section 10.1). [`outcome`] binds the
//! values an execution holds and classifies a condition's result.

pub mod armed;
pub mod compile;
pub mod context;
pub mod outcome;
mod rm;
pub mod values;
mod walk;
