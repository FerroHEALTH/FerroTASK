// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The checks of a requirement's members (CDS 3.0.0 draft, master06
//! "Classes", master A "Paths").

use std::collections::BTreeSet;

use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_cds::draft::cds_3_0::data::cardinality_kind::CardinalityKind;
use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_cds::draft::cds_3_0::data::order_direction::OrderDirection;
use openehr_rm::Generation;

use super::{ANCHOR_TIME, Element, Fault, OrderKey, OrderTerm, RequirementError, Window};
use crate::temporal::Duration;

/// Refuses what a watched requirement may not set.
pub(super) fn watched(requirement: &DataRequirement, path: &str) -> Result<(), RequirementError> {
    let set = [
        ("selection", requirement.selection.is_some()),
        ("window", requirement.window.is_some()),
        ("order", requirement.order.is_some()),
        ("reduction", requirement.reduction.is_some()),
    ];
    if let Some((member, _)) = set.iter().find(|(_, is_set)| *is_set) {
        return Err(RequirementError::new(
            format!("{path}/{member}"),
            Fault::NotWatched(member),
        ));
    }
    if requirement.cardinality != CardinalityKind::Many {
        return Err(RequirementError::new(
            format!("{path}/cardinality"),
            Fault::WatchCardinality,
        ));
    }
    Ok(())
}

/// Checks the window's anchor path and offsets, and that it is never empty.
pub(super) fn window(
    requirement: &DataRequirement,
    path: &str,
) -> Result<Option<Window>, RequirementError> {
    let Some(window) = &requirement.window else {
        return Ok(None);
    };
    let at = |member: &str| format!("{path}/window{member}");
    if let Some(anchor) = &window.anchor_path {
        entry_path(anchor, &at("/anchor_path"))?;
    }
    let read = |offset: Option<&Iso8601Duration>, member: &str| {
        offset
            .map(Duration::read)
            .transpose()
            .map_err(|fault| RequirementError::new(at(member), fault))
    };
    let start = read(window.start_offset.as_deref(), "/start_offset")?;
    let end = read(window.end_offset.as_deref(), "/end_offset")?;
    if let (Some(start), Some(end)) = (&start, &end)
        && can_be_empty(start, end)
    {
        return Err(RequirementError::new(at(""), Fault::WindowEmpty));
    }
    Ok(Some(Window {
        anchor_path: window.anchor_path.clone(),
        start,
        end,
    }))
}

/// Checks the currency is a duration that is not negative.
pub(super) fn currency(
    requirement: &DataRequirement,
    path: &str,
) -> Result<Option<Duration>, RequirementError> {
    let Some(currency) = requirement.currency.as_deref() else {
        return Ok(None);
    };
    let at = format!("{path}/currency");
    let read =
        Duration::read(currency).map_err(|fault| RequirementError::new(at.clone(), fault))?;
    if read.is_negative() && !is_zero(&read) {
        return Err(RequirementError::new(at, Fault::CurrencyNegative));
    }
    Ok(Some(read))
}

/// Checks each element's name, path and RM type.
pub(super) fn elements(
    requirement: &DataRequirement,
    rm: Generation,
    path: &str,
) -> Result<Vec<Element>, RequirementError> {
    let mut names = BTreeSet::new();
    requirement
        .elements
        .iter()
        .enumerate()
        .map(|(index, element)| {
            let at = |member: &str| format!("{path}/elements/{index}/{member}");
            if element.name == ANCHOR_TIME || !names.insert(element.name.as_str()) {
                return Err(RequirementError::new(
                    at("name"),
                    Fault::ElementName(element.name.clone()),
                ));
            }
            // TODO(#525): check the path and the RM type against the archetype or OPT.
            entry_path(&element.path, &at("path"))?;
            if !rm_is_a(rm, &element.rm_type, "DATA_VALUE") {
                return Err(RequirementError::new(
                    at("rm_type"),
                    Fault::ElementType(element.rm_type.clone()),
                ));
            }
            Ok(Element {
                name: element.name.clone(),
                path: element.path.clone(),
                rm_type: element.rm_type.clone(),
            })
        })
        .collect()
}

/// Checks each order key against the elements.
pub(super) fn order(
    requirement: &DataRequirement,
    elements: &[Element],
    rm: Generation,
    path: &str,
) -> Result<Vec<OrderKey>, RequirementError> {
    let keys = requirement.order.as_deref().unwrap_or_default();
    keys.iter()
        .enumerate()
        .map(|(index, key)| {
            let at = |member: &str| format!("{path}/order/{index}/{member}");
            let term = if key.element == ANCHOR_TIME {
                OrderTerm::AnchorTime
            } else {
                let position = elements
                    .iter()
                    .position(|element| element.name == key.element)
                    .ok_or_else(|| {
                        RequirementError::new(
                            at("element"),
                            Fault::OrderElement(key.element.clone()),
                        )
                    })?;
                let ordered = elements
                    .get(position)
                    .is_some_and(|element| rm_is_a(rm, &element.rm_type, "DV_ORDERED"));
                if !ordered {
                    return Err(RequirementError::new(
                        at("element"),
                        Fault::OrderType(key.element.clone()),
                    ));
                }
                OrderTerm::Element(position)
            };
            let descending = match &key.direction {
                OrderDirection::Ascending => false,
                OrderDirection::Descending => true,
                OrderDirection::Other(value) => {
                    return Err(RequirementError::new(
                        at("direction"),
                        Fault::Enumeration(value.clone()),
                    ));
                }
            };
            Ok(OrderKey { term, descending })
        })
        .collect()
}

/// Whether `sub` is `sup` or one of its descendants in the RM release `rm`.
fn rm_is_a(rm: Generation, sub: &str, sup: &str) -> bool {
    match rm {
        Generation::V1_1 => openehr_rm::v1_1::model::is_a(sub, sup),
        Generation::V1_2 => openehr_rm::v1_2::model::is_a(sub, sup),
    }
}

/// Checks `path` against the `entry-path` rule of master A, "Paths".
fn entry_path(path: &str, pointer: &str) -> Result<(), RequirementError> {
    let refuse = || RequirementError::new(pointer.to_owned(), Fault::Path(path.to_owned()));
    let rest = path.strip_prefix('/').ok_or_else(refuse)?;
    // NOTE: an archetype-ref predicate may hold `/` free characters only, so `/` splits segments.
    for segment in rest.split('/') {
        let (attribute, predicate) = match segment.split_once('[') {
            Some((attribute, tail)) => {
                (attribute, Some(tail.strip_suffix(']').ok_or_else(refuse)?))
            }
            None => (segment, None),
        };
        let mut chars = attribute.chars();
        let leads = chars.next().is_some_and(|c| c.is_ascii_lowercase());
        if !leads || !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
            return Err(refuse());
        }
        if let Some(predicate) = predicate
            && !(is_node_id(predicate) || is_archetype_ref(predicate))
        {
            return Err(refuse());
        }
    }
    Ok(())
}

/// Whether `text` is a `node-id`: `at` or `id`, digits, and dotted digits.
fn is_node_id(text: &str) -> bool {
    let Some(code) = text.strip_prefix("at").or_else(|| text.strip_prefix("id")) else {
        return false;
    };
    code.split('.')
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

/// Whether `text` is an `archetype-ref`.
fn is_archetype_ref(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Whether a duration is zero in every component.
fn is_zero(duration: &Duration) -> bool {
    duration.months() == 0 && duration.days() == 0 && duration.elapsed().is_zero()
}

/// Whether the window from `start` to `end` can be empty
/// (`TIME_WINDOW.Ordered`).
fn can_be_empty(start: &Duration, end: &Duration) -> bool {
    const HOUR: i128 = 3600;
    let signed = |duration: &Duration| {
        let sign: i128 = if duration.is_negative() { -1 } else { 1 };
        (
            sign * i128::from(duration.months()),
            sign * i128::from(duration.days()),
            sign * duration.elapsed().as_nanos(),
        )
    };
    let (start_months, start_days, start_nanos) = signed(start);
    let (end_months, end_days, end_nanos) = signed(end);
    let months = end_months - start_months;
    let days = end_days - start_days;
    let nanos = end_nanos - start_nanos;
    // NOTE: CDS draft master06 TIME_WINDOW `Ordered`: a month is at least 28 days and at most
    // 31, a day at least 23 hours and at most 25, so the least length bounds every instant.
    let total_days = months * if months > 0 { 28 } else { 31 } + days;
    let day_hours = if total_days > 0 { 23 } else { 25 };
    total_days * day_hours * HOUR * 1_000_000_000 + nanos < 0
}
