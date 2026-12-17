// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the task definition library shows of a definition: the rows a
//! find keeps, and the facts of one `TASK_DEFINITION` read through the PROC
//! 2.0.0 draft's class model in `openehr-proc`.

use ferrohealth_ui::view::filter::keeps;
use ferrotask_operator_api::artefact::Artefact;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;

use crate::pages::plan_graph::text;

/// The artefacts of `listed` whose identifier or an author holds `words`,
/// ignoring case; empty words keep every one.
#[must_use]
pub fn found<'a>(listed: &'a [Artefact], words: &str) -> Vec<&'a Artefact> {
    listed
        .iter()
        .filter(|artefact| {
            let mut texts = vec![artefact.declared_id.as_str()];
            texts.extend(artefact.authors.iter().map(String::as_str));
            keeps(words, &texts)
        })
        .collect()
}

/// One parameter of a task definition, which the referencing task binds in
/// its `input_map`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// Its name.
    pub name: String,
    /// Its EL type.
    pub kind: String,
    /// Whether an execution cannot be created without it.
    pub required: bool,
    /// What it holds, when the author said.
    pub description: Option<String>,
}

/// What a task made from the definition records and shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Records {
    /// The template of the entries a performable task commits.
    pub entry: Option<String>,
    /// The careflow step the entry records.
    pub transition: Option<String>,
    /// The template of the data set the performer captures.
    pub capture: Option<String>,
    /// The template of the data set shown to the performer.
    pub display: Option<String>,
}

impl Records {
    /// Whether the definition records and shows nothing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entry.is_none()
            && self.transition.is_none()
            && self.capture.is_none()
            && self.display.is_none()
    }
}

/// The facts of one task definition the library draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// Its name, for people.
    pub name: String,
    /// The concrete `TASK` class it is for.
    pub task_kind: String,
    /// The roles any of which qualifies a performer.
    pub roles: Vec<String>,
    /// The instructions to the performer.
    pub instructions: Option<String>,
    /// Its typical duration, ISO 8601.
    pub duration: Option<String>,
    /// Its parameters.
    pub inputs: Vec<Input>,
    /// What it records and shows.
    pub records: Records,
}

/// A loaded definition as the library reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    /// A task definition, with its facts.
    Task(Box<Facts>),
    /// A definition of the other class, a work plan.
    OtherClass,
    /// A definition the class model refuses.
    Refused,
}

/// Reads `definition`, the draft's JSON of a loaded definition.
#[must_use]
pub fn read(definition: &str) -> Read {
    // NOTE: PROC 2.0.0 draft, "Serialisation": a reader refuses a member the class model
    // does not define, so a refused definition is drawn as refused, never in part.
    match serde_json::from_str::<ProcDefinition>(definition) {
        Ok(ProcDefinition::TaskDefinition(task)) => Read::Task(Box::new(facts(&task))),
        Ok(ProcDefinition::WorkPlan(_)) => Read::OtherClass,
        Err(_) => Read::Refused,
    }
}

/// The facts of `task`.
fn facts(task: &TaskDefinition) -> Facts {
    let performer = task.performer.as_ref();
    let inputs = task
        .context
        .iter()
        .flatten()
        .filter_map(|variable| match variable {
            // NOTE: PROC 2.0.0 draft, "TASK_DEFINITION class": its `PARAMETER_VARIABLE`s are its
            // parameters, and `PARAMETER_VARIABLE.is_mandatory` absent is False.
            ContextVariable::ParameterVariable(parameter) => Some(Input {
                name: parameter.name.clone(),
                kind: parameter.r#type.clone(),
                required: parameter.is_mandatory == Some(true),
                description: parameter.description.clone(),
            }),
            ContextVariable::ExternalVariable(_) | ContextVariable::LocalVariable(_) => None,
        })
        .collect();
    let action = task.action.as_ref();
    Facts {
        name: text(&task.name).to_owned(),
        task_kind: task.task_kind.clone(),
        roles: performer
            .and_then(|performer| performer.roles.as_ref())
            .into_iter()
            .flatten()
            .map(|role| role.value.clone())
            .collect(),
        instructions: task
            .instructions
            .as_deref()
            .map(|instructions| text(instructions).to_owned()),
        duration: task
            .expected_duration
            .as_deref()
            .map(|duration| duration.value.clone()),
        inputs,
        records: Records {
            entry: action.map(|action| action.template_id.value.clone()),
            transition: action
                .and_then(|action| action.ism_transition.as_deref())
                .map(|transition| transition.value.clone()),
            capture: task
                .capture
                .as_ref()
                .map(|set| set.template_id.value.clone()),
            display: task
                .display
                .as_ref()
                .map(|set| set.template_id.value.clone()),
        },
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::artefact::{ApprovalState, Artefact};
    use ferrotask_operator_api::settings::schema::ArtefactKind;

    use super::{Input, Read, Records, found, read};

    /// A task definition with a role, instructions, two parameters and an
    /// entry, every value invented.
    const TASK: &str = r#"{
        "_type": "TASK_DEFINITION",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "definition_id": {"_type": "DEFINITION_ID", "value": "org.example::openEHR-PROC-TASK_DEFINITION.synthetic_step.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Synthetic step"},
        "context": [
            {"_type": "LOCAL_VARIABLE", "name": "scratch", "type": "Boolean"},
            {"_type": "PARAMETER_VARIABLE", "name": "urgency", "type": "Integer", "is_mandatory": true, "description": "How soon."},
            {"_type": "PARAMETER_VARIABLE", "name": "note", "type": "String"}
        ],
        "task_kind": "PERFORMABLE_TASK",
        "instructions": {"_type": "DV_TEXT", "value": "Do the synthetic step."},
        "performer": {
            "_type": "PERFORMER_SPEC",
            "roles": [{
                "_type": "DV_CODED_TEXT",
                "value": "Synthetic role",
                "defining_code": {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": "at1"}
            }]
        },
        "action": {"_type": "ENTRY_ACTION", "template_id": {"_type": "TEMPLATE_ID", "value": "synthetic.entry.v1"}},
        "expected_duration": {"_type": "Iso8601_duration", "value": "PT10M"}
    }"#;

    fn listed(id: &str, author: &str) -> Artefact {
        Artefact {
            content_hash: String::from("00"),
            kind: ArtefactKind::Tp,
            declared_id: id.to_owned(),
            version_label: String::from("1.0.0"),
            authors: vec![author.to_owned()],
            approval_state: ApprovalState::Draft,
            uploaded_at: String::from("2026-12-01T09:00:00Z"),
        }
    }

    #[test]
    fn a_find_keeps_the_rows_whose_identifier_or_author_holds_its_words() {
        let rows = [
            listed(
                "org.example::openEHR-PROC-TASK_DEFINITION.a.v1.0.0",
                "Ann Example",
            ),
            listed(
                "org.example::openEHR-PROC-TASK_DEFINITION.b.v1.0.0",
                "Bo Example",
            ),
        ];
        assert_eq!(2, found(&rows, "").len());
        assert_eq!(1, found(&rows, "DEFINITION.A.").len());
        assert_eq!(1, found(&rows, "bo ex").len());
        assert_eq!(0, found(&rows, "nothing like it").len());
    }

    #[test]
    fn a_task_definition_reads_its_role_instructions_inputs_and_records() {
        let Read::Task(facts) = read(TASK) else {
            panic!("the synthetic task definition reads");
        };
        assert_eq!("Synthetic step", facts.name);
        assert_eq!("PERFORMABLE_TASK", facts.task_kind);
        assert_eq!(vec![String::from("Synthetic role")], facts.roles);
        assert_eq!(
            Some("Do the synthetic step."),
            facts.instructions.as_deref()
        );
        assert_eq!(Some("PT10M"), facts.duration.as_deref());
        assert_eq!(
            vec![
                Input {
                    name: String::from("urgency"),
                    kind: String::from("Integer"),
                    required: true,
                    description: Some(String::from("How soon.")),
                },
                Input {
                    name: String::from("note"),
                    kind: String::from("String"),
                    required: false,
                    description: None,
                },
            ],
            facts.inputs,
            "the parameters alone, an absent is_mandatory read as False"
        );
        assert_eq!(
            Records {
                entry: Some(String::from("synthetic.entry.v1")),
                ..Records::default()
            },
            facts.records
        );
    }

    #[test]
    fn a_work_plan_is_of_the_other_class() {
        let plan = include_str!(
            "../../../../../docs/drafts/proc/examples/sepsis_screening.work_plan.json"
        );
        assert_eq!(Read::OtherClass, read(plan));
    }

    #[test]
    fn a_definition_the_class_model_refuses_is_refused() {
        let unknown_member =
            TASK.replacen("\"task_kind\"", "\"synthetic_member\": 1, \"task_kind\"", 1);
        assert_eq!(Read::Refused, read(&unknown_member));
        assert_eq!(Read::Refused, read("not json"));
    }

    #[test]
    fn a_definition_with_no_action_or_data_set_records_nothing() {
        assert!(Records::default().is_empty());
    }
}
