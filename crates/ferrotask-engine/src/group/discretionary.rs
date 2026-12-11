// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Discretionary items (PROC 2.0.0 draft, `DISCRETIONARY_ITEM`).
//!
//! [`admit`] checks a performer's `add_discretionary_item` against the
//! offer's applicability, authorised roles and count, and [`added`] writes
//! the `STRUCTURE_EVENT` of kind `discretionary_added` that records the
//! addition with its actor. An added item joins the group execution after
//! its existing members.

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::discretionary_item::DiscretionaryItem;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::structure_event::StructureEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::group::Classification;
use crate::lifecycle::Enclosing;

/// The performer who asks to add an item.
#[derive(Debug, Clone, Copy)]
pub struct Requester<'a> {
    /// The roles the performer holds.
    pub roles: &'a [DvCodedText],
    /// Whether the performer is the group's performer.
    pub performs_group: Performs,
}

/// Whether a performer is the group's performer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Performs {
    /// The performer is the group's performer.
    Group,
    /// The performer is someone else.
    Other,
}

/// An addition the offer refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AdditionRefusal {
    /// The group execution has ended.
    #[error("the group execution has ended")]
    GroupEnded,
    /// The offer's `applicability` is not true.
    #[error("the item is not offered: its applicability is not true")]
    NotApplicable,
    /// The offer has an `applicability` and no outcome of it was given.
    #[error("the item's applicability was not evaluated")]
    NotEvaluated,
    /// The performer holds none of `authorised_roles`, or, with none
    /// listed, is not the group's performer.
    #[error("the performer may not add the item")]
    NotAuthorised,
    /// The item was added `max_additions` times to this group execution.
    #[error("the item was added {0} times already")]
    LimitReached(u32),
    /// `max_additions` is below one (`Inv_max_additions`).
    #[error("the item's max_additions is below one")]
    BadLimit,
}

/// Checks an addition of `offer` to a group execution that is `group`,
/// with the outcome of its `applicability` if it has one, by `requester`,
/// after `added` earlier additions of it.
///
/// # Errors
///
/// Returns the first [`AdditionRefusal`] that holds: an ended group, an
/// applicability that was not evaluated or is not true, a performer outside
/// the authorised roles, or the count reached.
pub fn admit(
    offer: &DiscretionaryItem,
    group: Enclosing,
    applicability: Option<Classification>,
    requester: &Requester<'_>,
    added: u32,
) -> Result<(), AdditionRefusal> {
    if group == Enclosing::Ended {
        return Err(AdditionRefusal::GroupEnded);
    }
    if offer.applicability.is_some() {
        match applicability {
            None => return Err(AdditionRefusal::NotEvaluated),
            Some(Classification::True) => {}
            Some(_) => return Err(AdditionRefusal::NotApplicable),
        }
    }
    let authorised = match &offer.authorised_roles {
        None => requester.performs_group == Performs::Group,
        Some(roles) => roles.iter().any(|role| {
            requester
                .roles
                .iter()
                .any(|held| held.defining_code == role.defining_code)
        }),
    };
    if !authorised {
        return Err(AdditionRefusal::NotAuthorised);
    }
    let limit = match offer.max_additions {
        None => 1,
        Some(limit) => u32::try_from(limit)
            .ok()
            .filter(|limit| *limit >= 1)
            .ok_or(AdditionRefusal::BadLimit)?,
    };
    if added >= limit {
        return Err(AdditionRefusal::LimitReached(added));
    }
    Ok(())
}

/// Returns the `id` of a plan item.
#[must_use]
pub fn item_id(item: &PlanItem) -> &str {
    match item {
        PlanItem::ChoiceGroup(item) => &item.id,
        PlanItem::DecisionTask(item) => &item.id,
        PlanItem::ExternalRequestTask(item) => &item.id,
        PlanItem::HandOffTask(item) => &item.id,
        PlanItem::PerformableTask(item) => &item.id,
        PlanItem::SubPlanTask(item) => &item.id,
        PlanItem::SystemRequestTask(item) => &item.id,
        PlanItem::TaskGroup(item) => &item.id,
    }
}

/// Returns the `STRUCTURE_EVENT` that records the addition of `offer` to
/// `group_execution` by `actor`, at history position `sequence` and `time`.
#[must_use]
pub fn added(
    offer: &DiscretionaryItem,
    group_execution: HierObjectId,
    actor: PartyProxy,
    sequence: i64,
    time: Iso8601DateTime,
) -> StructureEvent {
    StructureEvent {
        sequence,
        time,
        source: EventSource::Performer,
        actor: Some(Box::new(actor)),
        reason: None,
        comment: None,
        kind: StructureEventKind::DiscretionaryAdded,
        item_execution: Some(group_execution),
        item_id: Some(item_id(&offer.item).to_owned()),
        record: None,
        code: None,
        instant: None,
    }
}
