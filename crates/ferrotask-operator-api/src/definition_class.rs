// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The class part of a `DEFINITION_ID` (PROC 2.0.0 draft, "Definition
//! identifiers": `definition-id = namespace "::" "openEHR-PROC-" class "."
//! concept-id`, `class = "WORK_PLAN" / "TASK_DEFINITION"`).

use std::fmt;

/// The prefix the `definition-id` production puts before the class.
const PREFIX: &str = "openEHR-PROC-";

/// The class part of a `DEFINITION_ID`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DefinitionClass {
    /// `WORK_PLAN`.
    WorkPlan,
    /// `TASK_DEFINITION`.
    TaskDefinition,
}

impl DefinitionClass {
    /// Returns the class name as the identifier spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkPlan => "WORK_PLAN",
            Self::TaskDefinition => "TASK_DEFINITION",
        }
    }

    /// The class the identifier spells `text`, `None` for any other text.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        [Self::WorkPlan, Self::TaskDefinition]
            .into_iter()
            .find(|class| class.as_str() == text)
    }

    /// Reads `"openEHR-PROC-" class "."` from the start of `rest`, the part
    /// of a `DEFINITION_ID` after its namespace's `::`, and returns the class
    /// with what follows it, `None` when `rest` does not start so.
    #[must_use]
    pub fn split(rest: &str) -> Option<(Self, &str)> {
        let (class, after) = rest.strip_prefix(PREFIX)?.split_once('.')?;
        Some((Self::named(class)?, after))
    }

    /// The class `declared_id` names, `None` when it reads as no
    /// `DEFINITION_ID` up to its concept part, such as a `MODULE_ID`.
    #[must_use]
    pub fn of(declared_id: &str) -> Option<Self> {
        let (_namespace, rest) = declared_id.split_once("::")?;
        Self::split(rest).map(|(class, _concept)| class)
    }
}

impl fmt::Display for DefinitionClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::DefinitionClass;

    #[test]
    fn the_class_is_read_from_a_definition_id() {
        assert_eq!(
            Some(DefinitionClass::WorkPlan),
            DefinitionClass::of("org.example::openEHR-PROC-WORK_PLAN.round.v1.0.0")
        );
        assert_eq!(
            Some(DefinitionClass::TaskDefinition),
            DefinitionClass::of("org.example::openEHR-PROC-TASK_DEFINITION.observe.v1.0.0")
        );
    }

    #[test]
    fn an_identifier_of_no_definition_class_names_none() {
        for id in [
            "org.example::sepsis.v1.0.0",
            "org.example::openEHR-PROC-TASK_PLAN.round.v1.0.0",
            "org.example::openEHR-PROC-WORK_PLAN",
            "openEHR-PROC-WORK_PLAN.round.v1.0.0",
            "org.example::openehr-proc-WORK_PLAN.round.v1.0.0",
        ] {
            assert_eq!(None, DefinitionClass::of(id), "{id}");
        }
    }

    #[test]
    fn a_class_reads_only_as_the_identifier_spells_it() {
        for class in [DefinitionClass::WorkPlan, DefinitionClass::TaskDefinition] {
            assert_eq!(Some(class), DefinitionClass::named(class.as_str()));
        }
        for refused in ["work_plan", "TASK", "DECISION_MODULE", ""] {
            assert_eq!(None, DefinitionClass::named(refused), "{refused}");
        }
    }
}
