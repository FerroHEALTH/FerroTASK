// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of a definition's context and what reads and writes it (PROC
//! 2.0.0 draft, "Definition model"): `CONTEXT_EXPRESSION`, the context
//! variables, the calls and their `PARAMETER_MAPPING`s.

use super::{DESCRIPTION, choice, flag};
use crate::authoring::data::{DATA_REQUIREMENTS, duration};
use crate::authoring::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::locale::messages::Msg;

/// Every concrete `CONTEXT_VARIABLE`.
pub const VARIABLES: &[&str] = &["LOCAL_VARIABLE", "PARAMETER_VARIABLE", "EXTERNAL_VARIABLE"];

/// Every concrete `CALL`.
pub const CALLS: &[&str] = &["DECISION_CALL", "QUERY_CALL", "SYSTEM_CALL"];

/// A `CONTEXT_EXPRESSION` at `key`, labelled `label`.
#[must_use]
pub const fn expression(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::member(
        key,
        (label, Msg::AuthoringEmptyExpression),
        &["CONTEXT_EXPRESSION"],
        false,
    )
}

/// A list of `CONTEXT_EXPRESSION`s at `key`, labelled `label`.
#[must_use]
pub const fn expressions(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::list(
        key,
        (label, Msg::AuthoringEmptyExpressions),
        &["CONTEXT_EXPRESSION"],
        0,
    )
}

/// A list of `PARAMETER_MAPPING`s at `key`, labelled `label`.
#[must_use]
pub const fn mappings(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::list(
        key,
        (label, Msg::AuthoringEmptyMappings),
        &["PARAMETER_MAPPING"],
        0,
    )
}

/// `CONTEXT_EXPRESSION`.
static CONTEXT_EXPRESSION: NodeSpec = NodeSpec {
    class: "CONTEXT_EXPRESSION",
    label: Msg::AuthoringKindExpression,
    title: Some("expression"),
    parts: &[&Part {
        fields: &[
            FieldSpec::optional(
                "expression",
                Msg::AuthoringFieldExpression,
                Shape::Code,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "library_ref",
                Msg::AuthoringFieldLibraryRef,
                Shape::Identifier,
                Encoding::Wrapped("MODULE_ID"),
            ),
            FieldSpec::optional(
                "expression_name",
                Msg::AuthoringFieldExpressionName,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "type",
                Msg::AuthoringFieldType,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// `CONTEXT_VARIABLE`.
static CONTEXT_VARIABLE: Part = Part {
    fields: &[
        FieldSpec::required(
            "name",
            Msg::AuthoringFieldName,
            Shape::Identifier,
            Encoding::Text,
        ),
        FieldSpec::required(
            "type",
            Msg::AuthoringFieldType,
            Shape::Identifier,
            Encoding::Text,
        ),
        DESCRIPTION,
        flag("patient_derived", Msg::AuthoringFieldPatientDerived),
    ],
    sections: &[],
};

/// `LOCAL_VARIABLE`.
static LOCAL_VARIABLE: NodeSpec = NodeSpec {
    class: "LOCAL_VARIABLE",
    label: Msg::AuthoringKindLocalVariable,
    title: Some("name"),
    parts: &[
        &CONTEXT_VARIABLE,
        &Part {
            fields: &[],
            sections: &[expression("initial", Msg::AuthoringSectionInitial)],
        },
    ],
};

/// `PARAMETER_VARIABLE`.
static PARAMETER_VARIABLE: NodeSpec = NodeSpec {
    class: "PARAMETER_VARIABLE",
    label: Msg::AuthoringKindParameterVariable,
    title: Some("name"),
    parts: &[
        &CONTEXT_VARIABLE,
        &Part {
            fields: &[flag("is_mandatory", Msg::AuthoringFieldIsMandatory)],
            sections: &[expression("default", Msg::AuthoringSectionDefault)],
        },
    ],
};

/// `EXTERNAL_VARIABLE`.
static EXTERNAL_VARIABLE: NodeSpec = NodeSpec {
    class: "EXTERNAL_VARIABLE",
    label: Msg::AuthoringKindExternalVariable,
    title: Some("name"),
    parts: &[
        &CONTEXT_VARIABLE,
        &Part {
            fields: &[
                FieldSpec::required(
                    "output",
                    Msg::AuthoringFieldOutput,
                    Shape::Identifier,
                    Encoding::Text,
                ),
                choice(
                    "refresh",
                    Msg::AuthoringFieldRefresh,
                    &[
                        ("on_activation", Msg::AuthoringRefreshOnActivation),
                        ("on_use", Msg::AuthoringRefreshOnUse),
                        ("on_change", Msg::AuthoringRefreshOnChange),
                    ],
                ),
                duration("max_read_age", Msg::AuthoringFieldMaxReadAge),
            ],
            sections: &[
                SectionSpec::member(
                    "populating_call",
                    (Msg::AuthoringSectionPopulatingCall, Msg::AuthoringEmptyCall),
                    CALLS,
                    true,
                ),
                DATA_REQUIREMENTS,
            ],
        },
    ],
};

/// `CALL`.
static CALL: Part = Part {
    fields: &[],
    sections: &[
        mappings("input_map", Msg::AuthoringSectionInputMap),
        mappings("output_map", Msg::AuthoringSectionOutputMap),
    ],
};

/// `DECISION_CALL`.
static DECISION_CALL: NodeSpec = NodeSpec {
    class: "DECISION_CALL",
    label: Msg::AuthoringKindDecisionCall,
    title: Some("module"),
    parts: &[
        &Part {
            fields: &[
                FieldSpec::required(
                    "module",
                    Msg::AuthoringFieldModule,
                    Shape::Identifier,
                    Encoding::Wrapped("MODULE_ID"),
                ),
                FieldSpec::optional(
                    "result_variable",
                    Msg::AuthoringFieldResultVariable,
                    Shape::Identifier,
                    Encoding::Text,
                ),
            ],
            sections: &[],
        },
        &CALL,
    ],
};

/// `QUERY_CALL`.
static QUERY_CALL: NodeSpec = NodeSpec {
    class: "QUERY_CALL",
    label: Msg::AuthoringKindQueryCall,
    title: Some("query_name"),
    parts: &[
        &Part {
            fields: &[
                FieldSpec::required(
                    "query_name",
                    Msg::AuthoringFieldQueryName,
                    Shape::Identifier,
                    Encoding::Text,
                ),
                FieldSpec::required(
                    "query_version",
                    Msg::AuthoringFieldQueryVersion,
                    Shape::Identifier,
                    Encoding::Text,
                ),
            ],
            sections: &[],
        },
        &CALL,
    ],
};

/// `SYSTEM_CALL`.
static SYSTEM_CALL: NodeSpec = NodeSpec {
    class: "SYSTEM_CALL",
    label: Msg::AuthoringKindSystemCall,
    title: Some("operation"),
    parts: &[
        &Part {
            fields: &[
                FieldSpec::required(
                    "service",
                    Msg::AuthoringFieldService,
                    Shape::Identifier,
                    Encoding::Wrapped("DV_URI"),
                ),
                FieldSpec::required(
                    "operation",
                    Msg::AuthoringFieldOperation,
                    Shape::Identifier,
                    Encoding::Text,
                ),
            ],
            sections: &[],
        },
        &CALL,
    ],
};

/// `PARAMETER_MAPPING`.
static PARAMETER_MAPPING: NodeSpec = NodeSpec {
    class: "PARAMETER_MAPPING",
    label: Msg::AuthoringKindParameterMapping,
    title: Some("parameter"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "parameter",
                Msg::AuthoringFieldParameter,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "variable",
                Msg::AuthoringFieldVariable,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[expression("expression", Msg::AuthoringSectionExpression)],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &CONTEXT_EXPRESSION,
    &LOCAL_VARIABLE,
    &PARAMETER_VARIABLE,
    &EXTERNAL_VARIABLE,
    &DECISION_CALL,
    &QUERY_CALL,
    &SYSTEM_CALL,
    &PARAMETER_MAPPING,
];
