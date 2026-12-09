// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Resolving a binding path against an OPT 1.4 (`docs/architecture.md`
//! section 6.8): the archetype root the binding's `model_id` names, then
//! each step of the path by RM attribute and node id, down to the data value
//! types the template admits there.

use openehr_its::opt14::types::{CArchetypeRoot, CAttribute, CObject, OperationalTemplate};

use crate::gdl2::types::RmType;

/// Why a path does not resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PathFault {
    /// The step at this index names no constrained node.
    NoNode(usize),
    /// The path is not an absolute archetype path.
    Malformed,
    /// The path ends at a node whose data value types the template does not
    /// constrain, or constrains to no type an expression reads.
    NoValueType,
}

/// Returns the archetype root of `archetype_id` inside `template`, the
/// template's own root included.
pub(crate) fn find_root<'a>(
    template: &'a OperationalTemplate,
    archetype_id: &str,
) -> Option<&'a CArchetypeRoot> {
    fn within<'a>(root: &'a CArchetypeRoot, id: &str) -> Option<&'a CArchetypeRoot> {
        if root.archetype_id.value == id {
            return Some(root);
        }
        attributes_find(&root.attributes, id)
    }
    fn attributes_find<'a>(attributes: &'a [CAttribute], id: &str) -> Option<&'a CArchetypeRoot> {
        attributes
            .iter()
            .flat_map(|attribute| children(attribute).iter())
            .find_map(|child| match child {
                CObject::CArchetypeRoot(root) => within(root, id),
                CObject::CComplexObject(object) => attributes_find(&object.attributes, id),
                CObject::TComplexObject(object) => attributes_find(&object.attributes, id),
                _ => None,
            })
    }
    within(&template.definition, archetype_id)
}

/// Resolves `path` from `root` to the data value types its node admits.
pub(crate) fn resolve(root: &CArchetypeRoot, path: &str) -> Result<Vec<RmType>, PathFault> {
    let steps = steps(path)?;
    let mut nodes: Vec<Node<'_>> = vec![Node::Object(&root.attributes, &root.rm_type_name)];
    for (index, (attribute, predicate)) in steps.iter().enumerate() {
        let mut next = Vec::new();
        for node in &nodes {
            let Node::Object(attributes, _) = node else {
                continue;
            };
            let Some(found) = attributes
                .iter()
                .find(|candidate| attribute_name(candidate) == *attribute)
            else {
                continue;
            };
            next.extend(
                children(found)
                    .iter()
                    .filter(|child| predicate.is_none_or(|p| matches(child, p)))
                    .map(node_of),
            );
        }
        if next.is_empty() {
            return Err(PathFault::NoNode(index));
        }
        nodes = next;
    }
    let mut types = Vec::new();
    for node in nodes {
        match node {
            Node::Object(attributes, "ELEMENT") => {
                let values = attributes
                    .iter()
                    .find(|attribute| attribute_name(attribute) == "value")
                    .map(children)
                    .unwrap_or_default();
                types.extend(
                    values
                        .iter()
                        .filter_map(|value| RmType::from_rm_name(rm_type_name(value))),
                );
            }
            Node::Object(_, rm_type) | Node::Leaf(rm_type) => {
                types.extend(RmType::from_rm_name(rm_type));
            }
        }
    }
    types.sort();
    types.dedup();
    if types.is_empty() {
        return Err(PathFault::NoValueType);
    }
    Ok(types)
}

/// A node a path step reached.
enum Node<'a> {
    /// An object with attributes, and its RM type.
    Object(&'a [CAttribute], &'a str),
    /// An object with no attributes, by its RM type.
    Leaf(&'a str),
}

fn node_of(object: &CObject) -> Node<'_> {
    match object {
        CObject::CArchetypeRoot(root) => Node::Object(&root.attributes, &root.rm_type_name),
        CObject::CComplexObject(object) => Node::Object(&object.attributes, &object.rm_type_name),
        CObject::TComplexObject(object) => Node::Object(&object.attributes, &object.rm_type_name),
        other => Node::Leaf(rm_type_name(other)),
    }
}

fn children(attribute: &CAttribute) -> &[CObject] {
    match attribute {
        CAttribute::CMultipleAttribute(multiple) => &multiple.children,
        CAttribute::CSingleAttribute(single) => &single.children,
    }
}

fn attribute_name(attribute: &CAttribute) -> &str {
    match attribute {
        CAttribute::CMultipleAttribute(multiple) => &multiple.rm_attribute_name,
        CAttribute::CSingleAttribute(single) => &single.rm_attribute_name,
    }
}

fn rm_type_name(object: &CObject) -> &str {
    match object {
        CObject::ArchetypeInternalRef(o) => &o.rm_type_name,
        CObject::ArchetypeSlot(o) => &o.rm_type_name,
        CObject::ConstraintRef(o) => &o.rm_type_name,
        CObject::CArchetypeRoot(o) => &o.rm_type_name,
        CObject::CCodePhrase(o) => &o.rm_type_name,
        CObject::CCodeReference(o) => &o.rm_type_name,
        CObject::CComplexObject(o) => &o.rm_type_name,
        CObject::CDefinedObject(o) => &o.rm_type_name,
        CObject::CDvOrdinal(o) => &o.rm_type_name,
        CObject::CDvQuantity(o) => &o.rm_type_name,
        CObject::CDvState(o) => &o.rm_type_name,
        CObject::CPrimitiveObject(o) => &o.rm_type_name,
        CObject::TComplexObject(o) => &o.rm_type_name,
    }
}

/// Returns whether `object` is the node a step's predicate names: its node
/// id, or for an archetype root its archetype id.
fn matches(object: &CObject, predicate: &str) -> bool {
    match object {
        CObject::CArchetypeRoot(root) => {
            root.archetype_id.value == predicate || root.node_id == predicate
        }
        CObject::CComplexObject(o) => o.node_id == predicate,
        CObject::TComplexObject(o) => o.node_id == predicate,
        CObject::ArchetypeSlot(o) => o.node_id == predicate,
        CObject::ArchetypeInternalRef(o) => o.node_id == predicate,
        _ => false,
    }
}

/// Splits an absolute archetype path into its steps: the RM attribute and
/// the node predicate, if any.
fn steps(path: &str) -> Result<Vec<(&str, Option<&str>)>, PathFault> {
    let rest = path.strip_prefix('/').ok_or(PathFault::Malformed)?;
    let mut steps = Vec::new();
    for step in rest.split('/') {
        let (attribute, predicate) = match step.split_once('[') {
            Some((attribute, tail)) => {
                let inner = tail.strip_suffix(']').ok_or(PathFault::Malformed)?;
                let node = inner.split(',').next().unwrap_or_default().trim();
                (attribute, Some(node))
            }
            None => (step, None),
        };
        if attribute.is_empty() || predicate.is_some_and(str::is_empty) {
            return Err(PathFault::Malformed);
        }
        steps.push((attribute, predicate));
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::{PathFault, steps};

    #[test]
    fn a_path_splits_into_attributes_and_node_ids() {
        assert_eq!(
            Ok(vec![
                ("data", Some("at0001")),
                (
                    "items",
                    Some("openEHR-EHR-CLUSTER.laboratory_test_analyte.v1")
                ),
                ("value", None),
            ]),
            steps("/data[at0001]/items[openEHR-EHR-CLUSTER.laboratory_test_analyte.v1]/value")
        );
    }

    #[test]
    fn a_relative_or_unclosed_path_is_malformed() {
        assert_eq!(Err(PathFault::Malformed), steps("data[at0001]"));
        assert_eq!(Err(PathFault::Malformed), steps("/data[at0001"));
        assert_eq!(Err(PathFault::Malformed), steps("/data//items"));
    }
}
