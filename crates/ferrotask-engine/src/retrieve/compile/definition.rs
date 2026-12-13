// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The checks of a requirement's paths against its operational templates
//! (CDS 3.0.0 draft, master06 "Candidates, rows and the anchor" and
//! `ELEMENT_BINDING`; master13 `L-DATA-PATH`).
//!
//! A path is walked through every archetype root of the requirement's
//! archetype in the templates it is judged by. A step the template leaves
//! unconstrained continues by the RM attribute's declared type. A step can
//! repeat when its container attribute admits more than one matching node.

use std::collections::BTreeSet;

use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_its::opt14::types::{
    CArchetypeRoot, CAttribute, CObject, CPrimitive, Intervalofinteger, OperationalTemplate,
};
use openehr_rm::Generation;

use super::{Element, Fault, RequirementError};
use crate::retrieve::templates::{Templates, archetype_roots};

/// What a path reaches in one archetype root: the RM types of the one node
/// it ends at, and whether every node constrains its date to a full date.
struct Reach {
    types: BTreeSet<String>,
    full_date: bool,
}

/// What the path checks learned of a requirement.
pub(super) struct Checked {
    /// The events node its rows follow, when it gives one row per event.
    pub(super) events: Option<String>,
    /// Whether every template constrains its anchor to at least a full
    /// date (master06, "The time predicate").
    pub(super) anchor_full_date: bool,
}

/// One node a walk stands on.
#[derive(Clone, Copy)]
enum At<'a> {
    /// A node the template constrains, within the archetype root `root`.
    Constrained {
        rm_type: &'a str,
        attributes: &'a [CAttribute],
        root: &'a CArchetypeRoot,
    },
    /// A node only the RM types: an attribute the template leaves open.
    Open(&'static str),
}

/// A bound path with the JSON pointer that names it.
struct Bound<'p> {
    path: &'p str,
    pointer: String,
}

/// Checks the element and anchor paths against the templates the
/// requirement is judged by, and returns what the time predicate needs.
pub(super) fn check(
    requirement: &DataRequirement,
    rm_class: &str,
    elements: &[Element],
    templates: &Templates,
    rm: Generation,
    path: &str,
) -> Result<Checked, RequirementError> {
    let archetype_id = requirement.archetype_id.as_str();
    let anchor_path = requirement
        .window
        .as_ref()
        .and_then(|window| window.anchor_path.as_deref());
    let judged: Vec<&OperationalTemplate> = match requirement.template_id.as_deref() {
        Some(id) => vec![templates.get(id).ok_or_else(|| {
            RequirementError::new(
                format!("{path}/template_id"),
                Fault::TemplateUnknown(id.to_owned()),
            )
        })?],
        // NOTE: CDS draft master03 `Published_digests`: ITS-REST serves no archetypes, so an
        // archetype is judged in every deployed template that holds it.
        None => templates.iter().collect(),
    };
    let roots: Vec<&CArchetypeRoot> = judged
        .iter()
        .flat_map(|template| archetype_roots(template, archetype_id))
        .collect();
    if roots.is_empty() {
        return Err(RequirementError::new(
            format!("{path}/archetype_id"),
            Fault::ArchetypeUnknown(archetype_id.to_owned()),
        ));
    }
    let mut bound: Vec<Bound<'_>> = elements
        .iter()
        .enumerate()
        .map(|(index, element)| Bound {
            path: element.path(),
            pointer: format!("{path}/elements/{index}/path"),
        })
        .collect();
    if let Some(anchor) = anchor_path {
        bound.push(Bound {
            path: anchor,
            pointer: format!("{path}/window/anchor_path"),
        });
    }
    let events = events(rm_class, &bound)?;
    let skip = if events.is_some() { 2 } else { 0 };
    for (index, element) in elements.iter().enumerate() {
        let pointer = format!("{path}/elements/{index}");
        for root in &roots {
            let reach = reach(root, element.path(), skip, rm, &pointer)?;
            if let Some(constrained) = reach
                .types
                .iter()
                .find(|constrained| !rm_is_a(rm, base(constrained), element.rm_type()))
            {
                return Err(RequirementError::new(
                    format!("{pointer}/rm_type"),
                    Fault::TypeMismatch {
                        rm_type: element.rm_type().to_owned(),
                        constrained: constrained.clone(),
                    },
                ));
            }
        }
    }
    let mut anchor_full_date = true;
    if let Some(anchor) = anchor_path {
        let pointer = format!("{path}/window");
        for root in &roots {
            let reach = reach(root, anchor, skip, rm, &format!("{pointer}/anchor"))?;
            anchor_full_date &= reach.full_date;
            if let Some(constrained) = reach.types.iter().find(|constrained| {
                !rm_is_a(rm, base(constrained), "DV_DATE_TIME")
                    && !rm_is_a(rm, base(constrained), "DV_DATE")
            }) {
                return Err(RequirementError::new(
                    format!("{pointer}/anchor_path"),
                    Fault::AnchorType(constrained.clone()),
                ));
            }
        }
    } else {
        let default = default_anchor(rm_class, events.as_deref());
        anchor_full_date = default.is_some_and(|anchor| {
            roots.iter().all(|root| {
                reach(root, &anchor, usize::MAX, rm, path).is_ok_and(|reach| reach.full_date)
            })
        });
    }
    Ok(Checked {
        events,
        anchor_full_date,
    })
}

/// The path within the entry of the default anchor of master06, "Time
/// window and anchor"; `None` for the composition's `context/start_time`.
fn default_anchor(rm_class: &str, events: Option<&str>) -> Option<String> {
    match (rm_class, events) {
        ("OBSERVATION", Some(events)) => Some(format!("{events}/time")),
        ("OBSERVATION", None) => Some("/data/origin".to_owned()),
        ("ACTION", _) => Some("/time".to_owned()),
        _ => None,
    }
}

/// Whether the node `at` constrains its `value` to a date of at least year,
/// month and day: a `C_DATE` or `C_DATE_TIME` pattern that opens with
/// `YYYY-MM-DD`, in either case.
fn full_date(at: &At<'_>) -> bool {
    let At::Constrained { attributes, .. } = at else {
        return false;
    };
    let Some(value) = attributes
        .iter()
        .find(|attribute| attribute_name(attribute) == "value")
    else {
        return false;
    };
    let children = match value {
        CAttribute::CMultipleAttribute(multiple) => &multiple.children,
        CAttribute::CSingleAttribute(single) => &single.children,
    };
    !children.is_empty()
        && children.iter().all(|child| {
            let CObject::CPrimitiveObject(object) = child else {
                return false;
            };
            let pattern = match object.item.as_deref() {
                Some(CPrimitive::CDate(date)) => date.pattern.as_deref(),
                Some(CPrimitive::CDateTime(date_time)) => date_time.pattern.as_deref(),
                _ => None,
            };
            // NOTE: ADL 1.4 master05, Patterns: a constraint pattern is read without regard to case.
            pattern.is_some_and(|pattern| {
                pattern
                    .get(..10)
                    .is_some_and(|date| date.eq_ignore_ascii_case("YYYY-MM-DD"))
            })
        })
}

/// Returns the RM types the template admits at the one node the
/// composition path `path` reaches from the template's root.
///
/// CDS 3.0.0 draft master09 reads an output's target and a draft entry's
/// dynamic values this way (`OUTPUT_TARGET`, `DYNAMIC_VALUE`), with the
/// `composition-path` rule of master A, "Paths".
///
/// # Errors
///
/// Returns a [`RequirementError`] at `{pointer}/path` naming [`Fault::Path`]
/// or [`Fault::PathUnresolved`].
pub fn composition_types(
    template: &OperationalTemplate,
    path: &str,
    rm: Generation,
    pointer: &str,
) -> Result<BTreeSet<String>, RequirementError> {
    super::check::entry_path(path, &format!("{pointer}/path"))?;
    // NOTE: CDS draft master09 `OUTPUT_TARGET`: a target names the node it writes, and
    // only a requirement's element paths are held to one node within a row.
    reach(&template.definition, path, usize::MAX, rm, pointer).map(|reach| reach.types)
}

/// Returns the events node every bound path of an `OBSERVATION` names, or
/// `None` when no bound path passes through the history's events.
fn events(rm_class: &str, bound: &[Bound<'_>]) -> Result<Option<String>, RequirementError> {
    if rm_class != "OBSERVATION" {
        return Ok(None);
    }
    let prefix = |path: &str| {
        let mut segments = path.split('/').skip(1);
        let data = segments.next()?;
        let events = segments.next()?;
        (attribute(data) == "data" && attribute(events) == "events")
            .then(|| format!("/{data}/{events}"))
    };
    let Some(first) = bound.iter().find_map(|bound| prefix(bound.path)) else {
        return Ok(None);
    };
    let named = first.ends_with(']');
    for bound in bound {
        if !named || prefix(bound.path).as_deref() != Some(first.as_str()) {
            return Err(RequirementError::new(
                bound.pointer.clone(),
                Fault::EventsNodes(bound.path.to_owned()),
            ));
        }
    }
    Ok(Some(first))
}

/// Walks `path` from `root`, not counting a repetition in its first `skip`
/// segments, which lie above the row's root.
fn reach(
    root: &CArchetypeRoot,
    path: &str,
    skip: usize,
    rm: Generation,
    pointer: &str,
) -> Result<Reach, RequirementError> {
    let unresolved = || {
        RequirementError::new(
            format!("{pointer}/path"),
            Fault::PathUnresolved(path.to_owned()),
        )
    };
    let mut standing = vec![At::Constrained {
        rm_type: &root.rm_type_name,
        attributes: &root.attributes,
        root,
    }];
    let mut repeats = false;
    for (index, segment) in path.split('/').skip(1).enumerate() {
        let (name, predicate) = split(segment);
        let mut next = Vec::new();
        let mut step_repeats = false;
        for at in &standing {
            let (reached, repeat) = step(*at, name, predicate, rm).ok_or_else(unresolved)?;
            next.extend(reached);
            step_repeats |= repeat;
        }
        if next.is_empty() {
            return Err(unresolved());
        }
        if index >= skip {
            repeats |= step_repeats;
        }
        standing = next;
    }
    if repeats {
        return Err(RequirementError::new(
            format!("{pointer}/path"),
            Fault::PathRepeats(path.to_owned()),
        ));
    }
    let types = standing
        .iter()
        .map(|at| match at {
            At::Constrained { rm_type, .. } | At::Open(rm_type) => (*rm_type).to_owned(),
        })
        .collect();
    Ok(Reach {
        types,
        full_date: standing.iter().all(full_date),
    })
}

/// Takes one step from `at` along the attribute `name`, to the children the
/// node `predicate` names; `None` when the step cannot be taken.
fn step<'a>(
    at: At<'a>,
    name: &str,
    predicate: Option<&str>,
    rm: Generation,
) -> Option<(Vec<At<'a>>, bool)> {
    let (rm_type, attributes, root) = match at {
        At::Open(rm_type) => return open_step(rm_type, name, predicate, rm),
        At::Constrained {
            rm_type,
            attributes,
            root,
        } => (rm_type, attributes, root),
    };
    let Some(attribute) = attributes
        .iter()
        .find(|attribute| attribute_name(attribute) == name)
    else {
        return open_step(rm_type, name, predicate, rm);
    };
    let (children, cardinality) = match attribute {
        CAttribute::CMultipleAttribute(multiple) => {
            (&multiple.children, Some(&multiple.cardinality.interval))
        }
        CAttribute::CSingleAttribute(single) => (&single.children, None),
    };
    if children.is_empty() {
        return open_step(rm_type, name, predicate, rm);
    }
    let mut reached = Vec::new();
    let mut count: Option<u64> = Some(0);
    for child in children {
        if predicate.is_some_and(|predicate| !names(child, predicate)) {
            continue;
        }
        let (object, occurrences) = node(child, root)?;
        count = count
            .zip(upper(occurrences))
            .map(|(sum, upper)| sum.saturating_add(upper));
        reached.push(object);
    }
    let repeats = cardinality.is_some_and(|cardinality| {
        let total = match (count, upper(cardinality)) {
            (Some(sum), Some(limit)) => Some(sum.min(limit)),
            (None, limit) => limit,
            (sum, None) => sum,
        };
        total.is_none_or(|total| total > 1)
    });
    Some((reached, repeats))
}

/// Takes a step the template leaves open, by the RM attribute's declared
/// type; a node predicate there names nothing the template defines.
fn open_step<'a>(
    rm_type: &str,
    name: &str,
    predicate: Option<&str>,
    rm: Generation,
) -> Option<(Vec<At<'a>>, bool)> {
    if predicate.is_some() {
        return None;
    }
    let (declared, container, upper) = rm_attribute(rm, base(rm_type), name)?;
    Some((
        vec![At::Open(declared)],
        container && upper.is_none_or(|upper| upper > 1),
    ))
}

/// The node `child` stands for and its occurrences, following an internal
/// reference within `root`; `None` for an unfilled slot.
fn node<'a>(
    child: &'a CObject,
    root: &'a CArchetypeRoot,
) -> Option<(At<'a>, &'a Intervalofinteger)> {
    let leaf = |rm_type: &'a str, occurrences| {
        Some((
            At::Constrained {
                rm_type,
                attributes: &[],
                root,
            },
            occurrences,
        ))
    };
    match child {
        CObject::CComplexObject(object) => Some((
            At::Constrained {
                rm_type: &object.rm_type_name,
                attributes: &object.attributes,
                root,
            },
            &object.occurrences,
        )),
        CObject::TComplexObject(object) => Some((
            At::Constrained {
                rm_type: &object.rm_type_name,
                attributes: &object.attributes,
                root,
            },
            &object.occurrences,
        )),
        CObject::CArchetypeRoot(nested) => Some((
            At::Constrained {
                rm_type: &nested.rm_type_name,
                attributes: &nested.attributes,
                root: nested,
            },
            &nested.occurrences,
        )),
        CObject::ArchetypeInternalRef(reference) => {
            let target = target(root, &reference.target_path)?;
            Some((target, &reference.occurrences))
        }
        CObject::ArchetypeSlot(_) => None,
        CObject::ConstraintRef(object) => leaf(&object.rm_type_name, &object.occurrences),
        CObject::CCodePhrase(object) => leaf(&object.rm_type_name, &object.occurrences),
        CObject::CCodeReference(object) => leaf(&object.rm_type_name, &object.occurrences),
        CObject::CDefinedObject(object) => leaf(&object.rm_type_name, &object.occurrences),
        CObject::CDvOrdinal(object) => leaf(&object.rm_type_name, &object.occurrences),
        CObject::CDvQuantity(object) => leaf(&object.rm_type_name, &object.occurrences),
        CObject::CDvState(object) => leaf(&object.rm_type_name, &object.occurrences),
        CObject::CPrimitiveObject(object) => leaf(&object.rm_type_name, &object.occurrences),
    }
}

/// The node an internal reference's `target_path` names within `root`.
fn target<'a>(root: &'a CArchetypeRoot, target_path: &str) -> Option<At<'a>> {
    let mut at = At::Constrained {
        rm_type: &root.rm_type_name,
        attributes: &root.attributes,
        root,
    };
    for segment in target_path.split('/').skip(1) {
        let (name, predicate) = split(segment);
        let At::Constrained { attributes, .. } = at else {
            return None;
        };
        let attribute = attributes
            .iter()
            .find(|attribute| attribute_name(attribute) == name)?;
        let children = match attribute {
            CAttribute::CMultipleAttribute(multiple) => &multiple.children,
            CAttribute::CSingleAttribute(single) => &single.children,
        };
        let child = children
            .iter()
            .find(|child| predicate.is_none_or(|predicate| names(child, predicate)))?;
        at = node(child, root)?.0;
    }
    Some(at)
}

/// Whether `child` is the node `predicate` names: its node id, or the
/// archetype id of a nested archetype root.
fn names(child: &CObject, predicate: &str) -> bool {
    match child {
        CObject::CArchetypeRoot(root) => root.archetype_id.value == predicate,
        CObject::CComplexObject(object) => object.node_id == predicate,
        CObject::TComplexObject(object) => object.node_id == predicate,
        CObject::ArchetypeInternalRef(object) => object.node_id == predicate,
        CObject::ArchetypeSlot(object) => object.node_id == predicate,
        CObject::ConstraintRef(object) => object.node_id == predicate,
        CObject::CCodePhrase(object) => object.node_id == predicate,
        CObject::CCodeReference(object) => object.node_id == predicate,
        CObject::CDefinedObject(object) => object.node_id == predicate,
        CObject::CDvOrdinal(object) => object.node_id == predicate,
        CObject::CDvQuantity(object) => object.node_id == predicate,
        CObject::CDvState(object) => object.node_id == predicate,
        CObject::CPrimitiveObject(object) => object.node_id == predicate,
    }
}

/// The upper bound of `interval`, `None` when unbounded.
fn upper(interval: &Intervalofinteger) -> Option<u64> {
    if interval.upper_unbounded {
        return None;
    }
    interval
        .upper
        .map(|upper| u64::from(upper.max(0).unsigned_abs()))
}

/// The RM attribute name of `attribute`.
fn attribute_name(attribute: &CAttribute) -> &str {
    match attribute {
        CAttribute::CMultipleAttribute(multiple) => &multiple.rm_attribute_name,
        CAttribute::CSingleAttribute(single) => &single.rm_attribute_name,
    }
}

/// Splits a path segment into its attribute name and node predicate.
fn split(segment: &str) -> (&str, Option<&str>) {
    match segment.split_once('[') {
        Some((name, rest)) => (name, rest.strip_suffix(']')),
        None => (segment, None),
    }
}

/// The attribute name of a path segment.
fn attribute(segment: &str) -> &str {
    split(segment).0
}

/// The class name of an RM type, without its generic arguments.
fn base(rm_type: &str) -> &str {
    rm_type.split_once('<').map_or(rm_type, |(class, _)| class)
}

/// Whether `sub` is `sup` or one of its descendants in the RM release `rm`.
pub(super) fn rm_is_a(rm: Generation, sub: &str, sup: &str) -> bool {
    match rm {
        Generation::V1_1 => openehr_rm::v1_1::model::is_a(sub, sup),
        Generation::V1_2 => openehr_rm::v1_2::model::is_a(sub, sup),
    }
}

/// The declared type of the RM attribute `name` of `class`, whether it is a
/// container, and the container's upper bound when the RM bounds it.
fn rm_attribute(
    rm: Generation,
    class: &str,
    name: &str,
) -> Option<(&'static str, bool, Option<u32>)> {
    match rm {
        Generation::V1_1 => openehr_rm::v1_1::model::attribute(class, name).map(|attribute| {
            (
                attribute.declared_type,
                attribute.container != openehr_rm::v1_1::model::Container::None,
                attribute
                    .cardinality
                    .as_ref()
                    .and_then(|cardinality| cardinality.upper),
            )
        }),
        Generation::V1_2 => openehr_rm::v1_2::model::attribute(class, name).map(|attribute| {
            (
                attribute.declared_type,
                attribute.container != openehr_rm::v1_2::model::Container::None,
                attribute
                    .cardinality
                    .as_ref()
                    .and_then(|cardinality| cardinality.upper),
            )
        }),
    }
}
