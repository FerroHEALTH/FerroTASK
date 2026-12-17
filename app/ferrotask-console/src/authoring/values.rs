// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The members of both drafts' definitions that hold RM and BASE objects,
//! and the value kinds a value of type `Any` takes.
//!
//! An RM or BASE member is a shaped member of its type
//! (`crate::authoring::rm`); each key is the attribute's name, so a
//! field's pointer is its member's.

use super::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::locale::messages::Msg;

/// The section of the RM attribute `key` holding objects of `class`,
/// labelled by the attribute's words.
const fn located(key: &'static str, label: Msg, class: &'static str, list: bool) -> SectionSpec {
    let empty = if list {
        Msg::AuthoringEmptyList
    } else {
        Msg::AuthoringEmptyMember
    };
    SectionSpec::rm(key, (label, empty), class, (list, 0))
}

/// A `LOCATABLE`'s `name`, a `DV_TEXT` or a `DV_CODED_TEXT`.
pub const NAME: SectionSpec = SectionSpec::rm(
    "name",
    (Msg::AuthoringFieldName, Msg::AuthoringEmptyMember),
    "DV_TEXT",
    (false, 1),
);

/// A `LOCATABLE`'s `uid`.
pub const UID: SectionSpec = located("uid", Msg::AuthoringRmMemberUid, "UID_BASED_ID", false);

/// A `LOCATABLE`'s `links`.
pub const LINKS: SectionSpec = located("links", Msg::AuthoringRmMemberLinks, "LINK", true);

/// An `archetype_details`, the archetype a node conforms to.
pub const ARCHETYPE_DETAILS: SectionSpec = located(
    "archetype_details",
    Msg::AuthoringSectionArchetypeDetails,
    "ARCHETYPED",
    false,
);

/// A `LOCATABLE`'s `feeder_audit`.
pub const FEEDER_AUDIT: SectionSpec = located(
    "feeder_audit",
    Msg::AuthoringRmMemberFeederAudit,
    "FEEDER_AUDIT",
    false,
);

/// A text at `key`, labelled `label`, which must hold one when `required`.
#[must_use]
pub const fn text(key: &'static str, label: Msg, required: bool) -> SectionSpec {
    SectionSpec::rm(
        key,
        (label, Msg::AuthoringEmptyMember),
        "DV_TEXT",
        (false, if required { 1 } else { 0 }),
    )
}

/// A list of texts at `key`, labelled `label`.
#[must_use]
pub const fn texts(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::rm(key, (label, Msg::AuthoringEmptyTexts), "DV_TEXT", (true, 0))
}

/// A list of coded texts at `key`, labelled `label`.
#[must_use]
pub const fn coded_list(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::rm(
        key,
        (label, Msg::AuthoringEmptyCodes),
        "DV_CODED_TEXT",
        (true, 0),
    )
}

/// One coded text at `key`, labelled `label`, which must hold one when
/// `required`.
#[must_use]
pub const fn coded(key: &'static str, label: Msg, required: bool) -> SectionSpec {
    SectionSpec::rm(
        key,
        (label, Msg::AuthoringEmptyCode),
        "DV_CODED_TEXT",
        (false, if required { 1 } else { 0 }),
    )
}

/// The value kinds whose JSON is their value alone, with no `_type`.
///
/// Booleans, integers, reals and strings are JSON literals (CDS 3.0.0 draft
/// master12, "JSON form").
pub const BARE: &[&str] = &["Boolean", "Integer", "Real", "String"];

/// Every kind a value of type `Any` takes in the forms, the one a new
/// place holds first.
pub const VALUE_KINDS: &[&str] = &[
    "Integer",
    "Real",
    "Boolean",
    "String",
    "Terminology_code",
    "Iso8601_date",
    "Iso8601_date_time",
    "Iso8601_time",
    "Iso8601_duration",
    RM_VALUE,
];

/// The kind of an RM data value used as a value of type `Any`.
pub const RM_VALUE: &str = "DATA_VALUE";

/// An RM data value used as a value of type `Any`.
///
/// It is one shaped member written in place, with its `_type` (CDS 3.0.0
/// draft master10, `OUTPUT_VALUE.value`: "the value in the canonical JSON
/// of its type, with `_type`").
pub static DATA_VALUE: NodeSpec = NodeSpec {
    class: RM_VALUE,
    label: Msg::AuthoringKindDataValue,
    title: None,
    parts: &[&Part {
        fields: &[],
        sections: &[SectionSpec::rm(
            "value",
            (Msg::AuthoringSectionValue, Msg::AuthoringEmptyMember),
            RM_VALUE,
            (false, 1),
        )],
    }],
};

/// A value kind `class`, labelled `label`, holding its text in `value`.
macro_rules! valued {
    ($name:ident, $class:literal, $label:ident, $field:expr) => {
        #[doc = concat!("The value kind `", $class, "`.")]
        pub static $name: NodeSpec = NodeSpec {
            class: $class,
            label: Msg::$label,
            title: Some("value"),
            parts: &[&Part {
                fields: &[$field],
                sections: &[],
            }],
        };
    };
}

valued!(
    BOOLEAN,
    "Boolean",
    AuthoringKindBoolean,
    FieldSpec::required(
        "value",
        Msg::AuthoringFieldValue,
        Shape::Check,
        Encoding::Flag
    )
    .starting("false")
);
valued!(
    INTEGER,
    "Integer",
    AuthoringKindInteger,
    FieldSpec::required(
        "value",
        Msg::AuthoringFieldValue,
        Shape::Number,
        Encoding::Integer
    )
);
valued!(
    REAL,
    "Real",
    AuthoringKindReal,
    FieldSpec::required(
        "value",
        Msg::AuthoringFieldValue,
        Shape::Number,
        Encoding::Real
    )
);
valued!(
    STRING,
    "String",
    AuthoringKindString,
    FieldSpec::required(
        "value",
        Msg::AuthoringFieldValue,
        Shape::Line,
        Encoding::Text
    )
);
valued!(
    ISO8601_DATE,
    "Iso8601_date",
    AuthoringKindDate,
    FieldSpec::identifier("value", Msg::AuthoringFieldValue).help(Msg::AuthoringFieldDateHelp)
);
valued!(
    ISO8601_DATE_TIME,
    "Iso8601_date_time",
    AuthoringKindDateTime,
    FieldSpec::identifier("value", Msg::AuthoringFieldValue).help(Msg::AuthoringFieldDateTimeHelp)
);
valued!(
    ISO8601_TIME,
    "Iso8601_time",
    AuthoringKindTime,
    FieldSpec::identifier("value", Msg::AuthoringFieldValue).help(Msg::AuthoringFieldTimeHelp)
);
valued!(
    ISO8601_DURATION,
    "Iso8601_duration",
    AuthoringKindDuration,
    FieldSpec::identifier("value", Msg::AuthoringFieldValue).help(Msg::AuthoringFieldDurationHelp)
);

/// BASE `Terminology_code`, a coded value.
pub static TERMINOLOGY_CODE: NodeSpec = NodeSpec {
    class: "Terminology_code",
    label: Msg::AuthoringKindTerminologyCode,
    title: Some("code_string"),
    parts: &[&Part {
        fields: &[
            FieldSpec::identifier("terminology_id", Msg::AuthoringFieldTerminologyId),
            FieldSpec::optional(
                "terminology_version",
                Msg::AuthoringFieldTerminologyVersion,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::identifier("code_string", Msg::AuthoringFieldCode),
            FieldSpec::optional(
                "uri",
                Msg::AuthoringFieldUri,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// Every value kind.
pub const VALUES: &[&NodeSpec] = &[
    &BOOLEAN,
    &INTEGER,
    &REAL,
    &STRING,
    &TERMINOLOGY_CODE,
    &ISO8601_DATE,
    &ISO8601_DATE_TIME,
    &ISO8601_TIME,
    &ISO8601_DURATION,
    &DATA_VALUE,
];
