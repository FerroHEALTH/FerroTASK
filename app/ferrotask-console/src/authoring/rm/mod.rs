// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The members of the authoring forms that hold openEHR RM objects, drawn
//! as FerroUI's shaped tree form members.
//!
//! A draft attribute typed by an RM or BASE class the drafts do not define
//! (a `LOCATABLE`'s `name` and `feeder_audit`, a `PARTY_REF`, an
//! `ENTRY_ACTION`'s prototype entries, a test case's compositions) holds
//! an RM object. Its shape is built from the RM 1.2.0 class model of
//! `openehr-rm` (`openehr_rm::v1_2::model`, generated from the BASE and RM
//! BMM the drafts pin): each alternative is a concrete descendant of the
//! attribute's type, told apart by its `_type`, with a field for each
//! attribute of a primitive type and a child member for each attribute of
//! a class.
//!
//! The RM is recursive and a shape is a finite tree, so a shape is
//! expanded along the value it draws, which [`Seen`] records: a node the
//! value holds is described with every attribute of its class
//! ([`Seen::described`]), and a node a reader may add is described with its
//! fields and its mandatory members alone, until it is posted. Every press
//! of a form posts it whole and draws it again, so an added node is
//! described whole on the next drawing. No specification governs the
//! expansion: our own design.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::view::tree_form::Kind;
use ferrohealth_ui::view::tree_form::posted::{PostedChild, PostedNode};
use ferrohealth_ui::view::tree_form::shape::{ChildShape, FieldShape, Leaf, Shape};
use openehr_rm::v1_2::model::{self, Container, EnumValue, RmAttribute};
use serde_json::Value;

use crate::locale::messages::Msg;
use crate::locale::tr;

/// The member every RM object names its class in.
const TYPE: &str = "_type";

/// The RM member of a form's section: the RM type its objects take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RmSpec {
    /// The attribute's declared RM or BASE type.
    pub class: &'static str,
    /// Whether the `value` of a text it holds directly is prose, drawn in
    /// a text area.
    pub prose: bool,
}

/// The kinds a member's value holds, each with the members of its objects:
/// the guide a shape is expanded along.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// Each class held, with what its objects hold under each member.
    kinds: BTreeMap<String, BTreeMap<String, Seen>>,
}

impl Seen {
    /// What the stored JSON `value` of a member holds.
    #[must_use]
    pub fn of_json(value: Option<&Value>) -> Self {
        let mut seen = Self::default();
        seen.add_json(value);
        seen
    }

    /// What the posted `child` of a member holds.
    #[must_use]
    pub fn of_posted(child: Option<&PostedChild>) -> Self {
        let mut seen = Self::default();
        match child {
            Some(PostedChild::One(node)) => seen.add_posted(node),
            Some(PostedChild::List(items)) => items.iter().for_each(|item| seen.add_posted(item)),
            None => {}
        }
        seen
    }

    /// Records the objects of `value`.
    fn add_json(&mut self, value: Option<&Value>) {
        match value {
            Some(Value::Array(items)) => items.iter().for_each(|item| self.add_json(Some(item))),
            Some(Value::Object(members)) => {
                // NOTE: no specification governs this: our own design; an object with no `_type` is described by no kind, so FerroUI refuses it at its place.
                let Some(class) = members.get(TYPE).and_then(Value::as_str) else {
                    return;
                };
                let held = self.kinds.entry(class.to_owned()).or_default();
                for (key, member) in members {
                    if matches!(member, Value::Object(_) | Value::Array(_)) {
                        held.entry(key.clone()).or_default().add_json(Some(member));
                    }
                }
            }
            _ => {}
        }
    }

    /// Records the posted node `node`.
    fn add_posted(&mut self, node: &PostedNode) {
        let held = self.kinds.entry(node.kind.as_str().to_owned()).or_default();
        for (key, child) in &node.children {
            let into = held.entry(key.clone()).or_default();
            match child {
                PostedChild::One(one) => into.add_posted(one),
                PostedChild::List(items) => items.iter().for_each(|item| into.add_posted(item)),
            }
        }
    }

    /// The members the objects of `class` hold, when the value holds one:
    /// a class described whole.
    #[must_use]
    pub fn described(&self, class: &str) -> Option<&BTreeMap<String, Seen>> {
        self.kinds.get(class)
    }
}

/// The shaped member `key` of `rm`, labelled `label` and saying `empty`
/// while it holds nothing, a list holding at least `min` when `list`,
/// expanded along `seen`.
#[must_use]
pub fn member(
    locale: &Locale,
    (key, label, empty): (&str, Msg, Msg),
    rm: RmSpec,
    (list, min): (bool, usize),
    seen: &Seen,
) -> ChildShape {
    let alternatives = alternatives(locale, rm.class, seen, rm.prose, &mut Vec::new());
    let (label, empty) = (tr(locale, label), tr(locale, empty));
    if list {
        ChildShape::many(key, label, empty, alternatives, (min, None))
    } else if min > 0 {
        ChildShape::one(key, label, empty, alternatives).required()
    } else {
        ChildShape::one(key, label, empty, alternatives)
    }
}

/// The shape of the class `class` described whole, every child member's
/// alternatives described as a node a reader may add; `None` for a
/// class the model does not hold.
#[must_use]
pub fn class_shape(locale: &Locale, class: &str) -> Option<Shape> {
    let class = model::class(class)?.name;
    Some(described(locale, class, &BTreeMap::new(), false))
}

/// The concrete classes an attribute of type `class` holds: `class` first
/// when it is concrete, which a new node takes, then the others in the
/// model's order.
#[must_use]
pub fn concrete(class: &str) -> Vec<&'static str> {
    let all = model::descendants(class);
    all.iter()
        .filter(|each| **each == class)
        .chain(all.iter().filter(|each| **each != class))
        .copied()
        .collect()
}

/// The alternatives of a member of type `class`: each concrete class
/// described whole when `seen` holds it, else as a node a reader may add,
/// leaving out a class `path` already adds below.
fn alternatives(
    locale: &Locale,
    class: &str,
    seen: &Seen,
    prose: bool,
    path: &mut Vec<&'static str>,
) -> Vec<Shape> {
    concrete(class)
        .into_iter()
        .filter_map(|each| match seen.described(each) {
            Some(held) => Some(described(locale, each, held, prose)),
            None => (!path.contains(&each)).then(|| addable(locale, each, prose, path)),
        })
        .collect()
}

/// The shape of `class` with every attribute, each child member expanded
/// along `held`.
fn described(
    locale: &Locale,
    class: &'static str,
    held: &BTreeMap<String, Seen>,
    prose: bool,
) -> Shape {
    let empty = Seen::default();
    let mut shape = header(locale, class);
    for attribute in model::attributes(class) {
        shape = if let Some(leaf) = leaf(attribute, prose) {
            shape.field(field(locale, attribute, leaf))
        } else {
            let seen = held.get(attribute.name).unwrap_or(&empty);
            let alternatives = alternatives(
                locale,
                attribute.declared_type,
                seen,
                false,
                &mut Vec::new(),
            );
            shape.child(child(locale, attribute, alternatives))
        };
    }
    shape
}

/// The shape of `class` a reader may add: its fields and its mandatory
/// child members, each below it described the same way unless `path`
/// already adds its class.
fn addable(
    locale: &Locale,
    class: &'static str,
    prose: bool,
    path: &mut Vec<&'static str>,
) -> Shape {
    path.push(class);
    let mut shape = header(locale, class);
    for attribute in model::attributes(class) {
        shape = match leaf(attribute, prose) {
            Some(leaf) => shape.field(field(locale, attribute, leaf)),
            None if attribute.is_mandatory => {
                let alternatives = alternatives(
                    locale,
                    attribute.declared_type,
                    &Seen::default(),
                    false,
                    path,
                );
                shape.child(child(locale, attribute, alternatives))
            }
            None => shape,
        };
    }
    path.pop();
    shape
}

/// The shape of `class` with no member: its kind, its words and its fixed
/// `_type`.
#[expect(
    clippy::expect_used,
    reason = "every class a shape names is an RM class name of the model, an upper-case token with no white space, which `Kind::new` admits"
)]
fn header(locale: &Locale, class: &'static str) -> Shape {
    let kind = Kind::new(class).expect("an RM class name should be a tree form kind");
    Shape::new(kind, words(locale, "authoring-rm-kind-", class)).fixed(TYPE, Value::from(class))
}

/// The field of `attribute` holding `leaf`.
fn field(locale: &Locale, attribute: &RmAttribute, leaf: Leaf) -> FieldShape {
    let drawn = FieldShape::new(
        attribute.name,
        words(locale, "authoring-rm-member-", attribute.name),
        leaf,
    );
    if attribute.is_mandatory {
        drawn.required()
    } else {
        drawn
    }
}

/// The child member of `attribute` holding `alternatives`.
fn child(locale: &Locale, attribute: &RmAttribute, alternatives: Vec<Shape>) -> ChildShape {
    let label = words(locale, "authoring-rm-member-", attribute.name);
    match attribute.container {
        Container::None => {
            let one = ChildShape::one(
                attribute.name,
                label,
                tr(locale, Msg::AuthoringEmptyMember),
                alternatives,
            );
            if attribute.is_mandatory {
                one.required()
            } else {
                one
            }
        }
        Container::List | Container::Set | Container::Hash => ChildShape::many(
            attribute.name,
            label,
            tr(locale, Msg::AuthoringEmptyList),
            alternatives,
            bounds(attribute),
        ),
    }
}

/// The fewest and most nodes a list `attribute` holds.
#[must_use]
pub fn bounds(attribute: &RmAttribute) -> (usize, Option<usize>) {
    let cardinality = attribute.cardinality;
    let min = if attribute.is_mandatory {
        cardinality.map_or(0, |bounds| bounds.lower)
    } else {
        0
    };
    let max = cardinality.and_then(|bounds| bounds.upper);
    (
        usize::try_from(min).unwrap_or(usize::MAX),
        max.map(|max| usize::try_from(max).unwrap_or(usize::MAX)),
    )
}

/// The leaf of an attribute of a primitive or enumeration type, `None` for
/// an attribute that holds an object; the `value` of a text is prose when
/// `prose`.
#[must_use]
pub fn leaf(attribute: &RmAttribute, prose: bool) -> Option<Leaf> {
    let leaf = match attribute.declared_type {
        "String" if prose && attribute.name == "value" => Leaf::Prose,
        "String" | "Character" | "Octet" => Leaf::Text,
        "Integer" | "Integer64" => Leaf::Integer,
        "Real" | "Double" => Leaf::Number,
        "Boolean" => Leaf::Boolean,
        "Uri" | "Hrid" | "Iso8601_date" | "Iso8601_date_time" | "Iso8601_time"
        | "Iso8601_duration" => Leaf::Identifier,
        other => {
            let enumeration = model::enumeration(other)?;
            Leaf::Choice(
                enumeration
                    .literals
                    .iter()
                    .map(|literal| {
                        let value = match literal.value {
                            EnumValue::Int(number) => Value::from(number),
                            EnumValue::Str(text) => Value::from(text),
                        };
                        (value, literal.name.to_owned())
                    })
                    .collect(),
            )
        }
    };
    Some(leaf)
}

/// The catalog's messages, by id.
static MESSAGES: LazyLock<BTreeMap<&'static str, Msg>> =
    LazyLock::new(|| Msg::ALL.iter().map(|msg| (msg.id(), *msg)).collect());

/// The catalog id under `prefix` of the RM name `name`: its words in lower
/// case, joined by hyphens.
#[must_use]
pub fn message_id(prefix: &str, name: &str) -> String {
    format!("{prefix}{}", name.to_ascii_lowercase().replace('_', "-"))
}

/// The message of the RM name `name` under `prefix`, if the catalog holds
/// one.
#[must_use]
pub fn message(prefix: &str, name: &str) -> Option<Msg> {
    MESSAGES.get(message_id(prefix, name).as_str()).copied()
}

/// The words of the RM name `name` under `prefix` in `locale`, the name
/// itself for one the catalog holds no message for.
fn words(locale: &Locale, prefix: &str, name: &str) -> String {
    // NOTE: no specification governs this: our own design; the catalog test holds every name a shape draws to its message, so the name stands only for one a new model adds.
    message(prefix, name).map_or_else(|| name.to_owned(), |msg| tr(locale, msg))
}

/// The node of `class` a new place starts with, with the nodes its
/// mandatory members must hold.
#[must_use]
pub fn blank(class: &str) -> Option<PostedNode> {
    let first = *concrete(class).first()?;
    let mut node = PostedNode::new(Kind::new(first).ok()?);
    made(&mut node, &mut vec![first.to_owned()]);
    Some(node)
}

/// Fills `node` and every node below it with the nodes its mandatory
/// members must hold and that it holds none of, such as a node a reader
/// has just added.
pub fn fill(node: &mut PostedNode) {
    let held: Vec<String> = node.children.iter().map(|(key, _)| key.clone()).collect();
    made(node, &mut vec![node.kind.as_str().to_owned()]);
    for (key, child) in &mut node.children {
        if !held.contains(key) {
            continue;
        }
        match child {
            PostedChild::One(one) => fill(one),
            PostedChild::List(items) => items.iter_mut().for_each(fill),
        }
    }
}

/// Adds to `node` the nodes its mandatory members must hold and that it
/// holds none of, each with its own, leaving out a class `path` already
/// adds above it so a recursive class ends.
fn made(node: &mut PostedNode, path: &mut Vec<String>) {
    let class = node.kind.as_str().to_owned();
    for attribute in model::attributes(&class) {
        if !attribute.is_mandatory
            || leaf(attribute, false).is_some()
            || node.children.iter().any(|(key, _)| key == attribute.name)
        {
            continue;
        }
        let Some(first) = concrete(attribute.declared_type)
            .into_iter()
            .find(|each| !path.iter().any(|on| on == each))
            .and_then(|each| Kind::new(each).ok())
        else {
            continue;
        };
        let count = match attribute.container {
            Container::None => 1,
            Container::List | Container::Set | Container::Hash => bounds(attribute).0,
        };
        let mut nodes: Vec<PostedNode> = std::iter::repeat_with(|| PostedNode::new(first.clone()))
            .take(count)
            .collect();
        path.push(first.as_str().to_owned());
        for each in &mut nodes {
            made(each, path);
        }
        path.pop();
        let child = match attribute.container {
            Container::None => nodes.pop().map(PostedChild::One),
            Container::List | Container::Set | Container::Hash => Some(PostedChild::List(nodes)),
        };
        if let Some(child) = child {
            node.children.push((attribute.name.to_owned(), child));
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "the tests compare the RM objects' JSON the shapes read"
    )]

    use ferrohealth_ui::i18n::Locale;
    use ferrohealth_ui::view::tree_form::Kind;
    use ferrohealth_ui::view::tree_form::pointer::Pointer;
    use ferrohealth_ui::view::tree_form::posted::{PostedChild, PostedNode};
    use ferrohealth_ui::view::tree_form::shape::{
        ChildShape, Expected, Member, ReadError, Shape, ShapeError,
    };
    use serde_json::{Value, json};

    use super::{RmSpec, Seen, blank, class_shape, fill, member};
    use crate::locale::messages::Msg;

    /// The member `items` holding RM items, a list, expanded along `seen`.
    fn items(seen: &Seen) -> ChildShape {
        member(
            &Locale::default(),
            ("items", Msg::AuthoringSectionValue, Msg::AuthoringEmptyList),
            RmSpec {
                class: "ITEM",
                prose: false,
            },
            (true, 0),
            seen,
        )
    }

    /// The alternative `kind` of `member`.
    fn alternative<'a>(member: &'a ChildShape, kind: &str) -> &'a Shape {
        member
            .alternatives
            .iter()
            .find(|shape| shape.kind.as_str() == kind)
            .expect("the member admits the kind")
    }

    /// The keys of the members `shape` draws.
    fn keys(shape: &Shape) -> Vec<&str> {
        shape.members.iter().map(Member::key).collect()
    }

    /// Clusters nested `depth` deep around one element.
    fn nested(depth: usize) -> Value {
        let mut value = json!({
            "_type": "ELEMENT", "archetype_node_id": "at0009",
            "name": {"_type": "DV_TEXT", "value": "Leaf"}
        });
        for level in 0..depth {
            value = json!({
                "_type": "CLUSTER", "archetype_node_id": format!("at{level}"),
                "name": {"_type": "DV_TEXT", "value": "Group"}, "items": [value]
            });
        }
        json!([value])
    }

    #[test]
    fn a_class_the_value_holds_is_described_whole_and_one_it_may_add_only_with_what_it_requires() {
        let at = Pointer::root().child("items");
        let value = nested(1);
        let shaped = items(&Seen::of_json(Some(&value)));
        let cluster = alternative(&shaped, "CLUSTER");
        assert!(
            keys(cluster).contains(&"feeder_audit"),
            "a held class is whole"
        );
        let element = alternative(&shaped, "ELEMENT");
        assert!(
            keys(element).contains(&"name"),
            "a mandatory member is drawn"
        );
        assert!(
            !keys(element).contains(&"feeder_audit"),
            "an optional member of a class not yet held waits for its post"
        );
        let posted = shaped.posted(Some(&value), &at).expect("the value fits");
        assert_eq!(Ok(Some(value)), shaped.read(posted.as_ref(), &at));
    }

    #[test]
    fn a_value_deeper_than_any_reader_added_is_described_to_its_depth() {
        let at = Pointer::root().child("items");
        let value = nested(6);
        let shaped = items(&Seen::of_json(Some(&value)));
        let posted = shaped.posted(Some(&value), &at).expect("the value fits");
        let again = items(&Seen::of_posted(posted.as_ref()));
        assert_eq!(Ok(Some(value)), again.read(posted.as_ref(), &at));
    }

    #[test]
    fn an_object_of_a_class_the_member_does_not_admit_is_refused_at_its_place() {
        let at = Pointer::root().child("items");
        let value = json!([{"_type": "DV_TEXT", "value": "Not an item"}]);
        let shaped = items(&Seen::of_json(Some(&value)));
        assert_eq!(
            Err(ShapeError::NoAlternative(at.index(0))),
            shaped.posted(Some(&value), &at)
        );
    }

    #[test]
    fn a_member_the_rm_class_does_not_hold_is_refused_at_its_place() {
        let at = Pointer::root().child("items");
        let value = json!([{
            "_type": "ELEMENT", "archetype_node_id": "at1",
            "name": {"_type": "DV_TEXT", "value": "Leaf"}, "colour": "synthetic"
        }]);
        let shaped = items(&Seen::of_json(Some(&value)));
        assert_eq!(
            Err(ShapeError::Undescribed(at.index(0).child("colour"))),
            shaped.posted(Some(&value), &at)
        );
    }

    #[test]
    fn a_magnitude_that_is_no_number_is_an_unread_place() {
        let at = Pointer::root().child("items");
        let value = json!([{
            "_type": "ELEMENT", "archetype_node_id": "at1",
            "name": {"_type": "DV_TEXT", "value": "Weight"},
            "value": {"_type": "DV_QUANTITY", "magnitude": 72.5, "units": "kg"}
        }]);
        let shaped = items(&Seen::of_json(Some(&value)));
        let Some(PostedChild::List(mut nodes)) =
            shaped.posted(Some(&value), &at).expect("the value fits")
        else {
            panic!("a list member posts a list");
        };
        let Some((_, PostedChild::One(quantity))) =
            nodes[0].children.iter_mut().find(|(key, _)| key == "value")
        else {
            panic!("the element holds its value");
        };
        quantity.values.retain(|(key, _)| key != "magnitude");
        quantity
            .values
            .push((String::from("magnitude"), String::from("heavy")));
        let Err(ReadError::Unread(places)) = shaped.read(Some(&PostedChild::List(nodes)), &at)
        else {
            panic!("a magnitude that is no number does not read");
        };
        assert_eq!(1, places.len());
        assert_eq!("/items/0/value/magnitude", places[0].pointer.to_string());
        assert_eq!(Expected::Number, places[0].expected);
    }

    #[test]
    fn a_new_node_holds_what_its_mandatory_members_need_and_a_cycle_ends() {
        let name = blank("DV_TEXT").expect("a text");
        assert_eq!("DV_TEXT", name.kind.as_str());
        let coded = blank("DV_CODED_TEXT").expect("a coded text");
        assert!(coded.child("defining_code").is_some());
        let mut cluster = blank("CLUSTER").expect("a cluster");
        let Some(PostedChild::List(held)) = cluster.child("items") else {
            panic!("a cluster holds its mandatory items");
        };
        assert!(held.iter().all(|item| item.kind.as_str() != "CLUSTER"));
        let Some((_, PostedChild::List(held))) =
            cluster.children.iter_mut().find(|(key, _)| key == "items")
        else {
            panic!("a cluster holds its items");
        };
        held.push(PostedNode::new(Kind::new("CLUSTER").expect("a kind")));
        fill(&mut cluster);
        let Some(PostedChild::List(held)) = cluster.child("items") else {
            panic!("a cluster holds its items");
        };
        let added = held.last().expect("the added cluster");
        assert!(
            added.child("name").is_some(),
            "a cluster a reader adds is filled"
        );
        assert!(
            added.child("items").is_some(),
            "a cluster in a cluster is filled"
        );
    }

    #[test]
    fn every_class_shape_fixes_its_type() {
        for class in ["DV_QUANTITY", "COMPOSITION", "PARTY_REF", "FEEDER_AUDIT"] {
            let shape = class_shape(&Locale::default(), class).expect("an RM class");
            assert_eq!(vec![(String::from("_type"), json!(class))], shape.fixed);
        }
        assert!(class_shape(&Locale::default(), "NO_SUCH_CLASS").is_none());
    }
}
