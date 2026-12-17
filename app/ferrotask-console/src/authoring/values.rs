// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of the BASE and RM classes both drafts' definitions hold.
//!
//! The resource description (BASE `RESOURCE_DESCRIPTION`), coded and plain
//! texts and URIs (RM `DV_CODED_TEXT`, `DV_TEXT`, `DV_URI`), a party
//! reference (BASE `PARTY_REF`), a periodic schedule (RM
//! `DV_PERIODIC_TIME_SPECIFICATION`) and archetype details (RM
//! `ARCHETYPED`). Each key is the class's attribute name, so a field's
//! pointer is its member's. The authorship and the lifecycle state of the
//! description are the console's to write (`crate::authoring`).

use super::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::locale::messages::Msg;

/// A `value` held as text.
const VALUE: FieldSpec = FieldSpec::required(
    "value",
    Msg::AuthoringFieldValue,
    Shape::Line,
    Encoding::Text,
);

/// An `AUTHORED_RESOURCE`'s `description`.
pub const DESCRIPTION_SECTION: SectionSpec = SectionSpec::member(
    "description",
    (
        Msg::AuthoringSectionDescription,
        Msg::AuthoringEmptyDescription,
    ),
    &["RESOURCE_DESCRIPTION"],
    false,
);

/// BASE `RESOURCE_DESCRIPTION`, of which the form draws the details by
/// language; the console writes its authors and its lifecycle state.
pub static RESOURCE_DESCRIPTION: NodeSpec = NodeSpec {
    class: "RESOURCE_DESCRIPTION",
    label: Msg::AuthoringKindDescription,
    title: None,
    parts: &[&Part {
        fields: &[],
        sections: &[SectionSpec::list(
            "details",
            (Msg::AuthoringSectionDetails, Msg::AuthoringEmptyDetails),
            &["RESOURCE_DESCRIPTION_ITEM"],
            0,
        )],
    }],
};

/// BASE `RESOURCE_DESCRIPTION_ITEM`.
pub static RESOURCE_DESCRIPTION_ITEM: NodeSpec = NodeSpec {
    class: "RESOURCE_DESCRIPTION_ITEM",
    label: Msg::AuthoringKindDescriptionItem,
    title: None,
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "language",
                Msg::AuthoringFieldLanguage,
                Shape::Identifier,
                Encoding::Language,
            )
            .help(Msg::AuthoringFieldLanguageHelp)
            .starting("en"),
            FieldSpec::required(
                "purpose",
                Msg::AuthoringFieldPurpose,
                Shape::Prose,
                Encoding::Text,
            ),
            FieldSpec::optional("use", Msg::AuthoringFieldUse, Shape::Prose, Encoding::Text),
            FieldSpec::optional(
                "misuse",
                Msg::AuthoringFieldMisuse,
                Shape::Prose,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// RM `DV_TEXT`, an item of a list of texts.
pub static DV_TEXT: NodeSpec = NodeSpec {
    class: "DV_TEXT",
    label: Msg::AuthoringKindText,
    title: Some("value"),
    parts: &[&Part {
        fields: &[VALUE],
        sections: &[],
    }],
};

/// RM `DV_URI`, an item of a list of references.
pub static DV_URI: NodeSpec = NodeSpec {
    class: "DV_URI",
    label: Msg::AuthoringKindUri,
    title: Some("value"),
    parts: &[&Part {
        fields: &[VALUE],
        sections: &[],
    }],
};

/// RM `DV_CODED_TEXT`.
pub static DV_CODED_TEXT: NodeSpec = NodeSpec {
    class: "DV_CODED_TEXT",
    label: Msg::AuthoringKindCodedText,
    title: Some("value"),
    parts: &[&Part {
        fields: &[VALUE],
        sections: &[SectionSpec::member(
            "defining_code",
            (Msg::AuthoringSectionDefiningCode, Msg::AuthoringEmptyCode),
            &["CODE_PHRASE"],
            true,
        )],
    }],
};

/// RM `CODE_PHRASE`.
pub static CODE_PHRASE: NodeSpec = NodeSpec {
    class: "CODE_PHRASE",
    label: Msg::AuthoringKindCodePhrase,
    title: Some("code_string"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "terminology_id",
                Msg::AuthoringFieldTerminologyId,
                Shape::Identifier,
                Encoding::Wrapped("TERMINOLOGY_ID"),
            ),
            FieldSpec::required(
                "code_string",
                Msg::AuthoringFieldCode,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// BASE `PARTY_REF`.
pub static PARTY_REF: NodeSpec = NodeSpec {
    class: "PARTY_REF",
    label: Msg::AuthoringKindPartyRef,
    title: None,
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "namespace",
                Msg::AuthoringFieldNamespace,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "type",
                Msg::AuthoringFieldType,
                Shape::Identifier,
                Encoding::Text,
            )
            .starting("ORGANISATION"),
        ],
        sections: &[SectionSpec::member(
            "id",
            (Msg::AuthoringSectionObjectId, Msg::AuthoringEmptyObjectId),
            &["HIER_OBJECT_ID", "GENERIC_ID"],
            true,
        )],
    }],
};

/// BASE `HIER_OBJECT_ID`.
pub static HIER_OBJECT_ID: NodeSpec = NodeSpec {
    class: "HIER_OBJECT_ID",
    label: Msg::AuthoringKindHierObjectId,
    title: Some("value"),
    parts: &[&Part {
        fields: &[FieldSpec::required(
            "value",
            Msg::AuthoringFieldValue,
            Shape::Identifier,
            Encoding::Text,
        )],
        sections: &[],
    }],
};

/// BASE `GENERIC_ID`.
pub static GENERIC_ID: NodeSpec = NodeSpec {
    class: "GENERIC_ID",
    label: Msg::AuthoringKindGenericId,
    title: Some("value"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "value",
                Msg::AuthoringFieldValue,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "scheme",
                Msg::AuthoringFieldScheme,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// RM `DV_PERIODIC_TIME_SPECIFICATION`.
pub static DV_PERIODIC_TIME_SPECIFICATION: NodeSpec = NodeSpec {
    class: "DV_PERIODIC_TIME_SPECIFICATION",
    label: Msg::AuthoringKindSchedule,
    title: None,
    parts: &[&Part {
        fields: &[],
        sections: &[SectionSpec::member(
            "value",
            (
                Msg::AuthoringSectionScheduleValue,
                Msg::AuthoringEmptyScheduleValue,
            ),
            &["DV_PARSABLE"],
            true,
        )],
    }],
};

/// RM `DV_PARSABLE`, the schedule in its formalism.
pub static DV_PARSABLE: NodeSpec = NodeSpec {
    class: "DV_PARSABLE",
    label: Msg::AuthoringKindParsable,
    title: Some("value"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "value",
                Msg::AuthoringFieldValue,
                Shape::Code,
                Encoding::Text,
            ),
            FieldSpec::required(
                "formalism",
                Msg::AuthoringFieldFormalism,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// RM `ARCHETYPED`.
pub static ARCHETYPED: NodeSpec = NodeSpec {
    class: "ARCHETYPED",
    label: Msg::AuthoringKindArchetyped,
    title: None,
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "archetype_id",
                Msg::AuthoringFieldArchetypeId,
                Shape::Identifier,
                Encoding::Wrapped("ARCHETYPE_ID"),
            ),
            FieldSpec::optional(
                "template_id",
                Msg::AuthoringFieldTemplateId,
                Shape::Identifier,
                Encoding::Wrapped("TEMPLATE_ID"),
            ),
            FieldSpec::required(
                "rm_version",
                Msg::AuthoringFieldRmVersion,
                Shape::Identifier,
                Encoding::Text,
            )
            .starting("1.2.0"),
        ],
        sections: &[],
    }],
};

/// An `archetype_details`, the archetype a definition conforms to.
pub const ARCHETYPE_DETAILS: SectionSpec = SectionSpec::member(
    "archetype_details",
    (
        Msg::AuthoringSectionArchetypeDetails,
        Msg::AuthoringEmptyArchetypeDetails,
    ),
    &["ARCHETYPED"],
    false,
);

/// A list of coded texts at `key`, labelled `label`.
#[must_use]
pub const fn coded_list(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::list(
        key,
        (label, Msg::AuthoringEmptyCodes),
        &["DV_CODED_TEXT"],
        0,
    )
}

/// One coded text at `key`, labelled `label`, which must hold one when
/// `required`.
#[must_use]
pub const fn coded(key: &'static str, label: Msg, required: bool) -> SectionSpec {
    SectionSpec::member(
        key,
        (label, Msg::AuthoringEmptyCode),
        &["DV_CODED_TEXT"],
        required,
    )
}

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &RESOURCE_DESCRIPTION,
    &RESOURCE_DESCRIPTION_ITEM,
    &DV_TEXT,
    &DV_URI,
    &DV_CODED_TEXT,
    &CODE_PHRASE,
    &PARTY_REF,
    &HIER_OBJECT_ID,
    &GENERIC_ID,
    &DV_PERIODIC_TIME_SPECIFICATION,
    &DV_PARSABLE,
    &ARCHETYPED,
];
