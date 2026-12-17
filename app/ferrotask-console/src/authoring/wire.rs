// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The seam between an authoring form's post and the draft's JSON.
//!
//! A posted tree becomes the JSON of the definition it describes, each
//! member at the pointer its field or node has in the form, and a
//! definition read from the server becomes the tree that draws it. The
//! JSON is read through the draft's generated model before it is sent
//! (`crate::authoring`), so this module decides only where each value goes.
//! A member no field, section or RM shape describes is refused at its
//! place, so a new version never drops what the form does not show. No
//! specification governs the form's wire: our own design.

#![expect(
    clippy::disallowed_types,
    reason = "the wire seam: a posted tree form becomes the draft's JSON, which the generated model then reads"
)]

use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::view::tree_form::pointer::Pointer;
use ferrohealth_ui::view::tree_form::posted::{PostedChild, PostedNode};
use ferrohealth_ui::view::tree_form::shape::{Expected, ReadError};
use openehr_rm::v1_2::model;
use serde_json::{Map, Value};

use super::rm::Seen;

use super::spec::{Encoding, FieldSpec, NodeSpec, SectionSpec, Specs, kind, value};
use super::values::{BARE, RM_VALUE};
use crate::locale::messages::Msg;

/// The member every draft object names its class in.
const TYPE: &str = "_type";

/// The member of a hash entry that holds its key.
const KEY: &str = "key";

/// The member of a hash entry that holds its value.
const VALUE: &str = "value";

/// The terminology of every language code the forms write (BASE, `AUTHORED_RESOURCE.original_language`).
const ISO_639_1: &str = "ISO_639-1";

/// A place of a post that does not read as the draft's JSON, in the
/// console's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// The place's JSON Pointer.
    pub pointer: Pointer,
    /// What is wrong with it.
    pub words: Msg,
}

/// The draft's JSON of the posted `node` at `at`, every place that does
/// not read gathered.
///
/// # Errors
///
/// Every [`Unread`] place: a node of a class the form does not draw, a
/// number that is none, and a choice of no value of its list.
pub fn to_json(specs: Specs, node: &PostedNode, at: &Pointer) -> Result<Value, Vec<Unread>> {
    let mut unread = Vec::new();
    let json = object(specs, node, at, &mut unread);
    if unread.is_empty() {
        Ok(json)
    } else {
        Err(unread)
    }
}

/// The object of `node` at `at`, each place that does not read added to
/// `unread`.
fn object(specs: Specs, node: &PostedNode, at: &Pointer, unread: &mut Vec<Unread>) -> Value {
    let Some(spec) = specs.node(node.kind.as_str()) else {
        unread.push(Unread {
            pointer: at.clone(),
            words: Msg::AuthoringFindingUnread,
        });
        return Value::Null;
    };
    if BARE.contains(&spec.class) {
        return bare_json(spec, node, at, unread);
    }
    if spec.class == RM_VALUE {
        let held = node.child(VALUE);
        let before = unread.len();
        return spec
            .section(VALUE)
            .and_then(|section| shaped_json(section, held, at, unread))
            .unwrap_or_else(|| {
                if unread.len() > before {
                    return Value::Null;
                }
                unread.push(Unread {
                    pointer: at.clone(),
                    words: Msg::AuthoringFindingUnread,
                });
                Value::Null
            });
    }
    let mut members = Map::new();
    members.insert(TYPE.to_owned(), Value::from(spec.class));
    for field in spec.fields() {
        match encode(field, value(node, field)) {
            Ok(Some(json)) => {
                members.insert(field.key.to_owned(), json);
            }
            Ok(None) => {}
            Err(words) => unread.push(Unread {
                pointer: at.child(field.key),
                words,
            }),
        }
    }
    for section in spec.sections() {
        let here = at.child(section.key);
        let held = node.child(section.key);
        if section.rm.is_some() {
            if let Some(json) = shaped_json(section, held, &here, unread) {
                members.insert(section.key.to_owned(), json);
            }
            continue;
        }
        match node.child(section.key) {
            Some(PostedChild::List(items))
                if section.keyed && (!items.is_empty() || section.min > 0) =>
            {
                members.insert(
                    section.key.to_owned(),
                    hash_json(specs, items, &here, unread),
                );
            }
            Some(PostedChild::List(items)) if !items.is_empty() || section.min > 0 => {
                let items = items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| object(specs, item, &here.index(index), unread))
                    .collect();
                members.insert(section.key.to_owned(), Value::Array(items));
            }
            Some(PostedChild::One(one)) => {
                members.insert(section.key.to_owned(), object(specs, one, &here, unread));
            }
            Some(PostedChild::List(_)) | None => {}
        }
    }
    Value::Object(members)
}

/// The JSON of `text` as `field` writes it, `None` for an optional member
/// left empty.
fn encode(field: &FieldSpec, text: &str) -> Result<Option<Value>, Msg> {
    if field
        .choices()
        .is_some_and(|choices| !choices.contains(&text))
    {
        return Err(Msg::AuthoringFindingChoice);
    }
    if text.trim().is_empty() && !field.required {
        return Ok(None);
    }
    Ok(Some(match field.encoding {
        Encoding::Text => Value::from(text),
        Encoding::Wrapped(class) => wrapped(class, text),
        Encoding::Language => language(text),
        Encoding::Integer => text
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_unparsed| Msg::AuthoringFindingNumber)?,
        Encoding::Real => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .map(Value::from)
            .ok_or(Msg::AuthoringFindingReal)?,
        Encoding::Flag => Value::Bool(text == "true"),
        Encoding::Words => Value::Array(text.split_whitespace().map(Value::from).collect()),
        Encoding::Lines => Value::Array(
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .map(Value::from)
                .collect(),
        ),
    }))
}

/// The object of the class `class` holding `text` in its `value`.
fn wrapped(class: &str, text: &str) -> Value {
    let mut members = Map::new();
    members.insert(TYPE.to_owned(), Value::from(class));
    members.insert(String::from("value"), Value::from(text));
    Value::Object(members)
}

/// The ISO 639-1 `Terminology_code` of `code`.
#[must_use]
pub fn language(code: &str) -> Value {
    let mut members = Map::new();
    members.insert(TYPE.to_owned(), Value::from("Terminology_code"));
    members.insert(String::from("terminology_id"), Value::from(ISO_639_1));
    members.insert(String::from("code_string"), Value::from(code));
    Value::Object(members)
}

/// The tree that draws `json`, an object of one of the classes `admits`,
/// at `at`.
///
/// # Errors
///
/// The pointer of the first place the form does not draw: a class it does
/// not admit there, a member it has no field or section for, and a value
/// its field cannot hold.
pub fn from_json(
    specs: Specs,
    json: &Value,
    admits: &[&str],
    at: &Pointer,
) -> Result<PostedNode, Pointer> {
    let uncovered = || at.clone();
    let Some(members) = json.as_object() else {
        return bare_node(specs, json, admits).ok_or_else(uncovered);
    };
    let class = members.get(TYPE).and_then(Value::as_str);
    if class.is_some_and(|class| {
        !admits.contains(&class) && admits.contains(&RM_VALUE) && model::is_a(class, RM_VALUE)
    }) {
        let section = specs
            .node(RM_VALUE)
            .and_then(|spec| spec.section(VALUE))
            .ok_or_else(uncovered)?;
        let mut node = PostedNode::new(kind(RM_VALUE));
        node.children
            .push((VALUE.to_owned(), children(specs, section, json, at)?));
        return Ok(node);
    }
    let spec: &NodeSpec = members
        .get(TYPE)
        .and_then(Value::as_str)
        .filter(|class| admits.contains(class))
        .and_then(|class| specs.node(class))
        .ok_or_else(uncovered)?;
    let mut node = PostedNode::new(kind(spec.class));
    node.values = spec
        .fields()
        .map(|field| (field.key.to_owned(), String::new()))
        .collect();
    for (key, member) in members.iter().filter(|(key, _)| *key != TYPE) {
        let here = at.child(key.clone());
        if let Some(field) = spec.field(key) {
            let text = decode(field, member).ok_or_else(|| here.clone())?;
            if let Some((_, slot)) = node.values.iter_mut().find(|(each, _)| each == key) {
                *slot = text;
            }
        } else if let Some(section) = spec.section(key) {
            node.children
                .push((key.clone(), children(specs, section, member, &here)?));
        } else {
            return Err(here);
        }
    }
    Ok(node)
}

/// The children of `section` that `json` holds at `at`.
fn children(
    specs: Specs,
    section: &SectionSpec,
    json: &Value,
    at: &Pointer,
) -> Result<PostedChild, Pointer> {
    if let Some(shaped) = section.shaped(&Locale::default(), &Seen::of_json(Some(json))) {
        return shaped
            .posted(Some(json), at)
            .map_err(|refused| refused.pointer().clone())?
            .ok_or_else(|| at.clone());
    }
    if section.keyed {
        return hash_children(specs, section, json, at).map(PostedChild::List);
    }
    if section.list {
        let items = json.as_array().ok_or_else(|| at.clone())?;
        items
            .iter()
            .enumerate()
            .map(|(index, item)| from_json(specs, item, section.admits, &at.index(index)))
            .collect::<Result<_, _>>()
            .map(PostedChild::List)
    } else {
        from_json(specs, json, section.admits, at).map(PostedChild::One)
    }
}

/// The posted text of `json` as `field` holds it, `None` when the field
/// cannot hold it.
fn decode(field: &FieldSpec, json: &Value) -> Option<String> {
    let text = match field.encoding {
        Encoding::Text => json.as_str().map(str::to_owned),
        Encoding::Wrapped(class) => members_of(json, class, &["value"])
            .and_then(|members| members.get("value")?.as_str().map(str::to_owned)),
        Encoding::Language => {
            members_of(json, "Terminology_code", &["terminology_id", "code_string"])
                .filter(|members| {
                    members.get("terminology_id").and_then(Value::as_str) == Some(ISO_639_1)
                })
                .and_then(|members| members.get("code_string")?.as_str().map(str::to_owned))
        }
        Encoding::Integer => json.as_i64().map(|number| number.to_string()),
        Encoding::Real => json
            .as_f64()
            .filter(|_| !json.is_i64() && !json.is_u64())
            .map(|number| number.to_string()),
        Encoding::Flag => json.as_bool().map(|flag| flag.to_string()),
        Encoding::Words => json
            .as_array()?
            .iter()
            .map(|word| {
                word.as_str()
                    .filter(|word| !word.is_empty() && !word.contains(char::is_whitespace))
            })
            .collect::<Option<Vec<_>>>()
            .map(|words| words.join(" ")),
        Encoding::Lines => json
            .as_array()?
            .iter()
            .map(|line| {
                line.as_str()
                    .filter(|line| !line.trim().is_empty() && !line.contains(['\n', '\r']))
            })
            .collect::<Option<Vec<_>>>()
            .map(|lines| lines.join("\n")),
    }?;
    field
        .choices()
        .is_none_or(|choices| choices.contains(&text.as_str()))
        .then_some(text)
}

/// The members of `json` when it is an object of the class `class` holding
/// no member beside its `_type` and `allowed`.
fn members_of<'a>(
    json: &'a Value,
    class: &str,
    allowed: &[&str],
) -> Option<&'a Map<String, Value>> {
    let members = json.as_object()?;
    let typed = members
        .get(TYPE)
        .is_none_or(|named| named.as_str() == Some(class));
    let only = members
        .keys()
        .all(|key| key == TYPE || allowed.contains(&key.as_str()));
    (typed && only).then_some(members)
}

/// The JSON Pointer of the place a serde path names, by its members and
/// indexes.
#[must_use]
pub fn pointer_of(path: &serde_path_to_error::Path) -> Pointer {
    path.iter()
        .fold(Pointer::root(), |pointer, segment| match segment {
            serde_path_to_error::Segment::Seq { index } => pointer.index(*index),
            serde_path_to_error::Segment::Map { key } => pointer.child(key.clone()),
            serde_path_to_error::Segment::Enum { .. } | serde_path_to_error::Segment::Unknown => {
                pointer
            }
        })
}

/// The JSON of `node`, a value kind whose JSON is its `value` alone, at
/// `at`, the place that does not read added to `unread`.
fn bare_json(spec: &NodeSpec, node: &PostedNode, at: &Pointer, unread: &mut Vec<Unread>) -> Value {
    let Some(field) = spec.field("value") else {
        unread.push(Unread {
            pointer: at.clone(),
            words: Msg::AuthoringFindingUnread,
        });
        return Value::Null;
    };
    match encode(field, value(node, field)) {
        Ok(Some(json)) => json,
        Ok(None) => Value::Null,
        Err(words) => {
            unread.push(Unread {
                pointer: at.child(field.key),
                words,
            });
            Value::Null
        }
    }
}

/// The node of the value kind of the JSON literal `json`, when `admits`
/// holds that kind and its field can hold the literal.
fn bare_node(specs: Specs, json: &Value, admits: &[&str]) -> Option<PostedNode> {
    let class = match json {
        Value::Bool(_) => "Boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "Integer",
        Value::Number(_) => "Real",
        Value::String(_) => "String",
        Value::Null | Value::Array(_) | Value::Object(_) => return None,
    };
    let spec = specs.node(class).filter(|_| admits.contains(&class))?;
    let field = spec.field("value")?;
    let mut node = PostedNode::new(kind(spec.class));
    node.values = vec![(field.key.to_owned(), decode(field, json)?)];
    Some(node)
}

/// The JSON object of the hash whose entries are `items` at `at`, each
/// place that does not read added to `unread`.
///
/// Each entry gives its key in its `key` field and its value in its `value`
/// member (PROC 2.0.0 draft, "Serialisation": a `Hash<String, V>` is a JSON
/// object keyed by the hash keys).
fn hash_json(specs: Specs, items: &[PostedNode], at: &Pointer, unread: &mut Vec<Unread>) -> Value {
    let mut entries = Map::new();
    for (index, item) in items.iter().enumerate() {
        let here = at.index(index);
        let value = entry_json(specs, item, &here, unread);
        let key = item.value(KEY).unwrap_or_default().to_owned();
        if entries.insert(key, value).is_some() {
            unread.push(Unread {
                pointer: here.child(KEY),
                words: Msg::AuthoringFindingDuplicateKey,
            });
        }
    }
    Value::Object(entries)
}

/// The JSON of the value the hash entry `node` at `at` holds: its `value`
/// field, or the hash its `value` section holds.
fn entry_json(specs: Specs, node: &PostedNode, at: &Pointer, unread: &mut Vec<Unread>) -> Value {
    let spec = specs.node(node.kind.as_str());
    if let Some(field) = spec.and_then(|spec| spec.field(VALUE)) {
        return match encode(field, value(node, field)) {
            Ok(json) => json.unwrap_or_else(|| Value::from("")),
            Err(words) => {
                unread.push(Unread {
                    pointer: at.child(VALUE),
                    words,
                });
                Value::Null
            }
        };
    }
    if spec.and_then(|spec| spec.section(VALUE)).is_some() {
        let items = match node.child(VALUE) {
            Some(PostedChild::List(items)) => items.as_slice(),
            _ => &[],
        };
        return hash_json(specs, items, &at.child(VALUE), unread);
    }
    unread.push(Unread {
        pointer: at.clone(),
        words: Msg::AuthoringFindingUnread,
    });
    Value::Null
}

/// The entries of the hash section `section` that the JSON object `json`
/// holds at `at`, each at the pointer of its key.
fn hash_children(
    specs: Specs,
    section: &SectionSpec,
    json: &Value,
    at: &Pointer,
) -> Result<Vec<PostedNode>, Pointer> {
    let entries = json.as_object().ok_or_else(|| at.clone())?;
    let spec = section
        .admits
        .first()
        .and_then(|class| specs.node(class))
        .ok_or_else(|| at.clone())?;
    entries
        .iter()
        .map(|(key, held)| {
            let here = at.child(key.clone());
            let mut node = PostedNode::new(kind(spec.class));
            node.values = vec![(KEY.to_owned(), key.clone())];
            if let Some(field) = spec.field(VALUE) {
                let text = decode(field, held).ok_or_else(|| here.clone())?;
                node.values.push((VALUE.to_owned(), text));
            } else if let Some(inner) = spec.section(VALUE) {
                let items = hash_children(specs, inner, held, &here)?;
                node.children
                    .push((VALUE.to_owned(), PostedChild::List(items)));
            } else {
                return Err(here);
            }
            Ok(node)
        })
        .collect()
}

/// The JSON of the RM objects the posted `held` of the RM section
/// `section` carries at `at`, `None` for none; each place that does not
/// read is added to `unread`.
fn shaped_json(
    section: &SectionSpec,
    held: Option<&PostedChild>,
    at: &Pointer,
    unread: &mut Vec<Unread>,
) -> Option<Value> {
    let shaped = section.shaped(&Locale::default(), &Seen::of_posted(held))?;
    match shaped.read(held, at) {
        Ok(json) => json,
        Err(ReadError::Unread(places)) => {
            unread.extend(places.into_iter().map(|place| Unread {
                pointer: place.pointer,
                words: match place.expected {
                    Expected::Integer => Msg::AuthoringFindingNumber,
                    Expected::Number => Msg::AuthoringFindingReal,
                },
            }));
            None
        }
        Err(ReadError::Shape(refused)) => {
            unread.push(Unread {
                pointer: refused.pointer().clone(),
                words: Msg::AuthoringFindingUnread,
            });
            None
        }
    }
}

/// The form's pointer of the place the JSON Pointer `pointer` names in the
/// definition that `root` draws.
///
/// The two differ only through an RM value used as a value of type `Any`,
/// whose node holds the value one member below the place the definition
/// writes it; a pointer that does not read is answered as it is.
#[must_use]
pub fn form_pointer(root: &PostedNode, pointer: &str) -> String {
    let Ok(parsed) = Pointer::parse(pointer) else {
        return pointer.to_owned();
    };
    let mut placed = Pointer::root();
    let mut node = Some(root);
    let mut tokens = parsed.tokens().iter();
    while let Some(token) = tokens.next() {
        if let Some(value) = node.filter(|held| held.kind.as_str() == RM_VALUE) {
            placed = placed.child(VALUE);
            node = match value.child(VALUE) {
                Some(PostedChild::One(one)) => Some(one),
                _ => None,
            };
        }
        placed = placed.child(token.clone());
        node = match node.and_then(|held| held.child(token)) {
            Some(PostedChild::One(one)) => Some(one),
            Some(PostedChild::List(items)) => tokens.next().and_then(|index| {
                placed = placed.child(index.clone());
                items.get(index.parse::<usize>().ok()?)
            }),
            None => None,
        };
    }
    placed.to_string()
}
