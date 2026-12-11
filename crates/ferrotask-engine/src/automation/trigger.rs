// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The trigger of an action: whether what fires it reads patient data, and
//! whether a person or the engine fires it (`docs/architecture.md` section
//! 10.1).

/// Where a free variable of an expression takes its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    /// An element of a CDS 3.0.0 `DATA_REQUIREMENT` a decision module reads.
    RequirementElement,
    /// An `EXTERNAL_VARIABLE` populated from the CDR by its data
    /// requirements or a `QUERY_CALL`.
    ExternalQuery,
    /// A plan context variable a built-in call (`cdr.aql`) or a decision
    /// call binds.
    BuiltInResult,
    /// A timer.
    Timer,
    /// A transition.
    Transition,
    /// Plan state.
    PlanState,
}

impl Source {
    /// Returns whether the value is populated from the CDR.
    #[must_use]
    pub const fn is_patient_derived(self) -> bool {
        matches!(
            self,
            Self::RequirementElement | Self::ExternalQuery | Self::BuiltInResult
        )
    }
}

/// What an action's trigger reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Trigger {
    /// Only workflow facts: a timer, a transition, plan state.
    #[default]
    Workflow,
    /// Patient data, by at least one patient-derived free variable.
    PatientData,
}

impl Trigger {
    /// Classifies a trigger by the sources of its free variables: patient
    /// data as soon as one of them is patient-derived.
    #[must_use]
    pub fn of(sources: impl IntoIterator<Item = Source>) -> Self {
        if sources.into_iter().any(Source::is_patient_derived) {
            Self::PatientData
        } else {
            Self::Workflow
        }
    }

    /// Returns the trigger of an action both triggers can fire.
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Workflow, Self::Workflow) => Self::Workflow,
            _ => Self::PatientData,
        }
    }
}

/// Who fires an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Firing {
    /// A performer's own action: a transition, a `NOTIFICATION_EVENT` from a
    /// person, a confirmation.
    Human,
    /// Anything else: a timer, a callback, a notification from a system, a
    /// state trigger, the engine reaching a task.
    NonHuman,
}

/// Whether an output reaches the CDR or the worklist through a person or
/// unattended, as its deployment or its plan element sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Attendance {
    /// A person sees it and acts on it under their own identity: a card, a
    /// draft, a commit made in one action by a clinician.
    Attended,
    /// The engine commits or applies it.
    Unattended,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_patient_derived_variable_makes_the_trigger_patient_data() {
        assert_eq!(
            Trigger::of([Source::Timer, Source::PlanState]),
            Trigger::Workflow
        );
        for source in [
            Source::RequirementElement,
            Source::ExternalQuery,
            Source::BuiltInResult,
        ] {
            assert_eq!(
                Trigger::of([Source::Transition, source]),
                Trigger::PatientData
            );
        }
        assert_eq!(Trigger::of([]), Trigger::Workflow);
    }

    #[test]
    fn a_join_reads_patient_data_when_either_side_does() {
        assert_eq!(Trigger::Workflow.join(Trigger::Workflow), Trigger::Workflow);
        assert_eq!(
            Trigger::Workflow.join(Trigger::PatientData),
            Trigger::PatientData
        );
        assert_eq!(
            Trigger::PatientData.join(Trigger::Workflow),
            Trigger::PatientData
        );
    }
}
