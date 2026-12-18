// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The EL expression check of the CDS 3.0.0 and PROC 2.0.0 drafts.
//!
//! An expression is EL text (LANG development, EL), read by
//! `openehr-lang`'s parser and typed by its checker. The CDS draft states
//! what an expression may use and how it types (`master04-expressions.adoc`,
//! "The EL profile" and "The type environment"; `master05-temporal.adoc`),
//! and the PROC draft adopts those chapters by reference ("The expression
//! profile"), so this module is the one check both loaders call: a CDS
//! module expression with the module class as its [`Scope`], and a PROC
//! context expression with the definition's context variables as its
//! [`Scope`].
//!
//! [`check`] parses the text, refuses the temporal, quantity and interval
//! forms the drafts refuse at load, refuses each construct the profile
//! refuses, each name that resolves to nothing and each quantifier variable
//! that shadows a name, types the tree and holds its type to the declared
//! one. Each refusal is an [`ExpressionErrorKind`] with the byte offset of
//! the node, which the CDS loader names by its `L-EXPR-*` code and the PROC
//! loader by rule D4, through [`proc::ProcExpressions`].

mod context;
mod operators;
pub mod proc;
mod profile;
pub mod scope;
pub mod types;

use std::collections::BTreeSet;

use openehr_lang::v1_1::el::ast::{Expr, parse_expression};
use openehr_lang::v1_1::el::check::conforms;
use openehr_lang::v1_1::el::types::{ElType, ElTypeError, ElTypeErrorKind};
use openehr_lang::v1_1::el::{self, ElError};

use crate::expression::scope::{Env, Scope};

/// An expression that passed every check, with what it reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    tree: Expr,
    ty: ElType,
    features: BTreeSet<String>,
    qualified: BTreeSet<(String, String)>,
}

impl Checked {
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

    /// Returns every unqualified name the expression reads from the
    /// caller's [`Scope`], in name order.
    #[must_use]
    pub fn features(&self) -> &BTreeSet<String> {
        &self.features
    }

    /// Returns every `(alias, name)` the expression reads through an import
    /// alias, in order.
    #[must_use]
    pub fn qualified(&self) -> &BTreeSet<(String, String)> {
        &self.qualified
    }
}

/// Returns whether the BMM type `sub` conforms to the BMM type `sup` in the
/// CDS type environment (master04, "The type environment"); `false` when
/// either does not read as a type.
#[must_use]
pub fn type_conforms(sub: &str, sup: &str) -> bool {
    let (Ok(sub), Ok(sup)) = (types::parse_type(sub), types::parse_type(sup)) else {
        return false;
    };
    let scope = Scope::default();
    conforms(&sub, &sup, &Env::new(&scope))
}

/// Checks `source` in `scope` and holds its type to `declared`.
///
/// `openehr_codes` are the codes of the `openehr` terminology the place
/// expects, which the PROC profile admits in the openEHR form
/// `[openehr::<code>]` (PROC 2.0.0 draft, "The expression profile"); the
/// CDS profile admits none, so a CDS module passes an empty slice.
///
/// # Errors
///
/// [`ExpressionError`] naming the first refusal, in the order parse,
/// temporal, quantity and interval forms, profile and names, type.
pub fn check(
    source: &str,
    scope: &Scope,
    declared: &ElType,
    openehr_codes: &[&str],
) -> Result<Checked, ExpressionError> {
    let tree = parse_expression(source).map_err(|error| ExpressionError {
        at: parse_offset(&error),
        kind: ExpressionErrorKind::Parse(error),
    })?;
    let env = Env::new(scope);
    profile::forms(&tree, &env)?;
    let reads = profile::screen(&tree, scope, openehr_codes)?;
    let ty = el::check::check(&tree, &env).map_err(|error| type_error(&error))?;
    if !conforms(&ty, declared, &env) {
        return Err(ExpressionError {
            at: tree.at,
            kind: ExpressionErrorKind::Declared {
                found: ty,
                declared: declared.clone(),
            },
        });
    }
    Ok(Checked {
        tree,
        ty,
        features: reads.features,
        qualified: reads.qualified,
    })
}

fn parse_offset(error: &ElError) -> usize {
    match error {
        ElError::Lex { at, .. }
        | ElError::Parse { at, .. }
        | ElError::Unsupported { at, .. }
        | ElError::NestingTooDeep { at, .. }
        | ElError::Unresolved { at, .. } => *at,
    }
}

fn type_error(error: &ElTypeError) -> ExpressionError {
    let kind = match &error.kind {
        ElTypeErrorKind::Unresolved { name } => ExpressionErrorKind::Name {
            qualifier: None,
            name: name.clone(),
        },
        _ => ExpressionErrorKind::Type(error.clone()),
    };
    ExpressionError { at: error.at, kind }
}

/// An expression refused at load, with the byte offset of the node.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("expression refused at byte {at}: {kind}")]
pub struct ExpressionError {
    /// The byte offset of the refused node in the source.
    pub at: usize,
    /// Why it was refused.
    #[source]
    pub kind: ExpressionErrorKind,
}

/// Why an expression was refused.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ExpressionErrorKind {
    /// The text does not parse by the EL grammar (CDS `L-EXPR-PARSE`).
    #[error("the expression does not parse")]
    Parse(#[source] ElError),
    /// A construct the EL profile refuses (CDS `L-EXPR-PROFILE`).
    #[error("the EL profile refuses {construct}")]
    Profile {
        /// The construct, named as the profile table names it.
        construct: &'static str,
    },
    /// A name that resolves to nothing (CDS `L-EXPR-NAME`).
    #[error("`{name}` resolves to nothing")]
    Name {
        /// The import alias of a qualified reference.
        qualifier: Option<String>,
        /// The name as written.
        name: String,
    },
    /// A quantifier variable that also resolves at another level (CDS
    /// `L-NAME-DUPLICATE`).
    #[error("the bound variable `{name}` shadows a name of the scope")]
    Shadow {
        /// The variable as written.
        name: String,
    },
    /// The expression does not type-check (CDS `L-EXPR-TYPE`).
    #[error("the expression does not type-check")]
    Type(#[source] ElTypeError),
    /// The expression's type does not conform to the declared type (CDS
    /// `L-EXPR-TYPE`).
    #[error("the expression types as {found}, which does not conform to {declared}")]
    Declared {
        /// The type the expression checked as.
        found: ElType,
        /// The declared type.
        declared: ElType,
    },
    /// A temporal form the drafts refuse (CDS `L-EXPR-TEMPORAL`).
    #[error("the temporal form is refused: {form}")]
    Temporal {
        /// What was written.
        form: &'static str,
    },
    /// Two quantities multiplied or divided (CDS `L-EXPR-QUANTITY`).
    #[error("two quantities are multiplied or divided")]
    Quantity,
    /// An interval with an excluded continuous bound given to a relation
    /// (CDS `L-EXPR-INTERVAL`).
    #[error("an interval with an excluded bound of a continuous type is given to `{relation}`")]
    Interval {
        /// The relation called.
        relation: String,
    },
}
