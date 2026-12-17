// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The type environment of an expression: the caller's names, the import
//! aliases, `DECISION_CONTEXT`, and the features of the RM types.
//!
//! CDS master04, "The type environment", resolves a name in this order:
//! a bound quantifier variable (the checker's own locals), a feature of the
//! caller's scope (a PROC context variable, a CDS module feature), an
//! import alias used as a qualifier, then a feature of `DECISION_CONTEXT`.

use std::collections::BTreeMap;

use openehr_lang::v1_1::el;
use openehr_lang::v1_1::el::ElOperator;
use openehr_lang::v1_1::el::check::conforms;
use openehr_lang::v1_1::el::types::{ElType, Operands, TypeEnv};
use openehr_rm::v1_2::model::{Container, RmAttribute};
use openehr_rm::v1_2::typing::{RmType, attribute_type};

use crate::expression::types::parse_type;
use crate::expression::{context, operators};

/// The model type an import alias types as, so that `alias.name` resolves
/// in the alias's scope; `@` is in no BMM class name.
const ALIAS_PREFIX: &str = "@alias:";

/// The suffix of a record type's name; `#` is in no BMM class name.
const RECORD_SUFFIX: &str = "#record";

/// The caller's names, in the second and third levels of master04's order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scope {
    variables: BTreeMap<String, ElType>,
    functions: BTreeMap<String, (Vec<ElType>, ElType)>,
    qualifiers: BTreeMap<String, Scope>,
    records: BTreeMap<String, BTreeMap<String, ElType>>,
}

impl Scope {
    /// Adds a name read without arguments: a variable, an input, a
    /// definition, a data requirement or an output.
    pub fn variable(&mut self, name: impl Into<String>, ty: ElType) -> &mut Self {
        self.variables.insert(name.into(), ty);
        self
    }

    /// Adds a function with its parameter types, in call order, and its
    /// result type.
    pub fn function(
        &mut self,
        name: impl Into<String>,
        parameters: Vec<ElType>,
        result: ElType,
    ) -> &mut Self {
        self.functions.insert(name.into(), (parameters, result));
        self
    }

    /// Adds an import alias, usable only as the qualifier of `alias.name`,
    /// whose features are `scope`'s.
    pub fn qualifier(&mut self, alias: impl Into<String>, scope: Scope) -> &mut Self {
        self.qualifiers.insert(alias.into(), scope);
        self
    }

    /// Adds a record type of named fields, such as a data requirement row
    /// (CDS master04, "The type environment": "a tuple of named features"),
    /// and returns the model type a variable of it is declared with.
    ///
    /// The type is named `name#record`, which no RM class name can be.
    pub fn record(&mut self, name: &str, fields: Vec<(String, ElType)>) -> ElType {
        let type_name = format!("{name}{RECORD_SUFFIX}");
        self.records
            .insert(type_name.clone(), fields.into_iter().collect());
        ElType::Model(type_name)
    }

    /// Returns whether `name` resolves in this scope without a qualifier:
    /// a variable, a function or an alias.
    #[must_use]
    pub fn declares(&self, name: &str) -> bool {
        self.variables.contains_key(name)
            || self.functions.contains_key(name)
            || self.qualifiers.contains_key(name)
    }

    pub(super) fn has_feature(&self, name: &str) -> bool {
        self.variables.contains_key(name) || self.functions.contains_key(name)
    }

    pub(super) fn alias(&self, name: &str) -> Option<&Scope> {
        self.qualifiers.get(name)
    }

    fn lookup(&self, name: &str, args: Option<&[ElType]>, env: &Env<'_>) -> Option<ElType> {
        match args {
            None => self.variables.get(name).cloned(),
            Some(args) => {
                let (parameters, result) = self.functions.get(name)?;
                (parameters.len() == args.len()
                    && args
                        .iter()
                        .zip(parameters)
                        .all(|(arg, parameter)| conforms(arg, parameter, env)))
                .then(|| result.clone())
            }
        }
    }
}

/// Returns whether `name` is a feature of `DECISION_CONTEXT`, the fourth
/// level of master04's name resolution.
#[must_use]
pub fn is_context_feature(name: &str) -> bool {
    context::function(name).is_some()
}

/// The EL type of a model attribute: its declared type in its container.
fn attribute_el_type(attribute: &RmAttribute, item: &str) -> Option<ElType> {
    let item = parse_type(item).ok()?;
    Some(match attribute.container {
        Container::None => item,
        Container::List => ElType::List(Box::new(item)),
        Container::Set => ElType::Set(Box::new(item)),
        Container::Hash => ElType::Map(Box::new(ElType::String), Box::new(item)),
    })
}

/// The [`TypeEnv`] `openehr-lang`'s checker types an expression in.
#[derive(Debug)]
pub(super) struct Env<'a> {
    scope: &'a Scope,
}

impl<'a> Env<'a> {
    pub(super) fn new(scope: &'a Scope) -> Self {
        Self { scope }
    }

    /// Whether `name` is a variable or function of the caller's scope.
    pub(super) fn declares_feature(&self, name: &str) -> bool {
        self.scope.has_feature(name)
    }
}

impl TypeEnv for Env<'_> {
    fn feature(
        &self,
        scope: el::types::Scope<'_>,
        name: &str,
        args: Option<&[ElType]>,
    ) -> Option<ElType> {
        match scope {
            el::types::Scope::Context => {
                if self.scope.has_feature(name) {
                    return self.scope.lookup(name, args, self);
                }
                if args.is_none() && self.scope.alias(name).is_some() {
                    return Some(ElType::Model(format!("{ALIAS_PREFIX}{name}")));
                }
                // NOTE: CDS master04, "The type environment": a context
                // feature without parameters reads with or without `()`.
                context::call(name, args.unwrap_or_default(), self)
            }
            el::types::Scope::Value(ElType::Model(model)) => {
                if let Some(alias) = model.strip_prefix(ALIAS_PREFIX) {
                    return self.scope.alias(alias)?.lookup(name, args, self);
                }
                if args.is_some() {
                    return None;
                }
                if model.ends_with(RECORD_SUFFIX) {
                    return self.scope.records.get(model.as_str())?.get(name).cloned();
                }
                let found = attribute_type(&RmType::simple(model.as_str()), name).ok()?;
                attribute_el_type(found.attribute, &found.item.to_string())
            }
            el::types::Scope::Value(_) | el::types::Scope::Type(_) => None,
        }
    }

    fn operator(&self, operator: ElOperator, operands: Operands<'_>) -> Option<ElType> {
        operators::operator(operator, operands)
    }

    fn conversion(&self, from: &ElType) -> Option<ElType> {
        operators::conversion(from)
    }

    fn is_type(&self, name: &str) -> bool {
        openehr_rm::v1_2::model::class(name).is_some()
    }

    fn model_conforms(&self, sub: &str, sup: &str) -> bool {
        !sub.starts_with(ALIAS_PREFIX)
            && !sub.ends_with(RECORD_SUFFIX)
            && openehr_rm::v1_2::model::is_a(sub, sup)
    }
}

/// Returns whether `ty` is the type an import alias reads as, which only a
/// qualifier may use.
pub(super) fn is_alias_type(ty: &ElType) -> bool {
    matches!(ty, ElType::Model(model) if model.starts_with(ALIAS_PREFIX))
}
