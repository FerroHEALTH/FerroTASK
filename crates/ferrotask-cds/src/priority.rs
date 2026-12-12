// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `task priority` code a `worklist_priority` output's value names (CDS
//! 3.0.0 draft master03, "Automation ceiling and action classes"; master09,
//! `Priority_class`).
//!
//! The output has the type `Terminology_code`, so its written value
//! (`OUTPUT_VALUE.value`, master10) is a code reference of the module's
//! terminology. It names a priority when that reference's code system
//! reference lists `openehr` among its `openehr_ids` and its code is one of
//! the openEHR terminology group `task priority` the Task Planning draft
//! proposes; any other value is no priority, which an unattended act
//! refuses with `A-VALUE` (master13).

use openehr_cds::draft::cds_3_0::terminology::module_terminology::ModuleTerminology;

/// The codes of the openEHR terminology group `task priority` (PROC 2.0.0
/// draft, `TASK.priority`), in the order a worklist ranks them, lowest
/// first.
pub const TASK_PRIORITY: [&str; 4] = ["routine", "urgent", "asap", "stat"];

/// The `TERMINOLOGY_ID` of the openEHR terminology.
pub const OPENEHR: &str = "openehr";

/// Returns the `task priority` code the written value `written` of a
/// `worklist_priority` output names in `terminology`; `None` when it names
/// no code reference, or one outside the openEHR `task priority` group.
#[must_use]
pub fn task_priority(terminology: &ModuleTerminology, written: &str) -> Option<&'static str> {
    let name = written.trim_start_matches('#');
    let reference = terminology
        .codes
        .as_deref()?
        .iter()
        .find(|code| code.name == name)?;
    let openehr = terminology
        .code_systems
        .as_deref()?
        .iter()
        .find(|system| system.name == reference.system)?
        .openehr_ids
        .as_deref()?
        .iter()
        .any(|id| id == OPENEHR);
    if !openehr {
        return None;
    }
    TASK_PRIORITY
        .iter()
        .find(|code| **code == reference.code)
        .copied()
}

#[cfg(test)]
mod tests {
    use openehr_cds::draft::cds_3_0::terminology::module_terminology::ModuleTerminology;

    use super::task_priority;

    /// A terminology whose code references name an openEHR `task priority`
    /// code, a code outside that group and a code of another code system.
    fn terminology() -> ModuleTerminology {
        serde_json::from_str(
            r#"{
              "_type": "MODULE_TERMINOLOGY",
              "term_definitions": [{"_type": "TERM_SET", "language": "en", "terms": [{"_type": "TERM", "code": "t", "text": "t"}]}],
              "code_systems": [
                {"_type": "CODE_SYSTEM_REF", "name": "openehr", "system": "https://specifications.openehr.org/releases/TERM/latest", "openehr_ids": ["openehr"]},
                {"_type": "CODE_SYSTEM_REF", "name": "local", "system": "https://example.org/priorities"}
              ],
              "codes": [
                {"_type": "CODE_REF", "name": "urgent_review", "system": "openehr", "code": "urgent"},
                {"_type": "CODE_REF", "name": "other_group", "system": "openehr", "code": "433"},
                {"_type": "CODE_REF", "name": "local_urgent", "system": "local", "code": "urgent"}
              ]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn a_code_reference_of_the_openehr_task_priority_group_names_its_code() {
        assert_eq!(
            Some("urgent"),
            task_priority(&terminology(), "#urgent_review")
        );
        assert_eq!(
            Some("urgent"),
            task_priority(&terminology(), "urgent_review")
        );
    }

    #[test]
    fn any_other_value_is_no_priority() {
        let terminology = terminology();
        for written in ["#other_group", "#local_urgent", "#nothing", "urgent", ""] {
            assert_eq!(None, task_priority(&terminology, written), "{written}");
        }
    }
}
