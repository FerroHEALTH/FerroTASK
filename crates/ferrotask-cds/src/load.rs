// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a load reads besides the module.
//!
//! A load reads the keys the deployment trusts, the templates the CDR serves
//! and the Task Planning definitions loaded; a deployment is checked again
//! (CDS 3.0.0 draft, master13, Load refusals: "Checks marked deployment run
//! again when a deployment sets parameter values").

use std::collections::BTreeMap;

use ferrotask_tp::source::DefinitionSource;
use openehr_cds::draft::cds_3_0::result::named_value::NamedValue;
use openehr_lang::v1_1::el::value::ElValue;

use crate::artefact::Artefacts;
use crate::check::items;
use crate::evaluate::request::json_value;
use crate::set::LoadedModule;
use ferrotask_tp::trust::Keyring;

/// The sources one load reads.
#[derive(Clone, Copy)]
pub struct LoadContext<'a> {
    /// The keys the deployment trusts, by signer namespace.
    pub keyring: &'a Keyring,
    /// The templates the CDR serves, and the archetypes they hold.
    pub artefacts: &'a Artefacts,
    /// The loaded Task Planning definitions a `plan_activation` names.
    pub definitions: &'a dyn DefinitionSource,
}

impl std::fmt::Debug for LoadContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadContext")
            .field("keyring", self.keyring)
            .finish_non_exhaustive()
    }
}

/// The EL literal a deployed parameter value of `module` stands for.
///
/// The value is read from the canonical JSON of the declared type (the
/// governance profile, `DEPLOYMENT.parameters`; master03,
/// `PARAMETER_DEFINITION`); `None` for an undeclared parameter or a value of
/// no literal of its type.
#[must_use]
pub fn deployed_literal(module: &LoadedModule, supplied: &NamedValue) -> Option<String> {
    items(&module.module().parameters)
        .iter()
        .find(|declared| declared.name == supplied.name)
        .and_then(|declared| json_value(module, &declared.r#type, &supplied.value))
        .as_ref()
        .and_then(literal_text)
}

/// The EL literal of every deployed parameter value of `module`, by name.
///
/// # Errors
///
/// Returns the name of the first value [`deployed_literal`] does not read.
pub fn deployed_literals(
    module: &LoadedModule,
    parameters: &[NamedValue],
) -> Result<BTreeMap<String, String>, String> {
    parameters
        .iter()
        .map(|supplied| {
            deployed_literal(module, supplied)
                .map(|literal| (supplied.name.clone(), literal))
                .ok_or_else(|| supplied.name.clone())
        })
        .collect()
}

/// The EL literal text of a primitive value; `None` for a value EL writes
/// no literal of.
fn literal_text(value: &ElValue) -> Option<String> {
    Some(match value {
        ElValue::Boolean(true) => "True".to_owned(),
        ElValue::Boolean(false) => "False".to_owned(),
        ElValue::Integer(n) => n.to_string(),
        ElValue::Integer64(n) => n.to_string(),
        ElValue::Real(x) => format!("{x:?}"),
        ElValue::Double(x) => format!("{x:?}"),
        ElValue::String(text) => serde_json::to_string(text).ok()?,
        ElValue::Date(text)
        | ElValue::Time(text)
        | ElValue::DateTime(text)
        | ElValue::Duration(text)
        | ElValue::TerminologyCode(text) => text.clone(),
        _ => return None,
    })
}
