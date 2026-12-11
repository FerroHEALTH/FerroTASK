// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Expressions, references, context variables and durations.

use std::collections::BTreeSet;

use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_cds::draft::cds_3_0::logic::visibility::Visibility;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::module::module_kind::ModuleKind;
use openehr_proc::draft::proc_2_0::definition::boolean_context_expression::BooleanContextExpression;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::refresh_policy::RefreshPolicy;

use crate::id::{self, DefinitionClass, DefinitionIdParts};
use crate::refusal::{DecisionCallFault, Fault};
use crate::rules::{Checker, closed};

/// The parts of a `CONTEXT_EXPRESSION` the rules read.
struct Form<'e> {
    expression: Option<&'e str>,
    library_ref: Option<&'e ModuleId>,
    expression_name: Option<&'e str>,
    ty: &'e str,
}

impl<'a> Checker<'a> {
    /// Checks a `CONTEXT_EXPRESSION` and returns the variables it reads;
    /// `boolean` holds it to `BOOLEAN_CONTEXT_EXPRESSION`.
    pub(super) fn context_expression(
        &mut self,
        expression: &ContextExpression,
        boolean: bool,
    ) -> BTreeSet<String> {
        match expression {
            ContextExpression::BooleanContextExpression(b) => self.boolean_expression(b),
            ContextExpression::ContextExpression(e) => {
                if boolean {
                    self.invariant("BOOLEAN_CONTEXT_EXPRESSION", "Inv_boolean");
                }
                self.form(&Form {
                    expression: e.expression.as_deref(),
                    library_ref: e.library_ref.as_ref(),
                    expression_name: e.expression_name.as_deref(),
                    ty: &e.r#type,
                })
            }
        }
    }

    /// Checks a `BOOLEAN_CONTEXT_EXPRESSION` and returns the variables it
    /// reads.
    pub(super) fn boolean_expression(&mut self, b: &BooleanContextExpression) -> BTreeSet<String> {
        if b.r#type != "Boolean" {
            self.invariant_at("type", "BOOLEAN_CONTEXT_EXPRESSION", "Inv_boolean");
        }
        self.form(&Form {
            expression: b.expression.as_deref(),
            library_ref: b.library_ref.as_ref(),
            expression_name: b.expression_name.as_deref(),
            ty: &b.r#type,
        })
    }

    fn form(&mut self, form: &Form<'_>) -> BTreeSet<String> {
        let one_form = matches!(
            (form.expression, form.library_ref, form.expression_name),
            (Some(_), None, None) | (None, Some(_), Some(_))
        );
        if !one_form {
            self.invariant("CONTEXT_EXPRESSION", "Inv_one_form");
            return BTreeSet::new();
        }
        if let Some(module) = form.library_ref {
            self.at("library_ref", |checker| checker.module_ref(module, true));
            let modules = self.ports.modules;
            if let (Some(library), Some(name)) =
                (modules.module(&module.value), form.expression_name)
                && library.kind == ModuleKind::Library
            {
                self.library_expression(library, name, form.ty);
            }
            return BTreeSet::new();
        }
        let Some(text) = form.expression else {
            return BTreeSet::new();
        };
        let scope = self.scope();
        match self.ports.expressions.check(text, form.ty, &scope) {
            Ok(reads) => {
                self.patient_reads(&reads);
                reads
            }
            Err(error) => {
                self.refuse_at("expression", Fault::Expression(error));
                BTreeSet::new()
            }
        }
    }

    /// The load-time checks 6 and 7 of "Decision calls": the named public
    /// definition of the library and its type, and the library's required
    /// inputs, which only its own data requirements may fill (D6).
    fn library_expression(&mut self, library: &DecisionModule, name: &str, declared: &str) {
        let public = library.definitions.iter().flatten().find(|definition| {
            definition.name == name && definition.visibility == Visibility::Public
        });
        match public {
            None => self.refuse_at(
                "expression_name",
                Fault::DecisionCall(DecisionCallFault::UnknownDefinition(name.to_owned())),
            ),
            Some(definition) => {
                if !self
                    .ports
                    .expressions
                    .conforms(&definition.r#type, declared)
                {
                    self.refuse_at(
                        "expression_name",
                        Fault::DecisionCall(DecisionCallFault::DefinitionType {
                            found: definition.r#type.clone(),
                            declared: declared.to_owned(),
                        }),
                    );
                }
            }
        }
        for input in library.inputs.iter().flatten() {
            if input.min >= 1 && input.data_requirement.is_none() {
                self.refuse_at(
                    "library_ref",
                    Fault::DecisionCall(DecisionCallFault::LibraryInput(input.name.clone())),
                );
            }
        }
    }

    /// `WORK_PLAN.Inv_group_reads_per_patient`.
    fn patient_reads(&mut self, reads: &BTreeSet<String>) {
        let patient = reads.iter().any(|name| {
            !self.bound.iter().any(|(bound, _)| bound == name)
                && self.variables.get(name).is_some_and(|v| v.patient_derived)
        });
        if self.group_subject && self.focused == 0 && patient {
            self.invariant("WORK_PLAN", "Inv_group_reads_per_patient");
        }
    }

    /// Checks a reference to a definition of `expected` class: its grammar
    /// (D2), its modifier from a `published` definition (D3), that it is
    /// not the definition itself (`PROC_DEFINITION.Inv_no_self_dependency`),
    /// and that it resolves to a loaded definition of that class (D5).
    /// Returns the loaded definition.
    pub(super) fn definition_ref(
        &mut self,
        value: &str,
        expected: DefinitionClass,
    ) -> Option<&'a ProcDefinition> {
        let parts: DefinitionIdParts = match id::definition_id(value) {
            Ok(parts) => parts,
            Err(error) => {
                self.refuse(Fault::Identifier(error));
                return None;
            }
        };
        if self.published && !parts.version.is_release() {
            self.refuse(Fault::ModifiedReference {
                reference: value.to_owned(),
            });
        }
        if value == self.own_id {
            self.invariant("PROC_DEFINITION", "Inv_no_self_dependency");
            return None;
        }
        let definitions = self.ports.definitions;
        let Some(found) = definitions.definition(value) else {
            self.refuse(Fault::NotLoaded {
                reference: value.to_owned(),
            });
            return None;
        };
        let class = match found {
            ProcDefinition::WorkPlan(_) => DefinitionClass::WorkPlan,
            ProcDefinition::TaskDefinition(_) => DefinitionClass::TaskDefinition,
        };
        if parts.class != expected || class != expected {
            self.refuse(Fault::WrongClass {
                reference: value.to_owned(),
                expected: expected.as_str(),
            });
            return None;
        }
        Some(found)
    }

    /// Checks a reference to a decision module: its grammar and its
    /// modifier (D3), and that it resolves to a loaded module, a library
    /// when `library` (D5).
    pub(super) fn module_ref(&mut self, module: &ModuleId, library: bool) {
        let value = module.value.as_str();
        let parts = match id::module_id(value) {
            Ok(parts) => parts,
            Err(error) => {
                self.refuse_at("value", Fault::ModuleIdentifier(error));
                return;
            }
        };
        if self.published && !parts.version.is_release() {
            self.refuse(Fault::ModifiedReference {
                reference: value.to_owned(),
            });
        }
        let modules = self.ports.modules;
        match modules.module(value) {
            None => self.refuse(Fault::NotLoaded {
                reference: value.to_owned(),
            }),
            Some(found) if library && found.kind != ModuleKind::Library => {
                self.refuse(Fault::WrongClass {
                    reference: value.to_owned(),
                    expected: "decision library",
                });
            }
            Some(_) => {}
        }
    }

    /// Checks one context variable's own invariants and expressions.
    pub(super) fn variable(&mut self, variable: &ContextVariable) {
        match variable {
            ContextVariable::ConstantVariable(v) => {
                self.at("value", |checker| {
                    checker.context_expression(&v.value, false);
                });
            }
            ContextVariable::ParameterVariable(v) => {
                if let Some(default) = &v.default {
                    if v.is_mandatory {
                        self.invariant_at("default", "PARAMETER_VARIABLE", "Inv_default_optional");
                    }
                    self.at("default", |checker| {
                        checker.context_expression(default, false);
                    });
                }
            }
            ContextVariable::LocalVariable(v) => {
                if let Some(initial) = &v.initial {
                    self.at("initial", |checker| {
                        checker.context_expression(initial, false);
                    });
                }
            }
            ContextVariable::ExternalVariable(v) => {
                closed!(self, "refresh", "REFRESH_POLICY", v.refresh, RefreshPolicy);
                if v.max_read_age.is_some() && v.refresh != RefreshPolicy::OnUse {
                    self.invariant_at("max_read_age", "EXTERNAL_VARIABLE", "Inv_read_age_on_use");
                }
                if let Some(age) = &v.max_read_age {
                    self.duration("max_read_age", age);
                }
                if v.refresh == RefreshPolicy::OnChange && v.data_requirements.is_none() {
                    self.invariant_at(
                        "refresh",
                        "EXTERNAL_VARIABLE",
                        "Inv_change_needs_requirements",
                    );
                }
                if v.data_requirements.is_some() && !v.patient_derived {
                    self.invariant_at(
                        "patient_derived",
                        "EXTERNAL_VARIABLE",
                        "Inv_patient_derived",
                    );
                }
                self.at("populating_call", |checker| {
                    checker.call(&v.populating_call);
                });
            }
        }
    }

    /// Holds a duration to BASE `Iso8601_duration.Valid_iso8601_duration`
    /// and returns it read, as months, days and seconds.
    pub(super) fn duration(&mut self, segment: &str, duration: &Iso8601Duration) -> Option<Span> {
        let span = Span::of(duration);
        if span.is_none() {
            self.invariant_at(segment, "Iso8601_duration", "Valid_iso8601_duration");
        }
        span
    }
}

/// A duration as calendar months, calendar days and exact seconds, with
/// its sign.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Span {
    pub(super) negative: bool,
    pub(super) months: i64,
    pub(super) days: i64,
    pub(super) seconds: f64,
}

impl Span {
    fn of(duration: &Iso8601Duration) -> Option<Self> {
        let whole = |n: Option<u64>| n.and_then(|n| i64::try_from(n).ok());
        let exact = |n: Option<u64>| n.and_then(|n| u32::try_from(n).ok()).map(f64::from);
        let seconds = exact(duration.seconds())? + duration.fractional_seconds()?;
        Some(Self {
            negative: duration.is_negative()?,
            months: whole(duration.years())?
                .checked_mul(12)?
                .checked_add(whole(duration.months())?)?,
            days: whole(duration.weeks())?
                .checked_mul(7)?
                .checked_add(whole(duration.days())?)?,
            seconds: exact(duration.hours())?
                .mul_add(3600.0, exact(duration.minutes())?.mul_add(60.0, seconds)),
        })
    }
}
