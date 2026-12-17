// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What each node of an authoring form is.
//!
//! A node has its draft class, its fields and its child sections, each keyed by the member of the draft's JSON it
//! fills, so a field's JSON Pointer in the form is the member's pointer in
//! the definition the server checks.
//!
//! The same description draws a node from a posted tree, fills the parts a
//! new node must hold, and checks that a post holds only what the form
//! draws. No specification governs the form's layout: our own design.

use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::view::tree_form::pointer::Pointer;
use ferrohealth_ui::view::tree_form::posted::{PostedChild, PostedNode};
use ferrohealth_ui::view::tree_form::shape::{ChildShape, ReadError};
use ferrohealth_ui::view::tree_form::{
    Admitted, Child, ChildList, ChildSlot, Control, Kind, Node, Section, TreeField,
};

use super::rm::{RmSpec, Seen};
use crate::locale::messages::Msg;
use crate::locale::tr;

/// How a field is drawn.
#[derive(Debug, Clone, Copy)]
pub enum Shape {
    /// A line of text.
    Line,
    /// A name or a code.
    Identifier,
    /// A whole number.
    Number,
    /// A text area for prose.
    Prose,
    /// A text area in the code face, for an expression.
    Code,
    /// A select of these values, each with its words.
    Choice(&'static [(&'static str, Msg)]),
    /// A checkbox.
    Check,
}

/// How a field's value is written in the draft's JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// A JSON string.
    Text,
    /// An object of the class named here holding the text in `value`, such
    /// as a `DV_TEXT` or a `DEFINITION_ID`.
    Wrapped(&'static str),
    /// A `Terminology_code` of the ISO 639-1 terminology.
    Language,
    /// A JSON integer.
    Integer,
    /// A JSON number that may hold a fraction.
    Real,
    /// A JSON boolean, posted as `true` or `false`.
    Flag,
    /// A list of strings, posted separated by white space.
    Words,
    /// A list of strings that may hold white space, posted one to a line.
    Lines,
}

/// One field of a node.
#[derive(Debug)]
pub struct FieldSpec {
    /// The member's key.
    pub key: &'static str,
    /// The label.
    pub label: Msg,
    /// The help line, when there is one.
    pub help: Option<Msg>,
    /// How it is drawn.
    pub shape: Shape,
    /// How its value is written.
    pub encoding: Encoding,
    /// Whether the draft requires the member: an optional member left
    /// empty is left out.
    pub required: bool,
    /// The value a new node starts with.
    pub default: &'static str,
}

impl FieldSpec {
    /// The required field `key`, labelled `label`, drawn as `shape` and
    /// written as `encoding`, starting empty.
    #[must_use]
    pub const fn required(key: &'static str, label: Msg, shape: Shape, encoding: Encoding) -> Self {
        Self {
            key,
            label,
            help: None,
            shape,
            encoding,
            required: true,
            default: "",
        }
    }

    /// The required identifier `key`, labelled `label`, written as text.
    #[must_use]
    pub const fn identifier(key: &'static str, label: Msg) -> Self {
        Self::required(key, label, Shape::Identifier, Encoding::Text)
    }

    /// The optional field `key`, labelled `label`, drawn as `shape` and
    /// written as `encoding`, starting empty.
    #[must_use]
    pub const fn optional(key: &'static str, label: Msg, shape: Shape, encoding: Encoding) -> Self {
        Self {
            required: false,
            ..Self::required(key, label, shape, encoding)
        }
    }

    /// This field with the help line `help`.
    #[must_use]
    pub const fn help(self, help: Msg) -> Self {
        Self {
            help: Some(help),
            ..self
        }
    }

    /// This field, which the draft requires.
    #[must_use]
    pub const fn mandatory(self) -> Self {
        Self {
            required: true,
            ..self
        }
    }

    /// This field starting with `default`.
    #[must_use]
    pub const fn starting(self, default: &'static str) -> Self {
        Self { default, ..self }
    }

    /// The values a choice of this field admits, the empty value first for
    /// an optional one; `None` for a field that is no choice.
    #[must_use]
    pub fn choices(&self) -> Option<Vec<&'static str>> {
        let (options, none) = match self.shape {
            Shape::Choice(options) => (options, !self.required),
            Shape::Check => (FLAG, false),
            Shape::Line | Shape::Identifier | Shape::Number | Shape::Prose | Shape::Code => {
                return None;
            }
        };
        Some(
            none.then_some("")
                .into_iter()
                .chain(options.iter().map(|(value, _)| *value))
                .collect(),
        )
    }
}

/// The values of a yes-or-no member, as [`Encoding::Flag`] reads them.
pub const FLAG: &[(&str, Msg)] = &[("true", Msg::AuthoringYes), ("false", Msg::AuthoringNo)];

/// One child section of a node.
#[derive(Debug)]
pub struct SectionSpec {
    /// The member's key.
    pub key: &'static str,
    /// The section's name.
    pub label: Msg,
    /// The line it shows while empty.
    pub empty: Msg,
    /// The draft classes it admits; the first is the one a new node holds.
    pub admits: &'static [&'static str],
    /// A list of children, or a member that holds at most one.
    pub list: bool,
    /// For a list, the fewest children it keeps; for a member, whether it
    /// must hold one when it is greater than zero.
    pub min: usize,
    /// Whether the list is a BASE `Hash<String, V>` written as a JSON
    /// object, each child giving its key in its `key` field and its value
    /// in its `value` member.
    pub keyed: bool,
    /// For a section that holds RM objects, their RM type; such a section
    /// is a shaped member and admits no node of the form's own.
    pub rm: Option<RmSpec>,
}

impl SectionSpec {
    /// The list `key` of the classes `admits`, keeping at least `min`.
    #[must_use]
    pub const fn list(
        key: &'static str,
        (label, empty): (Msg, Msg),
        admits: &'static [&'static str],
        min: usize,
    ) -> Self {
        Self {
            key,
            label,
            empty,
            admits,
            list: true,
            min,
            keyed: false,
            rm: None,
        }
    }

    /// The member `key` holding one of the classes `admits`, which must
    /// hold one when `required`.
    #[must_use]
    pub const fn member(
        key: &'static str,
        (label, empty): (Msg, Msg),
        admits: &'static [&'static str],
        required: bool,
    ) -> Self {
        Self {
            key,
            label,
            empty,
            admits,
            list: false,
            min: if required { 1 } else { 0 },
            keyed: false,
            rm: None,
        }
    }

    /// The member `key` holding RM objects of the type `class`, a list
    /// keeping at least `min` when `list`, else one that must hold one
    /// when `min` is greater than zero.
    #[must_use]
    pub const fn rm(
        key: &'static str,
        (label, empty): (Msg, Msg),
        class: &'static str,
        (list, min): (bool, usize),
    ) -> Self {
        Self {
            key,
            label,
            empty,
            admits: &[],
            list,
            min,
            keyed: false,
            rm: Some(RmSpec {
                class,
                prose: false,
            }),
        }
    }

    /// This RM section, whose texts hold prose.
    #[must_use]
    pub const fn prose(self) -> Self {
        match self.rm {
            Some(RmSpec { class, .. }) => Self {
                rm: Some(RmSpec { class, prose: true }),
                ..self
            },
            None => self,
        }
    }

    /// The shaped member of this RM section, expanded along `seen`;
    /// `None` for a section of the form's own nodes.
    #[must_use]
    pub fn shaped(&self, locale: &Locale, seen: &Seen) -> Option<ChildShape> {
        let rm = self.rm?;
        Some(super::rm::member(
            locale,
            (self.key, self.label, self.empty),
            rm,
            (self.list, self.min),
            seen,
        ))
    }

    /// The hash `key` of the entry class `entry`, which must hold an entry
    /// when `required`.
    #[must_use]
    pub const fn hash(
        key: &'static str,
        (label, empty): (Msg, Msg),
        entry: &'static [&'static str],
        required: bool,
    ) -> Self {
        Self {
            keyed: true,
            ..Self::list(key, (label, empty), entry, if required { 1 } else { 0 })
        }
    }
}

/// The fields and child sections one draft class declares, drawn by every
/// class that inherits them.
#[derive(Debug)]
pub struct Part {
    /// The fields, in order.
    pub fields: &'static [FieldSpec],
    /// The child sections, in order.
    pub sections: &'static [SectionSpec],
}

/// One node: its draft class, its words, the field its heading names it
/// by, and the parts its class declares and inherits.
#[derive(Debug)]
pub struct NodeSpec {
    /// The draft class, the node's kind and its JSON `_type`.
    pub class: &'static str,
    /// The class's words.
    pub label: Msg,
    /// The field whose value names the node in its heading.
    pub title: Option<&'static str>,
    /// The parts its class declares and inherits, in the order the form
    /// draws them.
    pub parts: &'static [&'static Part],
}

impl NodeSpec {
    /// Every field, in order.
    pub fn fields(&self) -> impl Iterator<Item = &'static FieldSpec> + use<> {
        self.parts.iter().flat_map(|part| part.fields.iter())
    }

    /// Every child section, in order.
    pub fn sections(&self) -> impl Iterator<Item = &'static SectionSpec> + use<> {
        self.parts.iter().flat_map(|part| part.sections.iter())
    }

    /// The field `key`, if the node has it.
    #[must_use]
    pub fn field(&self, key: &str) -> Option<&'static FieldSpec> {
        self.fields().find(|field| field.key == key)
    }

    /// The section `key`, if the node has it.
    #[must_use]
    pub fn section(&self, key: &str) -> Option<&'static SectionSpec> {
        self.sections().find(|section| section.key == key)
    }
}

/// Every node class one form draws, in groups by the module that holds them.
#[derive(Debug, Clone, Copy)]
pub struct Specs(pub &'static [&'static [&'static NodeSpec]]);

impl Specs {
    /// Every node class the form draws.
    pub fn nodes(self) -> impl Iterator<Item = &'static NodeSpec> {
        self.0.iter().flat_map(|group| group.iter().copied())
    }

    /// The node class `class`, if the form draws it.
    #[must_use]
    pub fn node(self, class: &str) -> Option<&'static NodeSpec> {
        self.nodes().find(|spec| spec.class == class)
    }
}

/// The form kind of the draft class `class`.
///
/// # Panics
///
/// Panics for a `class` that is empty or holds white space, which no draft
/// class name a form draws does.
#[expect(
    clippy::expect_used,
    reason = "every class a form draws is an upper-case draft class name, a token with no white space, which `Kind::new` admits"
)]
#[must_use]
pub fn kind(class: &str) -> Kind {
    Kind::new(class).expect("a draft class name should be a tree form kind")
}

/// The node of `spec` a new place starts with: each field's starting
/// value, and the children every required member and list must hold.
#[must_use]
pub fn blank(specs: Specs, spec: &NodeSpec) -> PostedNode {
    let mut node = PostedNode::new(kind(spec.class));
    node.values = spec
        .fields()
        .map(|field| (field.key.to_owned(), field.default.to_owned()))
        .collect();
    fill(specs, &mut node);
    node
}

/// Fills `node` and every node below it with the children its required
/// members and lists must hold and that it holds no section for, such as
/// a node a reader has just added.
pub fn fill(specs: Specs, node: &mut PostedNode) {
    let Some(spec) = specs.node(node.kind.as_str()) else {
        return;
    };
    for section in spec.sections() {
        let held = node.children.iter().any(|(key, _)| key == section.key);
        if held || section.min == 0 {
            continue;
        }
        let made = match section.rm {
            Some(rm) => super::rm::blank(rm.class),
            None => section
                .admits
                .first()
                .and_then(|class| specs.node(class))
                .map(|first| blank(specs, first)),
        };
        if let Some(made) = made {
            let child = if section.list {
                PostedChild::List(vec![made; section.min])
            } else {
                PostedChild::One(made)
            };
            node.children.push((section.key.to_owned(), child));
        }
    }
    for (key, child) in &mut node.children {
        let shaped = spec
            .section(key)
            .is_some_and(|section| section.rm.is_some());
        let nodes = match child {
            PostedChild::One(one) => std::slice::from_mut(one),
            PostedChild::List(items) => items.as_mut_slice(),
        };
        for each in nodes {
            if shaped {
                super::rm::fill(each);
            } else {
                fill(specs, each);
            }
        }
    }
}

/// Whether `node` holds only what the form draws.
///
/// That is a class the form draws at its place, a value only for a field of its class and a choice only
/// of its list, and each child section only of the classes it admits.
#[must_use]
pub fn drawn_by(specs: Specs, node: &PostedNode) -> bool {
    let Some(spec) = specs.node(node.kind.as_str()) else {
        return false;
    };
    let values = node.values.iter().all(|(key, value)| {
        spec.field(key).is_some_and(|field| {
            field
                .choices()
                .is_none_or(|choices| choices.contains(&value.as_str()))
        })
    });
    let admitted = |section: &SectionSpec, child: &PostedNode| {
        section.admits.contains(&child.kind.as_str()) && drawn_by(specs, child)
    };
    let children = node.children.iter().all(|(key, child)| {
        spec.section(key).is_some_and(|section| {
            if let Some(shaped) = section.shaped(&Locale::default(), &Seen::of_posted(Some(child)))
            {
                // NOTE: no specification governs this: our own design; a number that does not read is a finding, so only a post the form never makes is not drawn by it.
                return !matches!(
                    shaped.read(Some(child), &Pointer::root().child(key.clone())),
                    Err(ReadError::Shape(_))
                );
            }
            match (section.list, child) {
                (true, PostedChild::List(items)) => {
                    items.iter().all(|item| admitted(section, item))
                }
                (false, PostedChild::One(one)) => admitted(section, one),
                _ => false,
            }
        })
    });
    values && children
}

/// The value `node` holds for `field`, its starting value when it holds
/// none.
#[must_use]
pub fn value<'a>(node: &'a PostedNode, field: &'a FieldSpec) -> &'a str {
    node.value(field.key).unwrap_or(field.default)
}

/// Draws `node`, at `at`, in `locale` as the tree form's node of its
/// class; a node of a class the form does not draw is drawn with no field
/// and no child.
///
/// A node whose title names a text member is titled by the text's value.
///
/// # Errors
///
/// The pointer of an RM member whose post its shape does not describe,
/// which [`drawn_by`] refuses first.
pub fn draw(
    locale: &Locale,
    specs: Specs,
    node: &PostedNode,
    at: &Pointer,
) -> Result<Node, Pointer> {
    let Some(spec) = specs.node(node.kind.as_str()) else {
        return Ok(Node::new(node.kind.clone(), node.kind.as_str()));
    };
    let mut drawn = Node::new(node.kind.clone(), tr(locale, spec.label));
    let title = spec.title.and_then(|key| {
        node.value(key).or_else(|| match node.child(key) {
            Some(PostedChild::One(text)) => text.value("value"),
            _ => None,
        })
    });
    if let Some(title) = title {
        drawn = drawn.title(title);
    }
    for field in spec.fields() {
        drawn = drawn.field(control(locale, field, value(node, field)));
    }
    for section in spec.sections() {
        drawn = drawn.child(child(locale, specs, section, node, &at.child(section.key))?);
    }
    Ok(drawn)
}

/// The control of `field` holding `value`.
fn control(locale: &Locale, field: &FieldSpec, value: &str) -> TreeField {
    let owned = value.to_owned();
    let control = match field.shape {
        Shape::Line => Control::Text(owned),
        Shape::Identifier => Control::Identifier(owned),
        Shape::Number => Control::Number(owned),
        Shape::Prose => Control::Prose(owned),
        Shape::Code => Control::Code(owned),
        Shape::Check => Control::Check(value == "true"),
        Shape::Choice(options) => {
            let none = (!field.required).then(|| (String::new(), tr(locale, Msg::AuthoringNotSet)));
            Control::Choice {
                value: owned,
                options: none
                    .into_iter()
                    .chain(
                        options
                            .iter()
                            .map(|(value, words)| ((*value).to_owned(), tr(locale, *words))),
                    )
                    .collect(),
            }
        }
    };
    let drawn = TreeField::new(field.key, tr(locale, field.label), control);
    match field.help {
        Some(help) => drawn.help(tr(locale, help)),
        None => drawn,
    }
}

/// The child section `section` of `node`, at `at`, with the children it
/// holds.
fn child(
    locale: &Locale,
    specs: Specs,
    section: &SectionSpec,
    node: &PostedNode,
    at: &Pointer,
) -> Result<Child, Pointer> {
    let held = node.child(section.key);
    if let Some(shaped) = section.shaped(locale, &Seen::of_posted(held)) {
        return shaped
            .child(locale, held, at)
            .map_err(|refused| refused.pointer().clone());
    }
    let admits = section
        .admits
        .iter()
        .filter_map(|class| specs.node(class))
        .map(|spec| Admitted::new(kind(spec.class), tr(locale, spec.label)))
        .collect();
    let drawn = Section::new(
        section.key,
        tr(locale, section.label),
        tr(locale, section.empty),
    )
    .admits(admits);
    if section.list {
        let items = match held {
            Some(PostedChild::List(items)) => items
                .iter()
                .enumerate()
                .map(|(index, item)| draw(locale, specs, item, &at.index(index)))
                .collect::<Result<_, _>>()?,
            _ => Vec::new(),
        };
        Ok(Child::List(
            ChildList::new(drawn).items(items).bounds(section.min, None),
        ))
    } else {
        let slot = ChildSlot::new(drawn);
        let slot = if section.min > 0 {
            slot.required()
        } else {
            slot
        };
        Ok(Child::Slot(match held {
            Some(PostedChild::One(one)) => slot.node(draw(locale, specs, one, at)?),
            _ => slot,
        }))
    }
}
