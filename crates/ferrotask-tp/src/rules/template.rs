// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Rule D7: a definition whose `archetype_details` names a template conforms
//! to it (PROC 2.0.0 draft, "Archetypes and templates of definitions" and
//! the Conformance chapter's D7).

use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use crate::refusal::{Fault, Refusal};
use crate::source::TemplateCheck;

/// The JSON pointer of the template a definition names.
const TEMPLATE_ID: &str = "/archetype_details/template_id/value";

/// Returns every refusal of `definition` under D7: none when it names no
/// template, one when the template is not loaded, and one per finding of
/// the template's instance check.
///
/// # Errors
///
/// The failure to write the definition as canonical JSON.
pub fn check(
    definition: &ProcDefinition,
    templates: &dyn TemplateCheck,
) -> Result<Vec<Refusal>, serde_json::Error> {
    let details = match definition {
        ProcDefinition::WorkPlan(plan) => plan.archetype_details.as_deref(),
        ProcDefinition::TaskDefinition(task) => task.archetype_details.as_deref(),
    };
    let Some(template_id) = details.and_then(|details| details.template_id.as_ref()) else {
        return Ok(Vec::new());
    };
    let template_id = template_id.value.as_str();
    Ok(match templates.check(template_id, definition)? {
        None => vec![Refusal {
            path: TEMPLATE_ID.to_owned(),
            fault: Fault::TemplateNotLoaded {
                template_id: template_id.to_owned(),
            },
        }],
        Some(findings) => findings
            .into_iter()
            .map(|finding| Refusal {
                path: finding.instance_path.clone(),
                fault: Fault::Template(finding),
            })
            .collect(),
    })
}
