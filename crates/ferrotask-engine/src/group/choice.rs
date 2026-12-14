// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The choice of a branch of a `CHOICE_GROUP` (PROC 2.0.0 draft, "Aggregate
//! state", `CHOICE_GROUP`, `CHOICE_BRANCH`).
//!
//! [`choose`] applies the group's `choice_kind` to the guards' outcomes,
//! [`effect`] says whether the engine's choice takes effect at once or is
//! proposed ("Engine moves, confirmation and the never-list"), and
//! [`override_branch`] checks a performer's choice of another branch
//! against `override`. A chosen branch's body is the only one reached; the
//! others get no execution, and [`unchosen`] names the branches whose
//! scopes the executor leaves, which disarms an event branch's event.

use openehr_proc::draft::proc_2_0::definition::choice_branch::ChoiceBranch;
use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
use openehr_proc::draft::proc_2_0::definition::choice_kind::ChoiceKind;
use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;
use openehr_proc::draft::proc_2_0::definition::override_policy::OverridePolicy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::condition::context::Origin;
use crate::group::Classification;
use crate::group::aggregate::Progress;
use crate::moves::confirmation::{self, Effect, PolicyRefusal};

/// The outcomes a choice reads, one form per `choice_kind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Guards {
    /// `condition`: each guarded branch's condition, in branch order.
    Condition(Vec<Classification>),
    /// `value`: the selector and, when it is present, each guarded branch's
    /// `value_constraint`, in branch order.
    Value(Selector),
    /// `event`: the id of the branch whose event occurred first, if any.
    Event(Option<String>),
    /// `performer`: the id of the branch a performer chose, if any.
    Performer(Option<String>),
}

/// The selector of a `value` choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    /// The selector has a value; each guarded branch's `value_constraint`
    /// evaluated with it, in branch order.
    Present(Vec<Classification>),
    /// The selector is absent, or unknown with an absent-driven
    /// classification.
    AbsentDriven,
    /// The selector is unknown otherwise.
    Unknown,
}

/// What a choice decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// The branch with this id is chosen.
    Branch(String),
    /// No branch is chosen; the group ends `cancelled`.
    NoBranch,
    /// The choice waits for a variable it reads to change, an event or a
    /// performer.
    Wait,
}

/// A choice the group's definition cannot take.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChoiceError {
    /// `choice_kind` is outside `CHOICE_KIND`.
    #[error("{0:?} is not a CHOICE_KIND")]
    Kind(String),
    /// The guards are of another kind than the group's `choice_kind`.
    #[error("the guards are not of the group's choice kind")]
    KindMismatch,
    /// The guards' count is not the group's guarded branch count.
    #[error("{given} guard outcomes for {branches} guarded branches")]
    Count {
        /// The outcomes given.
        given: usize,
        /// The guarded branches.
        branches: usize,
    },
    /// No branch of the group has this id.
    #[error("the group has no branch {0:?}")]
    UnknownBranch(String),
    /// `override` is outside its set.
    #[error("{0:?} is not a policy value")]
    Policy(String),
    /// The confirmation rule refuses the group's `confirmation`.
    #[error(transparent)]
    Confirmation(#[from] PolicyRefusal),
}

fn guarded(group: &ChoiceGroup) -> impl Iterator<Item = &ChoiceBranch> {
    group
        .branches
        .iter()
        .filter(|branch| branch.is_default != Some(true))
}

/// Returns the branch `id` of `group`.
///
/// # Errors
///
/// Returns [`ChoiceError::UnknownBranch`] for an id the group does not have.
pub fn branch_of<'a>(group: &'a ChoiceGroup, id: &str) -> Result<&'a ChoiceBranch, ChoiceError> {
    group
        .branches
        .iter()
        .find(|branch| branch.id == id)
        .ok_or_else(|| ChoiceError::UnknownBranch(id.to_owned()))
}

/// The default branch if there is one, otherwise no branch.
fn default(group: &ChoiceGroup) -> Choice {
    group
        .branches
        .iter()
        .find(|branch| branch.is_default == Some(true))
        .map_or(Choice::NoBranch, |branch| Choice::Branch(branch.id.clone()))
}

/// The first guarded branch whose outcome is true, unless an unknown one
/// comes before it; the default when every outcome is false or
/// absent-driven.
fn first_true(group: &ChoiceGroup, outcomes: &[Classification]) -> Result<Choice, ChoiceError> {
    let branches: Vec<_> = guarded(group).collect();
    if outcomes.len() != branches.len() {
        return Err(ChoiceError::Count {
            given: outcomes.len(),
            branches: branches.len(),
        });
    }
    for (branch, outcome) in branches.iter().zip(outcomes) {
        match outcome {
            Classification::True => return Ok(Choice::Branch(branch.id.clone())),
            Classification::Unknown => return Ok(Choice::Wait),
            Classification::False | Classification::AbsentDriven => {}
        }
    }
    Ok(default(group))
}

/// Chooses a branch of `group` from its guards' outcomes.
///
/// # Errors
///
/// Returns a [`ChoiceError`] for a `choice_kind` outside its set, guards of
/// another kind or count, and a branch id the group does not have.
pub fn choose(group: &ChoiceGroup, guards: &Guards) -> Result<Choice, ChoiceError> {
    match (&group.choice_kind, guards) {
        (ChoiceKind::Condition, Guards::Condition(outcomes))
        | (ChoiceKind::Value, Guards::Value(Selector::Present(outcomes))) => {
            first_true(group, outcomes)
        }
        (ChoiceKind::Value, Guards::Value(Selector::AbsentDriven)) => Ok(default(group)),
        (ChoiceKind::Value, Guards::Value(Selector::Unknown))
        | (ChoiceKind::Event, Guards::Event(None))
        | (ChoiceKind::Performer, Guards::Performer(None)) => Ok(Choice::Wait),
        (ChoiceKind::Event, Guards::Event(Some(id)))
        | (ChoiceKind::Performer, Guards::Performer(Some(id))) => {
            Ok(Choice::Branch(branch_of(group, id)?.id.clone()))
        }
        (ChoiceKind::Other(kind), _) => Err(ChoiceError::Kind(kind.clone())),
        _ => Err(ChoiceError::KindMismatch),
    }
}

/// Returns whether the engine's choice of `group`, whose guards or selector
/// read data of `origin`, takes effect at once.
///
/// A performer's choice is that performer's act; every other choice follows
/// the confirmation rule of [`confirmation::effect`].
///
/// # Errors
///
/// Returns [`ChoiceError::Confirmation`] for a `confirmation` outside its
/// set.
pub fn effect(group: &ChoiceGroup, origin: Origin) -> Result<Effect, ChoiceError> {
    let effect = confirmation::effect(
        group
            .confirmation
            .as_ref()
            .unwrap_or(&ConfirmationPolicy::Required),
        origin,
    )?;
    Ok(match group.choice_kind {
        ChoiceKind::Performer => Effect::AtOnce,
        _ => effect,
    })
}

/// A performer's choice of another branch that `override` refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum OverrideRefusal {
    /// The group's `override` is `prohibited`.
    #[error("the group's override is prohibited")]
    Prohibited,
    /// The group's `override` is `with_reason` and no reason is given.
    #[error("the group's override needs a coded reason")]
    NoReason,
    /// The chosen branch's body has started.
    #[error("the chosen branch's body has started")]
    BodyStarted,
    /// The requested branch is the chosen one.
    #[error("the branch is chosen already")]
    SameBranch,
    /// The group's definition cannot take it.
    #[error(transparent)]
    Choice(#[from] ChoiceError),
}

/// Checks a performer's choice of `requested` over the `chosen` branch,
/// whose body has got as far as `body`, and returns the newly chosen
/// branch's id.
///
/// # Errors
///
/// Returns an [`OverrideRefusal`] when `override` forbids it, a
/// `with_reason` override has no reason, the chosen body has started, or a
/// branch id is not the group's.
pub fn override_branch(
    group: &ChoiceGroup,
    chosen: &str,
    requested: &str,
    body: Progress,
    reason: Option<&DvCodedText>,
) -> Result<String, OverrideRefusal> {
    branch_of(group, chosen)?;
    let requested = branch_of(group, requested)?;
    if requested.id == chosen {
        return Err(OverrideRefusal::SameBranch);
    }
    overridable(group, reason)?;
    if body == Progress::Started {
        return Err(OverrideRefusal::BodyStarted);
    }
    Ok(requested.id.clone())
}

/// Checks that `override` lets a performer choose against the rule of
/// `group`, with the coded `reason` given.
///
/// # Errors
///
/// Returns [`OverrideRefusal::Prohibited`] for `prohibited`,
/// [`OverrideRefusal::NoReason`] for `with_reason` with no reason, and
/// [`OverrideRefusal::Choice`] for a policy outside its set.
pub fn overridable(
    group: &ChoiceGroup,
    reason: Option<&DvCodedText>,
) -> Result<(), OverrideRefusal> {
    match group
        .r#override
        .as_ref()
        .unwrap_or(&OverridePolicy::Prohibited)
    {
        OverridePolicy::Prohibited => Err(OverrideRefusal::Prohibited),
        OverridePolicy::WithReason if reason.is_none() => Err(OverrideRefusal::NoReason),
        OverridePolicy::WithReason | OverridePolicy::Allowed => Ok(()),
        OverridePolicy::Other(value) => Err(ChoiceError::Policy(value.clone()).into()),
    }
}

/// Returns the ids of the branches of `group` other than `chosen`, in
/// branch order: every branch when no branch is chosen.
#[must_use]
pub fn unchosen<'a>(group: &'a ChoiceGroup, chosen: Option<&str>) -> Vec<&'a str> {
    group
        .branches
        .iter()
        .map(|branch| branch.id.as_str())
        .filter(|id| Some(*id) != chosen)
        .collect()
}
