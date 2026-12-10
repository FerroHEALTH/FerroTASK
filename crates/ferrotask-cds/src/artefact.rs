// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The templates and archetypes a module's paths resolve in.
//!
//! An entry or composition path (CDS 3.0.0 draft, masterA, Paths) resolves
//! in them for master06, Data requirements and the retrieve, and master09,
//! `OUTPUT_TARGET` and `DYNAMIC_VALUE`.
//!
//! The caller fetches each operational template from the CDR's definition
//! endpoint (ITS-REST Release-1.1.0, Definition API) before a load and hands
//! the bytes in, so the loader does no I/O and digests the bytes the CDR
//! served (master12, Digests and signatures).

use std::collections::BTreeMap;

use openehr_its::opt14::types::{
    CArchetypeRoot, CAttribute, CObject, Intervalofinteger, OperationalTemplate,
};

/// An operational template as the CDR served it.
#[derive(Debug, Clone)]
pub struct TemplateArtefact {
    bytes: Vec<u8>,
    template: OperationalTemplate,
}

/// Bytes that hold no OPT 1.4 document.
#[derive(Debug, thiserror::Error)]
#[error("the template is no OPT 1.4 document")]
pub struct TemplateError {
    #[source]
    source: Box<dyn std::error::Error + Send + Sync>,
}

impl TemplateArtefact {
    /// Reads the bytes the CDR's definition endpoint returned for a template.
    ///
    /// # Errors
    ///
    /// Returns [`TemplateError`] when the bytes are not UTF-8 or hold no OPT
    /// 1.4 document.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, TemplateError> {
        let text = std::str::from_utf8(&bytes).map_err(|source| TemplateError {
            source: Box::new(source),
        })?;
        let template = openehr_its::opt14::from_xml(text).map_err(|source| TemplateError {
            source: Box::new(source),
        })?;
        Ok(Self { bytes, template })
    }

    /// Returns the bytes as served, which a template pin's digest covers.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns the template.
    #[must_use]
    pub fn template(&self) -> &OperationalTemplate {
        &self.template
    }
}

/// Where the loader finds the templates and archetypes a module names.
pub trait ArtefactSource {
    /// Returns the operational template the CDR serves under `template_id`.
    fn template(&self, template_id: &str) -> Option<&TemplateArtefact>;

    /// Returns the definition of the archetype `archetype_id`, as an
    /// archetype root a template holds.
    fn archetype(&self, archetype_id: &str) -> Option<&CArchetypeRoot>;
}

/// The templates fetched for one load, by template id.
///
/// ITS-REST Release-1.1.0 serves operational templates and no archetypes,
/// so an archetype resolves in the root of it that one of these templates
/// holds.
#[derive(Debug, Clone, Default)]
pub struct Artefacts {
    templates: BTreeMap<String, TemplateArtefact>,
}

impl Artefacts {
    /// Returns a source with no template.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a template under the id the CDR names it by.
    #[must_use]
    pub fn with_template(
        mut self,
        template_id: impl Into<String>,
        template: TemplateArtefact,
    ) -> Self {
        self.templates.insert(template_id.into(), template);
        self
    }
}

impl ArtefactSource for Artefacts {
    fn template(&self, template_id: &str) -> Option<&TemplateArtefact> {
        self.templates.get(template_id)
    }

    fn archetype(&self, archetype_id: &str) -> Option<&CArchetypeRoot> {
        self.templates
            .values()
            .find_map(|template| find_root(&template.template.definition, archetype_id))
    }
}

/// Returns the archetype root of `archetype_id` at or below `root`.
#[must_use]
pub fn find_root<'a>(root: &'a CArchetypeRoot, archetype_id: &str) -> Option<&'a CArchetypeRoot> {
    if root.archetype_id.value == archetype_id {
        return Some(root);
    }
    find_in(&root.attributes, archetype_id)
}

fn find_in<'a>(attributes: &'a [CAttribute], archetype_id: &str) -> Option<&'a CArchetypeRoot> {
    attributes
        .iter()
        .flat_map(|attribute| children(attribute).iter())
        .find_map(|child| match child {
            CObject::CArchetypeRoot(root) => find_root(root, archetype_id),
            CObject::CComplexObject(object) => find_in(&object.attributes, archetype_id),
            CObject::TComplexObject(object) => find_in(&object.attributes, archetype_id),
            _ => None,
        })
}

/// One step of a path: the RM attribute and the node predicate, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The attribute name.
    pub attribute: String,
    /// The node id or archetype id of the predicate.
    pub predicate: Option<String>,
}

/// Splits a path by the `entry-path` / `composition-path` rule, or returns
/// `None` when it does not match.
#[must_use]
pub fn steps(path: &str) -> Option<Vec<Step>> {
    let rest = path.strip_prefix('/')?;
    rest.split('/')
        .map(|segment| {
            let (attribute, predicate) = match segment.split_once('[') {
                Some((attribute, tail)) => (attribute, Some(tail.strip_suffix(']')?)),
                None => (segment, None),
            };
            let attribute_ok = attribute
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase())
                && attribute
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            let predicate_ok = predicate.is_none_or(is_predicate);
            (attribute_ok && predicate_ok).then(|| Step {
                attribute: attribute.to_owned(),
                predicate: predicate.map(str::to_owned),
            })
        })
        .collect()
}

/// `node-predicate = node-id / archetype-ref`.
fn is_predicate(text: &str) -> bool {
    let node_id = ["at", "id"].iter().any(|prefix| {
        text.strip_prefix(prefix).is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
    });
    let archetype_ref = !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    node_id || archetype_ref
}

/// What a path resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The RM types the template or archetype admits at the path's node,
    /// the data value types of an `ELEMENT`'s `value` when the path ends at
    /// the element.
    pub rm_types: Vec<String>,
    /// Whether the path can match more than one node within one row.
    pub repeats: bool,
    /// The predicate of the history's `events` step, for an observation.
    pub events: Option<String>,
}

/// Why a path does not resolve.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathFault {
    /// The path does not match the path grammar.
    #[error("the path does not match the path grammar")]
    Grammar,
    /// The step at this index names no constrained node.
    #[error("step {0} of the path names no constrained node")]
    NoNode(usize),
}

/// Resolves `path` from `root` by RM attribute and node predicate.
///
/// A node whose occurrences, or a step that matches several children, admit more
/// than one node within a row marks the path as repeating; the `events` of
/// an observation's history are the rows themselves and never repeat it
/// (master06, Data requirements and the retrieve).
///
/// # Errors
///
/// Returns [`PathFault`] when the path does not match the grammar or a step
/// names no constrained node.
pub fn resolve(root: &CArchetypeRoot, path: &str) -> Result<Resolved, PathFault> {
    let steps = steps(path).ok_or(PathFault::Grammar)?;
    let mut nodes: Vec<&CObject> = Vec::new();
    let mut attributes: Vec<&[CAttribute]> = vec![&root.attributes];
    let mut repeats = false;
    let mut events = None;
    for (index, step) in steps.iter().enumerate() {
        let mut next = Vec::new();
        for list in &attributes {
            if let Some(attribute) = list.iter().find(|a| attribute_name(a) == step.attribute) {
                next.extend(
                    children(attribute).iter().filter(|child| {
                        step.predicate.as_deref().is_none_or(|p| matches(child, p))
                    }),
                );
            }
        }
        if next.is_empty() {
            return Err(PathFault::NoNode(index));
        }
        if step.attribute == "events" {
            events.clone_from(&step.predicate);
        } else if next.len() > 1
            || next
                .iter()
                .any(|node| occurrences(node).is_some_and(admits_many))
        {
            repeats = true;
        }
        attributes = next.iter().map(|node| node_attributes(node)).collect();
        nodes.clone_from(&next);
    }
    let mut rm_types = Vec::new();
    for node in nodes {
        if rm_type_name(node) == "ELEMENT" {
            if let Some(value) = node_attributes(node)
                .iter()
                .find(|a| attribute_name(a) == "value")
            {
                rm_types.extend(children(value).iter().map(|v| rm_type_name(v).to_owned()));
            }
        } else {
            rm_types.push(rm_type_name(node).to_owned());
        }
    }
    rm_types.sort();
    rm_types.dedup();
    Ok(Resolved {
        rm_types,
        repeats,
        events,
    })
}

/// Whether occurrences admit more than one node.
fn admits_many(occurrences: &Intervalofinteger) -> bool {
    occurrences.upper_unbounded || occurrences.upper.is_some_and(|upper| upper > 1)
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

fn node_attributes(object: &CObject) -> &[CAttribute] {
    match object {
        CObject::CArchetypeRoot(root) => &root.attributes,
        CObject::CComplexObject(object) => &object.attributes,
        CObject::TComplexObject(object) => &object.attributes,
        _ => &[],
    }
}

fn occurrences(object: &CObject) -> Option<&Intervalofinteger> {
    match object {
        CObject::CArchetypeRoot(o) => Some(&o.occurrences),
        CObject::CComplexObject(o) => Some(&o.occurrences),
        CObject::TComplexObject(o) => Some(&o.occurrences),
        _ => None,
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

/// Whether `object` is the node a predicate names: its node id, or for an
/// archetype root its archetype id.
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

#[cfg(test)]
mod tests {
    use super::{Step, steps};

    #[test]
    fn paths_split_by_the_grammar() {
        assert_eq!(
            steps("/data[at0001]/items[openEHR-EHR-CLUSTER.x.v1]/value"),
            Some(vec![
                Step {
                    attribute: "data".into(),
                    predicate: Some("at0001".into())
                },
                Step {
                    attribute: "items".into(),
                    predicate: Some("openEHR-EHR-CLUSTER.x.v1".into())
                },
                Step {
                    attribute: "value".into(),
                    predicate: None
                },
            ])
        );
        for bad in [
            "data[at0001]",
            "/data[at0001",
            "/data//items",
            "/Data",
            "/data[at 1]",
        ] {
            assert!(steps(bad).is_none(), "{bad} should not split");
        }
    }
}
