// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task priority codes of the PROC 2.0.0 draft: the openEHR
//! terminology group `task priority` (`TASK.priority`), in the order
//! `query_worklist` ranks them ("Worklist operations").
//!
//! The loader admits these codes, and only these, in the openEHR form
//! `[openehr::<code>]` where a priority is expected ("The expression
//! profile"), and the engine ranks and writes them, so both read the one
//! set here.

use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

/// The terminology the `task priority` group belongs to.
pub const PRIORITY_TERMINOLOGY: &str = "openehr";

/// A code of the openEHR terminology group `task priority` the PROC 2.0.0
/// draft proposes (`TASK.priority`), in the draft's worklist order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// `stat`.
    Stat,
    /// `asap`.
    Asap,
    /// `urgent`.
    Urgent,
    /// `routine`.
    Routine,
}

impl Priority {
    /// Every code, in the draft's worklist order.
    pub const ALL: [Self; 4] = [Self::Stat, Self::Asap, Self::Urgent, Self::Routine];

    /// Every code string, in the draft's worklist order.
    pub const CODES: [&'static str; 4] = [
        Self::Stat.code(),
        Self::Asap.code(),
        Self::Urgent.code(),
        Self::Routine.code(),
    ];

    /// Returns the code string.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Stat => "stat",
            Self::Asap => "asap",
            Self::Urgent => "urgent",
            Self::Routine => "routine",
        }
    }

    /// Returns the code `code_string` names, `None` for any other.
    #[must_use]
    pub fn from_code(code_string: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|priority| priority.code() == code_string)
    }

    /// Returns the code `coded` carries, `None` for a code of another
    /// terminology or outside the group.
    #[must_use]
    pub fn of(coded: &TerminologyCode) -> Option<Self> {
        (coded.terminology_id == PRIORITY_TERMINOLOGY)
            .then(|| Self::from_code(&coded.code_string))
            .flatten()
    }

    /// Returns the code as the `DV_CODED_TEXT` a task execution carries.
    #[must_use]
    pub fn coded(self) -> DvCodedText {
        DvCodedText {
            value: self.code().to_owned(),
            hyperlink: None,
            formatting: None,
            mappings: None,
            language: None,
            encoding: None,
            defining_code: CodePhrase {
                terminology_id: TerminologyId {
                    value: PRIORITY_TERMINOLOGY.to_owned(),
                },
                code_string: self.code().to_owned(),
                preferred_term: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Priority;

    #[test]
    fn the_code_strings_follow_the_codes() {
        for (priority, code) in Priority::ALL.into_iter().zip(Priority::CODES) {
            assert_eq!(priority.code(), code);
            assert_eq!(Some(priority), Priority::from_code(code));
        }
        assert_eq!(None, Priority::from_code("elective"));
    }
}
