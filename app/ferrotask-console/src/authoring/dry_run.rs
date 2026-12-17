// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The findings of a dry run's validation report, in the console's words.

use ferrohealth_ui::view::code::Gravity;
use ferrohealth_ui::view::tree_form::TreeFinding;
use openehr_proc::draft::proc_2_0::binding::validation_report::ValidationReport;

use crate::locale::messages::Msg;

/// The findings of a dry run's `report`.
///
/// Each is its pointer as the server wrote it, its code and the console's words for a definition rule or a load check (PROC
/// 2.0.0 draft and CDS 3.0.0 draft master10, `VALIDATION_REPORT`).
#[must_use]
pub fn findings(report: &ValidationReport) -> Vec<(String, String, Msg)> {
    let pointers = report.pointers.as_deref().unwrap_or_default();
    report
        .refusals
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(index, refusal)| {
            let code = refusal.defining_code.code_string.clone();
            let words = if code.starts_with("L-") {
                Msg::AuthoringFindingLoadCheck
            } else {
                Msg::AuthoringFindingRule
            };
            // NOTE: PROC 2.0.0 draft, `VALIDATION_REPORT`: `pointers` holds one per refusal, so a refusal past its end names the whole definition.
            let pointer = pointers.get(index).cloned().unwrap_or_default();
            (pointer, code, words)
        })
        .collect()
}

/// The tree form finding of `pointer`, `code` and `message`, an error.
#[must_use]
pub fn finding(pointer: String, code: &str, message: String) -> TreeFinding {
    TreeFinding {
        pointer,
        gravity: Gravity::Error,
        code: code.to_owned(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use openehr_proc::draft::proc_2_0::binding::validation_report::ValidationReport;

    use super::findings;
    use crate::locale::messages::Msg;

    #[test]
    fn a_report_gives_each_code_its_pointer_and_the_consoles_words() {
        let report: ValidationReport = serde_json::from_value(serde_json::json!({
            "_type": "VALIDATION_REPORT",
            "refusals": [
                {"_type": "DV_CODED_TEXT", "value": "D3", "defining_code": {"terminology_id": {"value": "openehr_proc"}, "code_string": "D3"}},
                {"_type": "DV_CODED_TEXT", "value": "L-TERM-TEXT", "defining_code": {"terminology_id": {"value": "openehr_cds"}, "code_string": "L-TERM-TEXT"}}
            ],
            "pointers": ["/plans/0/id"],
            "messages": ["synthetic server message", "synthetic server message"]
        }))
        .expect("a report");
        assert_eq!(
            vec![
                (
                    String::from("/plans/0/id"),
                    String::from("D3"),
                    Msg::AuthoringFindingRule
                ),
                (
                    String::new(),
                    String::from("L-TERM-TEXT"),
                    Msg::AuthoringFindingLoadCheck
                ),
            ],
            findings(&report)
        );
        assert_eq!(
            Vec::<(String, String, Msg)>::new(),
            findings(&serde_json::from_str("{}").expect("an empty report"))
        );
    }
}
