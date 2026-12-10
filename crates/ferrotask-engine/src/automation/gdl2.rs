// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the automation policy reads of a compiled GDL2 guideline
//! (`docs/architecture.md` section 10.1).
//!
//! Each `OUTPUT` data binding is one output, its id the binding's gt-code
//! and its RM class the entry class its `model_id` names (GDL2 §5.2.2.4).
//! An output whose manifest entry declares worklist targets goes to the
//! worklist and is never committed. A guideline reads the patient's data
//! through its `INPUT` bindings, so every output of one that binds an input
//! is triggered by patient data.

use std::str::FromStr as _;

use openehr_base::v1_2::base_types::identification::archetype_id::ArchetypeId;

use crate::automation::class::RmClass;
use crate::automation::load::{LoadRefusal, LoadRefused, OutputDecl, Refusal, Sink};
use crate::automation::manifest::Manifest;
use crate::automation::trigger::{Attendance, Trigger};
use crate::gdl2::program::{Origin, Program};
use crate::gdl2::types::RmType;

/// Returns the path a refusal names for a GDL2 data binding.
fn binding_path(id: &str) -> String {
    format!("definition/data_bindings/{id}")
}

/// Returns the outputs of a compiled guideline as the policy reads them.
///
/// `attendance` is how the deployment delivers them and `fired_by` what the
/// deployment's trigger reads.
///
/// # Errors
///
/// Returns [`LoadRefused`] when the manifest declares an output the
/// guideline has no `OUTPUT` binding for.
pub fn outputs(
    program: &Program,
    manifest: &Manifest,
    attendance: Attendance,
    fired_by: Trigger,
) -> Result<Vec<OutputDecl>, LoadRefused> {
    let refusals: Vec<_> = manifest
        .outputs
        .keys()
        .filter(|id| program.bindings.get(*id).is_none_or(|b| b.input))
        .map(|id| LoadRefusal {
            path: binding_path(id),
            refusal: Refusal::NoSuchOutput,
        })
        .collect();
    if !refusals.is_empty() {
        return Err(LoadRefused { refusals });
    }
    let reads_patient_data = program.bindings.values().any(|b| b.input);
    let trigger = fired_by.join(if reads_patient_data {
        Trigger::PatientData
    } else {
        Trigger::Workflow
    });
    Ok(program
        .bindings
        .values()
        .filter(|binding| !binding.input)
        .map(|binding| {
            let declared = manifest.outputs.get(&binding.id);
            let sink = match declared {
                Some(d) if !d.targets.is_empty() => Sink::Worklist(d.targets.clone()),
                // NOTE: section 10.1; an id that names no entry class leaves no RM
                // class, which no unattended commit carries.
                _ => Sink::Cdr(
                    ArchetypeId::from_str(&binding.archetype_id)
                        .ok()
                        .and_then(|id| RmClass::from_rm_name(id.rm_entity())),
                ),
            };
            let count = match binding.elements.keys().collect::<Vec<_>>().as_slice() {
                [element] => program.variables.get(*element).is_some_and(|v| {
                    matches!(v.origin, Origin::Output { .. }) && v.types == [RmType::DvCount]
                }),
                _ => false,
            };
            OutputDecl {
                id: binding.id.clone(),
                path: binding_path(&binding.id),
                declared: declared.map(|d| d.class.clone()),
                sink,
                count,
                attendance,
                trigger,
            }
        })
        .collect())
}
