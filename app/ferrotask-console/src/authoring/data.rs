// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of a data requirement, which a decision module and a work
//! plan's external variable both declare.
//!
//! They follow the CDS 3.0.0 draft master06 (`DATA_REQUIREMENT`,
//! `ELEMENT_BINDING`, `TIME_WINDOW` and `ORDER_KEY`). Each key is the
//! class's attribute name, so a field's pointer is its member's.

use super::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::locale::messages::Msg;

/// A member's `name`, an identifier.
pub const NAME: FieldSpec = FieldSpec::required(
    "name",
    Msg::AuthoringFieldName,
    Shape::Identifier,
    Encoding::Text,
);

/// An ISO 8601 duration at `key`, labelled `label`.
#[must_use]
pub const fn duration(key: &'static str, label: Msg) -> FieldSpec {
    FieldSpec::optional(
        key,
        label,
        Shape::Identifier,
        Encoding::Wrapped("Iso8601_duration"),
    )
    .help(Msg::AuthoringFieldDurationHelp)
}

/// The data requirements of a module or an external variable.
pub const DATA_REQUIREMENTS: SectionSpec = SectionSpec::list(
    "data_requirements",
    (
        Msg::AuthoringSectionDataRequirements,
        Msg::AuthoringEmptyDataRequirements,
    ),
    &["DATA_REQUIREMENT"],
    0,
);

/// `DATA_REQUIREMENT`.
pub static DATA_REQUIREMENT: NodeSpec = NodeSpec {
    class: "DATA_REQUIREMENT",
    label: Msg::AuthoringKindDataRequirement,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::required(
                "archetype_id",
                Msg::AuthoringFieldArchetypeId,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "template_id",
                Msg::AuthoringFieldTemplateId,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "selection",
                Msg::AuthoringFieldSelection,
                Shape::Code,
                Encoding::Lines,
            )
            .help(Msg::AuthoringFieldLinesHelp),
            duration("currency", Msg::AuthoringFieldCurrency),
            FieldSpec::required(
                "cardinality",
                Msg::AuthoringFieldCardinality,
                Shape::Choice(&[
                    ("one", Msg::AuthoringCardinalityOne),
                    ("many", Msg::AuthoringCardinalityMany),
                ]),
                Encoding::Text,
            )
            .starting("one"),
            FieldSpec::optional(
                "reduction",
                Msg::AuthoringFieldReduction,
                Shape::Choice(&[
                    ("latest", Msg::AuthoringReductionLatest),
                    ("earliest", Msg::AuthoringReductionEarliest),
                    ("first", Msg::AuthoringReductionFirst),
                ]),
                Encoding::Text,
            ),
        ],
        sections: &[
            SectionSpec::list(
                "elements",
                (Msg::AuthoringSectionElements, Msg::AuthoringEmptyElements),
                &["ELEMENT_BINDING"],
                1,
            ),
            SectionSpec::member(
                "window",
                (Msg::AuthoringSectionWindow, Msg::AuthoringEmptyWindow),
                &["TIME_WINDOW"],
                false,
            ),
            SectionSpec::list(
                "order",
                (Msg::AuthoringSectionOrder, Msg::AuthoringEmptyOrder),
                &["ORDER_KEY"],
                0,
            ),
        ],
    }],
};

/// `ELEMENT_BINDING`.
pub static ELEMENT_BINDING: NodeSpec = NodeSpec {
    class: "ELEMENT_BINDING",
    label: Msg::AuthoringKindElementBinding,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::required("path", Msg::AuthoringFieldPath, Shape::Code, Encoding::Text),
            FieldSpec::required(
                "rm_type",
                Msg::AuthoringFieldRmType,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// `TIME_WINDOW`.
pub static TIME_WINDOW: NodeSpec = NodeSpec {
    class: "TIME_WINDOW",
    label: Msg::AuthoringKindTimeWindow,
    title: None,
    parts: &[&Part {
        fields: &[
            FieldSpec::optional(
                "anchor_path",
                Msg::AuthoringFieldAnchorPath,
                Shape::Code,
                Encoding::Text,
            ),
            duration("start_offset", Msg::AuthoringFieldStartOffset),
            duration("end_offset", Msg::AuthoringFieldEndOffset),
        ],
        sections: &[],
    }],
};

/// `ORDER_KEY`.
pub static ORDER_KEY: NodeSpec = NodeSpec {
    class: "ORDER_KEY",
    label: Msg::AuthoringKindOrderKey,
    title: Some("element"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "element",
                Msg::AuthoringFieldElement,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "descending",
                Msg::AuthoringFieldDescending,
                Shape::Choice(super::spec::FLAG),
                Encoding::Flag,
            ),
        ],
        sections: &[],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &DATA_REQUIREMENT,
    &ELEMENT_BINDING,
    &TIME_WINDOW,
    &ORDER_KEY,
];
