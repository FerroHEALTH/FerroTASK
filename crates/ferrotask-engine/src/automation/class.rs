// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The facts an action is classified by besides its trigger.
//!
//! They are the action class each output, action and card of a decision
//! module carries (CDS 3.0.0 draft master03, "Automation ceiling and action
//! classes"; master09, `ACTION_CLASS`), which every external operation
//! carries too, and the RM class an output commits (`docs/architecture.md`
//! section 10.1).

use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

/// Returns whether `class` is never unattended: refused for every
/// unattended commit and every unattended external call whatever the RM
/// class (CDS 3.0.0 draft master03, "Load-time rules").
#[must_use]
pub fn never_unattended(class: &ActionClass) -> bool {
    // NOTE: CDS 3.0.0 draft master09, ACTION_CLASS: the list is closed, so a value outside it fails closed.
    matches!(
        class,
        ActionClass::Order
            | ActionClass::OrderCancel
            | ActionClass::DischargeTransfer
            | ActionClass::DoseChange
            | ActionClass::TaskCancel
            | ActionClass::WorklistPriority
            | ActionClass::Other(_)
    )
}

/// Returns whether `class` is outside the closed list of master09.
#[must_use]
pub fn outside_list(class: &ActionClass) -> bool {
    matches!(
        class,
        ActionClass::TaskCancel | ActionClass::WorklistPriority | ActionClass::Other(_)
    )
}

/// Returns the A2b action `class` names: only `score`, the one class whose
/// output may act without a person (CDS 3.0.0 draft master03, "What may run
/// without a person").
#[must_use]
pub fn a2b(class: &ActionClass) -> Option<A2bAction> {
    match class {
        ActionClass::Score => Some(A2bAction::Score),
        _ => None,
    }
}

/// The action A2b covers (owner decision 9).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum A2bAction {
    /// An unattended commit of an output classified `score`, as an
    /// `OBSERVATION` or `EVALUATION`.
    Score,
}

impl A2bAction {
    /// Returns the action class the action is.
    #[must_use]
    pub fn class(self) -> ActionClass {
        match self {
            Self::Score => ActionClass::Score,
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
    pub fn carries_unattended(self, class: &ActionClass) -> bool {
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
    /// Item 3: completing a task that commits to an EHR by an engine move, a
    /// timeout included.
    EngineCompletion,
    /// Item 4: overwriting, amending or deleting a human-authored entry.
    HumanEntryChanged,
    /// Item 5: a pre-approved grant.
    PreApprovedGrant,
    /// Item 6: hiding an automated output, or defaulting a missing input.
    HiddenOrDefaulted,
    /// Item 7: cancelling a task unattended on patient values, or moving a
    /// person's started task other than through a `HOLD`.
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
            Self::EngineCompletion => 3,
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

    const ALL: [ActionClass; 10] = [
        ActionClass::Order,
        ActionClass::OrderCancel,
        ActionClass::DischargeTransfer,
        ActionClass::DoseChange,
        ActionClass::TaskCancel,
        ActionClass::Score,
        ActionClass::WorklistPriority,
        ActionClass::ObservationNote,
        ActionClass::Logistics,
        ActionClass::OtherClinical,
    ];

    #[test]
    fn the_never_unattended_classes_are_the_four_of_master03_and_every_class_outside_the_list() {
        let never: Vec<_> = ALL.iter().filter(|c| never_unattended(c)).collect();
        assert_eq!(
            never,
            [
                &ActionClass::Order,
                &ActionClass::OrderCancel,
                &ActionClass::DischargeTransfer,
                &ActionClass::DoseChange,
                &ActionClass::TaskCancel,
                &ActionClass::WorklistPriority,
            ]
        );
    }

    #[test]
    fn a_class_outside_the_closed_list_is_never_unattended() {
        assert!(never_unattended(&ActionClass::from_wire("Order")));
        assert!(outside_list(&ActionClass::from_wire("worklist_priority")));
        assert!(outside_list(&ActionClass::from_wire("task_cancel")));
        assert_eq!(None, a2b(&ActionClass::from_wire("score ")));
    }

    #[test]
    fn a2b_admits_exactly_score() {
        for class in ALL {
            assert_eq!(
                a2b(&class).is_some(),
                class == ActionClass::Score,
                "{}",
                class.as_str()
            );
            if let Some(action) = a2b(&class) {
                assert_eq!(class, action.class());
            }
        }
    }
}
