// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of a decision module's terminology.
//!
//! They follow the CDS 3.0.0 draft master07: `MODULE_TERMINOLOGY`, its
//! `TERM_SET`s of `TERM`s, and the code systems, value sets and codes it
//! names (`CODE_SYSTEM_REF`, `VALUE_SET_REF` and `CODE_REF`).

use super::{list, names};
use crate::authoring::data::NAME;
use crate::authoring::plans::DESCRIPTION;
use crate::authoring::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::locale::messages::Msg;

/// An optional `version`.
const VERSION: FieldSpec = FieldSpec::optional(
    "version",
    Msg::AuthoringFieldVersion,
    Shape::Identifier,
    Encoding::Text,
);

/// `MODULE_TERMINOLOGY`.
static MODULE_TERMINOLOGY: NodeSpec = NodeSpec {
    class: "MODULE_TERMINOLOGY",
    label: Msg::AuthoringKindTerminology,
    title: None,
    parts: &[&Part {
        fields: &[],
        sections: &[
            SectionSpec::list(
                "term_definitions",
                (Msg::AuthoringSectionTermSets, Msg::AuthoringEmptyTermSets),
                &["TERM_SET"],
                1,
            ),
            list(
                "code_systems",
                Msg::AuthoringSectionCodeSystems,
                &["CODE_SYSTEM_REF"],
            ),
            list(
                "value_sets",
                Msg::AuthoringSectionValueSets,
                &["VALUE_SET_REF"],
            ),
            list("codes", Msg::AuthoringSectionCodes, &["CODE_REF"]),
        ],
    }],
};

/// `TERM_SET`.
static TERM_SET: NodeSpec = NodeSpec {
    class: "TERM_SET",
    label: Msg::AuthoringKindTermSet,
    title: Some("language"),
    parts: &[&Part {
        fields: &[
            FieldSpec::identifier("language", Msg::AuthoringFieldLanguage)
                .help(Msg::AuthoringFieldLanguageHelp)
                .starting("en"),
        ],
        sections: &[SectionSpec::list(
            "terms",
            (Msg::AuthoringSectionTerms, Msg::AuthoringEmptyTerms),
            &["TERM"],
            1,
        )],
    }],
};

/// `TERM`.
static TERM: NodeSpec = NodeSpec {
    class: "TERM",
    label: Msg::AuthoringKindTerm,
    title: Some("code"),
    parts: &[&Part {
        fields: &[
            FieldSpec::identifier("code", Msg::AuthoringFieldCode),
            FieldSpec::required("text", Msg::AuthoringFieldText, Shape::Line, Encoding::Text),
            DESCRIPTION,
        ],
        sections: &[],
    }],
};

/// `CODE_SYSTEM_REF`.
static CODE_SYSTEM_REF: NodeSpec = NodeSpec {
    class: "CODE_SYSTEM_REF",
    label: Msg::AuthoringKindCodeSystemRef,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::identifier("system", Msg::AuthoringFieldSystem),
            VERSION,
            names("openehr_ids", Msg::AuthoringFieldOpenehrIds),
        ],
        sections: &[],
    }],
};

/// `VALUE_SET_REF`.
static VALUE_SET_REF: NodeSpec = NodeSpec {
    class: "VALUE_SET_REF",
    label: Msg::AuthoringKindValueSetRef,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::identifier("url", Msg::AuthoringFieldUri),
            VERSION,
        ],
        sections: &[],
    }],
};

/// `CODE_REF`.
static CODE_REF: NodeSpec = NodeSpec {
    class: "CODE_REF",
    label: Msg::AuthoringKindCodeRef,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::identifier("system", Msg::AuthoringFieldSystem),
            FieldSpec::identifier("code", Msg::AuthoringFieldCode),
            FieldSpec::optional(
                "display",
                Msg::AuthoringFieldDisplay,
                Shape::Line,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &MODULE_TERMINOLOGY,
    &TERM_SET,
    &TERM,
    &CODE_SYSTEM_REF,
    &VALUE_SET_REF,
    &CODE_REF,
];
