// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of the BASE resource package every definition inherits.
//!
//! A work plan, a task definition and a decision module inherit BASE
//! `AUTHORED_RESOURCE` (PROC 2.0.0 draft, "Archetypes and templates of
//! definitions"; CDS 3.0.0 draft master12, "JSON form"), so each form draws
//! its members, its description, translations and annotations. Each key is
//! the class's attribute name, so a field's pointer is its member's. The
//! authorship and the lifecycle state of the description are the console's
//! to write (`crate::authoring`).
//!
//! A `Hash<String, V>` the drafts write as a JSON object is a keyed list
//! whose entries are nodes of the hash's own type, such as
//! `Hash<String,String>`, each holding its key and its value.

use super::spec::{Encoding, FLAG, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::locale::messages::Msg;

/// The entry kind of a `Hash<String,String>`.
pub const TEXTS: &str = "Hash<String,String>";

/// The entry kind of a `Hash<String,Hash<String,String>>`.
const TABLES: &str = "Hash<String,Hash<String,String>>";

/// The entry kind of `RESOURCE_ANNOTATIONS.documentation`, a
/// `Hash<String,Hash<String,Hash<String,String>>>`.
const DOCUMENTATION: &str = "Hash<String,Hash<String,Hash<String,String>>>";

/// An entry's `key`.
const KEY: FieldSpec =
    FieldSpec::required("key", Msg::AuthoringFieldKey, Shape::Line, Encoding::Text);

/// The `Hash<String,String>` at `key`, labelled `label`, which must hold
/// an entry when `required`.
const fn texts(key: &'static str, label: Msg, required: bool) -> SectionSpec {
    SectionSpec::hash(key, (label, Msg::AuthoringEmptyEntries), &[TEXTS], required)
}

/// The `Terminology_code` of a language at `key`, which the draft requires,
/// drawn with every member of its BASE class (CDS 3.0.0 draft master12,
/// "Terminology codes").
const fn language(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::member(
        key,
        (label, Msg::AuthoringEmptyLanguage),
        &["Terminology_code"],
        true,
    )
}

/// The member of a resource that holds its original language.
pub const ORIGINAL_LANGUAGE: &str = "original_language";

/// BASE `AUTHORED_RESOURCE`, of which the description's authors and
/// lifecycle state are the console's to write.
pub static AUTHORED_RESOURCE: Part = Part {
    fields: &[
        FieldSpec::optional(
            "uid",
            Msg::AuthoringFieldUid,
            Shape::Identifier,
            Encoding::Wrapped("UUID"),
        )
        .help(Msg::AuthoringFieldUidHelp),
        FieldSpec::optional(
            "is_controlled",
            Msg::AuthoringFieldIsControlled,
            Shape::Choice(FLAG),
            Encoding::Flag,
        ),
    ],
    sections: &[
        language(ORIGINAL_LANGUAGE, Msg::AuthoringFieldOriginalLanguage),
        SectionSpec::member(
            "description",
            (
                Msg::AuthoringSectionDescription,
                Msg::AuthoringEmptyDescription,
            ),
            &["RESOURCE_DESCRIPTION"],
            false,
        ),
        SectionSpec::member(
            "annotations",
            (
                Msg::AuthoringSectionAnnotations,
                Msg::AuthoringEmptyAnnotations,
            ),
            &["RESOURCE_ANNOTATIONS"],
            false,
        ),
        // NOTE: PROC 2.0.0 draft, "Serialisation": `translations` is a JSON array of its values, each carrying its key in its own `language`.
        SectionSpec::list(
            "translations",
            (
                Msg::AuthoringSectionTranslations,
                Msg::AuthoringEmptyTranslations,
            ),
            &["TRANSLATION_DETAILS"],
            0,
        ),
    ],
};

/// BASE `RESOURCE_DESCRIPTION`; the console writes its `original_author`,
/// `other_contributors` and `lifecycle_state`, and its `parent_resource`
/// is never serialised (PROC 2.0.0 draft, "Serialisation").
pub static RESOURCE_DESCRIPTION: NodeSpec = NodeSpec {
    class: "RESOURCE_DESCRIPTION",
    label: Msg::AuthoringKindDescription,
    title: Some("title"),
    parts: &[&Part {
        fields: &[
            FieldSpec::optional(
                "title",
                Msg::AuthoringFieldTitle,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "original_namespace",
                Msg::AuthoringFieldOriginalNamespace,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "original_publisher",
                Msg::AuthoringFieldOriginalPublisher,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "custodian_namespace",
                Msg::AuthoringFieldCustodianNamespace,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "custodian_organisation",
                Msg::AuthoringFieldCustodianOrganisation,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "copyright",
                Msg::AuthoringFieldCopyright,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "licence",
                Msg::AuthoringFieldLicence,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "resource_package_uri",
                Msg::AuthoringFieldResourcePackageUri,
                Shape::Line,
                Encoding::Text,
            ),
        ],
        sections: &[
            // NOTE: PROC 2.0.0 draft, "Serialisation": `details` is a JSON array of its values, each carrying its key in its own `language`.
            SectionSpec::list(
                "details",
                (Msg::AuthoringSectionDetails, Msg::AuthoringEmptyDetails),
                &["RESOURCE_DESCRIPTION_ITEM"],
                0,
            ),
            texts(
                "ip_acknowledgements",
                Msg::AuthoringSectionIpAcknowledgements,
                false,
            ),
            texts("references", Msg::AuthoringSectionReferences, false),
            texts(
                "conversion_details",
                Msg::AuthoringSectionConversionDetails,
                false,
            ),
            texts("other_details", Msg::AuthoringSectionOtherDetails, false),
        ],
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
            FieldSpec::optional(
                "keywords",
                Msg::AuthoringFieldKeywords,
                Shape::Prose,
                Encoding::Lines,
            ),
        ],
        sections: &[
            language("language", Msg::AuthoringFieldLanguage),
            texts(
                "original_resource_uri",
                Msg::AuthoringSectionOriginalResourceUri,
                false,
            ),
            texts("other_details", Msg::AuthoringSectionOtherDetails, false),
        ],
    }],
};

/// BASE `TRANSLATION_DETAILS`.
pub static TRANSLATION_DETAILS: NodeSpec = NodeSpec {
    class: "TRANSLATION_DETAILS",
    label: Msg::AuthoringKindTranslation,
    title: None,
    parts: &[&Part {
        fields: &[
            FieldSpec::optional(
                "accreditation",
                Msg::AuthoringFieldAccreditation,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "version_last_translated",
                Msg::AuthoringFieldVersionLastTranslated,
                Shape::Line,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "other_contributors",
                Msg::AuthoringFieldOtherContributors,
                Shape::Prose,
                Encoding::Lines,
            ),
        ],
        sections: &[
            language("language", Msg::AuthoringFieldLanguage),
            texts("author", Msg::AuthoringSectionAuthor, true),
            texts("other_details", Msg::AuthoringSectionOtherDetails, false),
        ],
    }],
};

/// BASE `RESOURCE_ANNOTATIONS`: texts by tag, by path, by language.
pub static RESOURCE_ANNOTATIONS: NodeSpec = NodeSpec {
    class: "RESOURCE_ANNOTATIONS",
    label: Msg::AuthoringKindAnnotations,
    title: None,
    parts: &[&Part {
        fields: &[],
        sections: &[SectionSpec::hash(
            "documentation",
            (
                Msg::AuthoringSectionDocumentation,
                Msg::AuthoringEmptyEntries,
            ),
            &[DOCUMENTATION],
            true,
        )],
    }],
};

/// An entry of a `Hash<String,String>`: its key and its text.
static TEXT_ENTRY: NodeSpec = NodeSpec {
    class: TEXTS,
    label: Msg::AuthoringKindEntry,
    title: Some("key"),
    parts: &[&Part {
        fields: &[
            KEY,
            FieldSpec::required(
                "value",
                Msg::AuthoringFieldValue,
                Shape::Line,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// An entry of a `Hash<String,Hash<String,String>>`: its key and its texts.
static TABLE_ENTRY: NodeSpec = NodeSpec {
    class: TABLES,
    label: Msg::AuthoringKindEntryTable,
    title: Some("key"),
    parts: &[&Part {
        fields: &[KEY],
        sections: &[texts("value", Msg::AuthoringSectionEntries, false)],
    }],
};

/// An entry of `RESOURCE_ANNOTATIONS.documentation`: a language and its
/// annotations by path.
static DOCUMENTATION_ENTRY: NodeSpec = NodeSpec {
    class: DOCUMENTATION,
    label: Msg::AuthoringKindEntryLanguage,
    title: Some("key"),
    parts: &[&Part {
        fields: &[KEY],
        sections: &[SectionSpec::hash(
            "value",
            (Msg::AuthoringSectionEntries, Msg::AuthoringEmptyEntries),
            &[TABLES],
            false,
        )],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &RESOURCE_DESCRIPTION,
    &RESOURCE_DESCRIPTION_ITEM,
    &TRANSLATION_DETAILS,
    &RESOURCE_ANNOTATIONS,
    &TEXT_ENTRY,
    &TABLE_ENTRY,
    &DOCUMENTATION_ENTRY,
];
