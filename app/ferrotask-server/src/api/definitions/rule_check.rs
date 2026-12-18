// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A definition held to the definition rules against the stored definitions
//! and modules, and the templates it names.

use super::{Finding, Stored};
use crate::api::Shared;
use crate::api::error::{ApiError, Terminology};
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_store::library::{self};
use ferrotask_tp::read::read;
use ferrotask_tp::rules::{self, Ports};
use ferrotask_tp::source::ModuleSource;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use sqlx::PgConnection;
use std::collections::BTreeMap;

/// The complete `DEFINITION_ID` of `definition`.
pub(super) fn definition_id(definition: &ProcDefinition) -> &str {
    match definition {
        ProcDefinition::WorkPlan(plan) => &plan.definition_id.value,
        ProcDefinition::TaskDefinition(task) => &task.definition_id.value,
    }
}

/// The decision modules the store holds, by complete `MODULE_ID`, which a
/// definition's decision calls resolve against (rule D6).
pub(super) struct Modules(BTreeMap<String, DecisionModule>);

impl ModuleSource for Modules {
    fn module(&self, id: &str) -> Option<&DecisionModule> {
        self.0.get(id)
    }
}

/// Reads every stored decision module.
pub(super) async fn stored_modules(conn: &mut PgConnection) -> Result<Modules, ApiError> {
    let mut modules = BTreeMap::new();
    for stored in library::modules(conn)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        let module: DecisionModule =
            serde_json::from_slice(&stored.canonical).map_err(|error| ApiError::store(&error))?;
        modules.entry(module.id.value.clone()).or_insert(module);
    }
    Ok(Modules(modules))
}

/// Reads every stored definition and decision module, which a definition's
/// dependencies and decision calls resolve against.
pub(super) async fn sources(api: &Shared) -> Result<(Stored, Modules), ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let definitions = super::stored(&mut conn).await?;
    let modules = stored_modules(&mut conn).await?;
    Ok((definitions, modules))
}

/// Reads `body` and checks it against the definition rules, with its
/// dependencies resolved against `definitions` and its decision calls
/// against `modules`, and a published definition's signatures verified
/// under `keyring`.
pub(super) fn check(
    body: &[u8],
    definitions: &Stored,
    modules: &Modules,
    keyring: &Keyring,
) -> Result<ProcDefinition, Vec<Finding>> {
    let definition = read(body).map_err(|error| {
        // NOTE: PROC 2.0.0 draft, "Definition rules": a member the class model does not define breaks D1.
        vec![Finding {
            terminology: Terminology::Proc,
            rule: "D1".to_owned(),
            invariant: None,
            path: error.pointer().to_owned(),
            reason: error.kind().to_string(),
        }]
    })?;
    let mut refusals = rules::check(
        &definition,
        Ports {
            definitions,
            modules,
            expressions: &ProcExpressions,
            signatures: keyring,
        },
    );
    match rules::template::check(&definition, &ferrotask_tp::template::Templates::default()) {
        Ok(more) => refusals.extend(more),
        Err(error) => {
            return Err(vec![Finding {
                terminology: Terminology::Proc,
                rule: "D7".to_owned(),
                invariant: None,
                path: String::new(),
                reason: error.to_string(),
            }]);
        }
    }
    if refusals.is_empty() {
        Ok(definition)
    } else {
        Err(refusals.iter().map(Finding::from).collect())
    }
}

/// The ADL 1.4 template ids `definition` names: each `TEMPLATE_ID` of an
/// `ENTRY_ACTION` or a `DATA_SET_SPEC`, and each data requirement's
/// `template_id`, in their order.
#[expect(
    clippy::disallowed_types,
    reason = "the definition's canonical JSON, the wire seam the template ids are read from"
)]
pub(super) fn template_ids(definition: &ProcDefinition) -> Result<Vec<String>, ApiError> {
    fn walk(value: &serde_json::Value, found: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(fields) => {
                let class = fields.get("_type").and_then(serde_json::Value::as_str);
                let named = match (class, fields.get("template_id")) {
                    (Some("ENTRY_ACTION" | "DATA_SET_SPEC"), Some(id)) => id
                        .get("value")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    (Some("DATA_REQUIREMENT"), Some(id)) => id.as_str().map(str::to_owned),
                    _ => None,
                };
                if let Some(id) = named
                    && !found.contains(&id)
                {
                    found.push(id);
                }
                for value in fields.values() {
                    walk(value, found);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    walk(value, found);
                }
            }
            _ => {}
        }
    }
    let value = serde_json::to_value(definition).map_err(|error| ApiError::store(&error))?;
    let mut found = Vec::new();
    walk(&value, &mut found);
    Ok(found)
}
