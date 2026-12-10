// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The facts an action is classified by besides its trigger: the closed
//! action class of each output and operation, and the RM class an output
//! commits (`docs/architecture.md` section 10.1).

use std::fmt;
use std::str::FromStr;

/// The closed action class every output and every external operation
/// carries, declared at upload and confirmed at approval. A new class is a
/// FerroTASK release, never a configuration value.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ActionClass {
    /// An order.
    Order,
    /// The cancellation of an order.
    OrderCancel,
    /// An admission, discharge or transfer event.
    DischargeTransfer,
    /// A change of dose.
    DoseChange,
    /// A computed score.
    Score,
    /// FerroTASK's own worklist ordering, never written to the CDR.
    WorklistPriority,
    /// An observation or a note.
    ObservationNote,
    /// Logistics.
    Logistics,
    /// The cancellation of a task.
    TaskCancel,
    /// Any other clinical action.
    OtherClinical,
}

impl ActionClass {
    /// Every class, in declaration order.
    pub const ALL: [Self; 10] = [
        Self::Order,
        Self::OrderCancel,
        Self::DischargeTransfer,
        Self::DoseChange,
        Self::Score,
        Self::WorklistPriority,
        Self::ObservationNote,
        Self::Logistics,
        Self::TaskCancel,
        Self::OtherClinical,
    ];

    /// Returns whether the class is on the built-in deny-list, refused for
    /// every unattended commit and every unattended external call whatever
    /// the RM class (section 10.1).
    #[must_use]
    pub const fn is_denied(self) -> bool {
        matches!(
            self,
            Self::Order
                | Self::OrderCancel
                | Self::DischargeTransfer
                | Self::DoseChange
                | Self::TaskCancel
        )
    }

    /// Returns the A2b action the class names, for `score` and
    /// `worklist_priority`, the only two classes A2b admits.
    #[must_use]
    pub const fn a2b(self) -> Option<A2bAction> {
        match self {
            Self::Score => Some(A2bAction::Score),
            Self::WorklistPriority => Some(A2bAction::WorklistPriority),
            _ => None,
        }
    }

    /// Returns the class's name as the manifest and the approval spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::OrderCancel => "order_cancel",
            Self::DischargeTransfer => "discharge_transfer",
            Self::DoseChange => "dose_change",
            Self::Score => "score",
            Self::WorklistPriority => "worklist_priority",
            Self::ObservationNote => "observation_note",
            Self::Logistics => "logistics",
            Self::TaskCancel => "task_cancel",
            Self::OtherClinical => "other_clinical",
        }
    }
}

impl fmt::Display for ActionClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A name outside the closed list of action classes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an action class")]
pub struct UnknownActionClass(pub String);

impl FromStr for ActionClass {
    type Err = UnknownActionClass;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|class| class.as_str() == name)
            .ok_or_else(|| UnknownActionClass(name.to_owned()))
    }
}

/// One of the exactly two actions A2b covers (owner decision 9).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum A2bAction {
    /// An unattended commit of an output classified `score`, as an
    /// `OBSERVATION` or `EVALUATION`.
    Score,
    /// Reprioritising the worklist from an output classified
    /// `worklist_priority`.
    WorklistPriority,
}

impl A2bAction {
    /// Returns the action class the action is.
    #[must_use]
    pub const fn class(self) -> ActionClass {
        match self {
            Self::Score => ActionClass::Score,
            Self::WorklistPriority => ActionClass::WorklistPriority,
        }
    }
}

/// The RM entry class an output commits, read from the artefact at load and
/// from the composition at commit.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RmClass {
    /// `OBSERVATION`, derived clinical data.
    Observation,
    /// `EVALUATION`, derived clinical data.
    Evaluation,
    /// `INSTRUCTION`, an order.
    Instruction,
    /// `ACTION`, performed care.
    Action,
    /// `ADMIN_ENTRY`, administrative.
    AdminEntry,
}

impl RmClass {
    /// Returns the class an RM entity name such as `OBSERVATION` names, or
    /// `None` for a name that is no entry class.
    #[must_use]
    pub fn from_rm_name(name: &str) -> Option<Self> {
        Some(match name {
            "OBSERVATION" => Self::Observation,
            "EVALUATION" => Self::Evaluation,
            "INSTRUCTION" => Self::Instruction,
            "ACTION" => Self::Action,
            "ADMIN_ENTRY" => Self::AdminEntry,
            _ => return None,
        })
    }

    /// Returns whether the class is an order or performed care, which no
    /// unattended commit carries (section 10.4 item 1).
    #[must_use]
    pub const fn is_order_or_care(self) -> bool {
        matches!(self, Self::Instruction | Self::Action)
    }

    /// Returns whether `class` committed as this RM class is a pair an
    /// unattended action may carry: `ADMIN_ENTRY` for `logistics`,
    /// `OBSERVATION` or `EVALUATION` for `score`.
    #[must_use]
    pub const fn carries_unattended(self, class: ActionClass) -> bool {
        matches!(
            (class, self),
            (ActionClass::Logistics, Self::AdminEntry)
                | (ActionClass::Score, Self::Observation | Self::Evaluation)
        )
    }
}

/// The items of the never-list of section 10.4 a refusal names.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Never {
    /// Item 1: an unattended order, cancellation, discharge or dose change.
    UnattendedOrder,
    /// Item 2: a commit under another person's identity, or under an
    /// anonymous or shared account where a person triggered it.
    ForeignIdentity,
    /// Item 3: completing a task by timeout.
    CompletionByTimeout,
    /// Item 4: overwriting, amending or deleting a human-authored entry.
    HumanEntryChanged,
    /// Item 5: a pre-approved grant.
    PreApprovedGrant,
    /// Item 6: hiding an automated output, or defaulting a missing input.
    HiddenOrDefaulted,
    /// Item 7: cancelling a task, or removing tasks by branching, unattended.
    UnattendedCancel,
    /// Item 8: an unattended call of a class other than `logistics`, or of
    /// an undeclared operation.
    UnattendedCall,
}

impl Never {
    /// Returns the item's number in section 10.4.
    #[must_use]
    pub const fn item(self) -> u8 {
        match self {
            Self::UnattendedOrder => 1,
            Self::ForeignIdentity => 2,
            Self::CompletionByTimeout => 3,
            Self::HumanEntryChanged => 4,
            Self::PreApprovedGrant => 5,
            Self::HiddenOrDefaulted => 6,
            Self::UnattendedCancel => 7,
            Self::UnattendedCall => 8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_reads_back_from_its_name() {
        for class in ActionClass::ALL {
            assert_eq!(class.as_str().parse::<ActionClass>(), Ok(class));
            assert_eq!(
                serde_json::to_value(class).unwrap(),
                serde_json::Value::String(class.as_str().to_owned())
            );
        }
    }

    #[test]
    fn a_name_outside_the_list_is_refused() {
        assert_eq!(
            "Order".parse::<ActionClass>(),
            Err(UnknownActionClass("Order".to_owned()))
        );
    }

    #[test]
    fn the_deny_list_is_the_five_classes_of_section_10_1() {
        let denied: Vec<_> = ActionClass::ALL
            .into_iter()
            .filter(|c| c.is_denied())
            .collect();
        assert_eq!(
            denied,
            [
                ActionClass::Order,
                ActionClass::OrderCancel,
                ActionClass::DischargeTransfer,
                ActionClass::DoseChange,
                ActionClass::TaskCancel,
            ]
        );
    }

    #[test]
    fn a2b_admits_exactly_score_and_worklist_priority() {
        for class in ActionClass::ALL {
            let expected = matches!(class, ActionClass::Score | ActionClass::WorklistPriority);
            assert_eq!(class.a2b().is_some(), expected, "{class}");
        }
    }
}
