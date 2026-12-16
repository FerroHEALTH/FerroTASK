// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the automation policy reads of a stored artefact at its approval,
//! its load report and its grant (`docs/architecture.md` sections 10.2 and
//! 10.3).
//!
//! A decision module's outputs carry their action class, RM class and
//! target (CDS 3.0.0 draft master03 and master09, `OUTPUT_DEFINITION`); an
//! output of class `score` in a module whose ceiling is
//! `unattended_derived` can act unattended, and every other output is a
//! card or a draft a person acts on. A Task Planning definition's dispatch
//! tasks carry what they call (PROC 2.0.0 draft, `SYSTEM_REQUEST_TASK`,
//! `EXTERNAL_REQUEST_TASK`, `HAND_OFF_TASK`). The approver's confirmed
//! classes are stored by output name and by `service/operation`.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::automation::approval::{Confirmation, OperationName};
use ferrotask_engine::automation::class::RmClass;
use ferrotask_engine::automation::load::{
    ArtefactDecl, Dispatch, DispatchDecl, Organisation, OutputDecl,
};
use ferrotask_engine::automation::trigger::{Attendance, Firing, Trigger};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use openehr_base::v1_3::resource::resource_description::ResourceDescription;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

/// A stored artefact whose canonical bytes do not read as its kind.
#[derive(Debug, thiserror::Error)]
#[error("the stored artefact does not read as its kind")]
pub struct Unreadable(#[source] serde_json::Error);

/// Returns the identities `description` names as the artefact's authors,
/// its `original_author` values and `other_contributors`, in order; an
/// approver is none of them (`docs/architecture.md` section 10.2).
#[must_use]
pub fn authors(description: Option<&ResourceDescription>) -> Vec<String> {
    let mut named = BTreeSet::new();
    if let Some(description) = description {
        named.extend(description.original_author.values().cloned());
        named.extend(
            description
                .other_contributors
                .as_deref()
                .unwrap_or_default()
                .iter()
                .cloned(),
        );
    }
    named.into_iter().collect()
}

/// Returns what the policy reads of the stored artefact of `kind` whose
/// canonical bytes are `canonical`.
///
/// # Errors
///
/// Returns [`Unreadable`] when the bytes do not read as `kind`.
pub fn declared(kind: ArtefactKind, canonical: &[u8]) -> Result<ArtefactDecl, Unreadable> {
    match kind {
        ArtefactKind::Cds => {
            let module: DecisionModule = serde_json::from_slice(canonical).map_err(Unreadable)?;
            Ok(module_decl(&module))
        }
        ArtefactKind::Tp => {
            let definition: ProcDefinition =
                serde_json::from_slice(canonical).map_err(Unreadable)?;
            definition_decl(&definition)
        }
    }
}

/// The outputs of `module`.
fn module_decl(module: &DecisionModule) -> ArtefactDecl {
    // NOTE: CDS 3.0.0 draft master03: an absent ceiling is proposal, and an absent action class observation_note.
    let derived = module.automation_ceiling == Some(AutomationCeiling::UnattendedDerived);
    let outputs = module
        .outputs
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(index, output)| {
            let class = output
                .action_class
                .clone()
                .unwrap_or(ActionClass::ObservationNote);
            let unattended = derived && class == ActionClass::Score;
            OutputDecl {
                id: output.name.clone(),
                path: format!("/outputs/{index}"),
                class,
                rm_class: output
                    .rm_class
                    .as_ref()
                    .and_then(|class| RmClass::from_rm_name(class.as_str())),
                attendance: if unattended {
                    Attendance::Unattended
                } else {
                    Attendance::Attended
                },
                trigger: Trigger::PatientData,
            }
        })
        .collect();
    ArtefactDecl {
        outputs,
        dispatches: Vec::new(),
    }
}

/// The dispatches of `definition`, found in its canonical JSON.
#[expect(
    clippy::disallowed_types,
    reason = "the definition's canonical JSON, the wire seam the dispatch tasks are read from"
)]
fn definition_decl(definition: &ProcDefinition) -> Result<ArtefactDecl, Unreadable> {
    fn text<'a>(value: &'a serde_json::Value, pointer: &str) -> Option<&'a str> {
        value.pointer(pointer).and_then(serde_json::Value::as_str)
    }
    fn walk(value: &serde_json::Value, path: &str, found: &mut Vec<DispatchDecl>) {
        match value {
            serde_json::Value::Object(fields) => {
                let firing = if fields.get("performer").is_some_and(|p| !p.is_null()) {
                    Firing::Human
                } else {
                    Firing::NonHuman
                };
                let dispatch = match text(value, "/_type") {
                    Some("HAND_OFF_TASK") => Some(Dispatch::HandOff),
                    Some("EXTERNAL_REQUEST_TASK") => Some(Dispatch::ExternalRequest {
                        organisation: match (
                            text(value, "/recipient/organisation/namespace"),
                            text(value, "/recipient/organisation/id/value"),
                        ) {
                            (Some(namespace), Some(id)) => Some(Organisation {
                                namespace: namespace.to_owned(),
                                id: id.to_owned(),
                            }),
                            _ => None,
                        },
                    }),
                    Some("SYSTEM_REQUEST_TASK")
                        if text(value, "/call/_type") != Some("DECISION_CALL") =>
                    {
                        match (
                            text(value, "/call/service/value"),
                            text(value, "/call/operation"),
                        ) {
                            (Some(service), Some(operation)) => Some(Dispatch::SystemRequest {
                                service: service.to_owned(),
                                operation: operation.to_owned(),
                                firing,
                            }),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(dispatch) = dispatch {
                    // NOTE: docs/architecture.md section 10.3: the approval reads no trigger, so a dispatch counts as one on patient data and the run-time check judges each call anew.
                    found.push(DispatchDecl {
                        path: path.to_owned(),
                        dispatch,
                        trigger: Trigger::PatientData,
                    });
                }
                for (name, member) in fields {
                    walk(member, &format!("{path}/{name}"), found);
                }
            }
            serde_json::Value::Array(values) => {
                for (index, member) in values.iter().enumerate() {
                    walk(member, &format!("{path}/{index}"), found);
                }
            }
            _ => {}
        }
    }
    let value = serde_json::to_value(definition).map_err(Unreadable)?;
    let mut dispatches = Vec::new();
    walk(&value, "", &mut dispatches);
    Ok(ArtefactDecl {
        outputs: Vec::new(),
        dispatches,
    })
}

/// The key a confirmed operation class is stored under.
#[must_use]
pub fn operation_key((service, operation): &OperationName) -> String {
    format!("{service}/{operation}")
}

/// The classes `confirmation` confirms, as an approval row stores them.
#[must_use]
pub fn stored_classes(confirmation: &Confirmation) -> BTreeMap<String, String> {
    confirmation
        .outputs
        .iter()
        .map(|(name, class)| (name.clone(), class.as_str().to_owned()))
        .chain(
            confirmation
                .operations
                .iter()
                .map(|(name, class)| (operation_key(name), class.as_str().to_owned())),
        )
        .collect()
}

/// The signature `systems` declares for each operation `confirmation`
/// confirms, by `service/operation`, as an approval row stores it; an
/// operation the setting no longer declares has none.
#[must_use]
pub fn stored_signatures(
    confirmation: &Confirmation,
    systems: &impl ferrotask_engine::automation::load::Systems,
) -> BTreeMap<String, String> {
    confirmation
        .operations
        .keys()
        .filter_map(|name| {
            systems
                .operation(&name.0, &name.1)
                .map(|operation| (operation_key(name), operation.signature))
        })
        .collect()
}

/// The confirmation an approval stored as `classes`, for `decl`: each
/// output by its name and each called operation by `service/operation`.
#[must_use]
pub fn confirmation_of(decl: &ArtefactDecl, classes: &BTreeMap<String, String>) -> Confirmation {
    let mut confirmation = Confirmation::default();
    for output in &decl.outputs {
        if let Some(class) = classes.get(&output.id) {
            confirmation
                .outputs
                .insert(output.id.clone(), ActionClass::from_wire(class));
        }
    }
    for dispatch in &decl.dispatches {
        if let Dispatch::SystemRequest {
            service, operation, ..
        } = &dispatch.dispatch
        {
            let name = (service.clone(), operation.clone());
            if let Some(class) = classes.get(&operation_key(&name)) {
                confirmation
                    .operations
                    .insert(name, ActionClass::from_wire(class));
            }
        }
    }
    confirmation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_confirmation_reads_back_for_its_artefact() {
        let decl = ArtefactDecl {
            outputs: vec![OutputDecl {
                id: "risk".to_owned(),
                path: "/outputs/0".to_owned(),
                class: ActionClass::Score,
                rm_class: Some(RmClass::Observation),
                attendance: Attendance::Unattended,
                trigger: Trigger::PatientData,
            }],
            dispatches: vec![DispatchDecl {
                path: "/plan/0".to_owned(),
                dispatch: Dispatch::SystemRequest {
                    service: "lab".to_owned(),
                    operation: "order".to_owned(),
                    firing: Firing::NonHuman,
                },
                trigger: Trigger::PatientData,
            }],
        };
        let mut confirmation = Confirmation::default();
        confirmation
            .outputs
            .insert("risk".to_owned(), ActionClass::Score);
        confirmation.operations.insert(
            ("lab".to_owned(), "order".to_owned()),
            ActionClass::Logistics,
        );
        let stored = stored_classes(&confirmation);
        assert_eq!(
            stored.get("lab/order").map(String::as_str),
            Some("logistics")
        );
        assert_eq!(confirmation_of(&decl, &stored), confirmation);
    }
}
