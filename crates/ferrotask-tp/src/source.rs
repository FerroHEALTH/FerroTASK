// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a definition's check reaches beyond the definition: the loaded
//! definitions it depends on, the loaded decision modules it calls, the EL
//! expression check, and the loaded templates.
//!
//! Each is a port, so the loader holds no copy of the CDS module loader or
//! the expression check: the CDS loader's loaded set answers
//! [`ModuleSource`], and `ferrotask-engine`'s expression check answers
//! [`ExpressionCheck`].

use std::collections::BTreeSet;
use std::error::Error;

use openehr_adl::instance::InstanceFinding;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

/// The loaded definitions, by complete `DEFINITION_ID`.
pub trait DefinitionSource {
    /// Returns the loaded definition `id` names, if any.
    fn definition(&self, id: &str) -> Option<&ProcDefinition>;
}

/// The loaded decision modules, by complete `MODULE_ID`.
pub trait ModuleSource {
    /// Returns the loaded module `id` names, if any.
    fn module(&self, id: &str) -> Option<&DecisionModule>;
}

/// The names an expression is checked in: each context variable of the
/// definition, and any name the place binds (`selected`, a repeat's
/// `instance_variable`), each with its declared BMM type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpressionScope {
    /// Each name with its BMM type, such as `("lactate", "DV_QUANTITY")`.
    pub variables: Vec<(String, String)>,
}

/// The EL check of an inline expression (PROC 2.0.0 draft, "The expression
/// profile", adopting the CDS draft's profile and type environment).
pub trait ExpressionCheck {
    /// Checks `expression` in `scope` against the BMM type `declared`, and
    /// returns the names of `scope` it reads.
    ///
    /// `openehr_codes` are the codes of the `openehr` terminology the place
    /// expects, which the profile admits in the openEHR form
    /// `[openehr::<code>]`: the task priority codes for a `priority`, none
    /// elsewhere.
    ///
    /// # Errors
    ///
    /// The check's refusal, which the loader reports as rule D4.
    fn check(
        &self,
        expression: &str,
        declared: &str,
        openehr_codes: &[&str],
        scope: &ExpressionScope,
    ) -> Result<BTreeSet<String>, Box<dyn Error + Send + Sync>>;

    /// Returns whether the BMM type `sub` conforms to the BMM type `sup`;
    /// `false` when either does not read as a type.
    fn conforms(&self, sub: &str, sup: &str) -> bool;

    /// Returns the variable names `expression` reads; none for one that
    /// does not parse, which [`Self::check`] refuses.
    fn reads(&self, expression: &str) -> BTreeSet<String>;
}

/// The loaded templates a definition's `archetype_details` names (rule D7).
pub trait TemplateCheck {
    /// Checks `definition` against the operational template `template_id`,
    /// and returns every finding in document order; `None` when no such
    /// template is loaded.
    ///
    /// # Errors
    ///
    /// The failure to write the definition as canonical JSON.
    fn check(
        &self,
        template_id: &str,
        definition: &ProcDefinition,
    ) -> Result<Option<Vec<InstanceFinding>>, serde_json::Error>;
}
