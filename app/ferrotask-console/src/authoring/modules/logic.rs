// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of a decision module's logic.
//!
//! They follow the CDS 3.0.0 draft master08: `DEFINITION`,
//! `FUNCTION_DEFINITION` with its `FUNCTION_PARAMETER`s, `DECISION_TABLE`
//! with its inputs, outputs and rows, and `RULE_SET` with its `RULE`s.

use super::{EXPRESSION, PUBLIC, TYPE, lines, names, needed};
use crate::authoring::data::NAME;
use crate::authoring::plans::flag;
use crate::authoring::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::locale::messages::Msg;

/// `DEFINITION`.
static DEFINITION: NodeSpec = NodeSpec {
    class: "DEFINITION",
    label: Msg::AuthoringKindDefinition,
    title: Some("name"),
    parts: &[&Part {
        fields: &[NAME, TYPE, EXPRESSION, PUBLIC],
        sections: &[],
    }],
};

/// `FUNCTION_DEFINITION`.
static FUNCTION_DEFINITION: NodeSpec = NodeSpec {
    class: "FUNCTION_DEFINITION",
    label: Msg::AuthoringKindFunctionDefinition,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::identifier("result_type", Msg::AuthoringFieldResultType),
            FieldSpec::required("body", Msg::AuthoringFieldBody, Shape::Code, Encoding::Text),
            PUBLIC,
        ],
        sections: &[SectionSpec::list(
            "parameters",
            (Msg::AuthoringSectionParameters, Msg::AuthoringEmptyList),
            &["FUNCTION_PARAMETER"],
            0,
        )],
    }],
};

/// `FUNCTION_PARAMETER`.
static FUNCTION_PARAMETER: NodeSpec = NodeSpec {
    class: "FUNCTION_PARAMETER",
    label: Msg::AuthoringKindFunctionParameter,
    title: Some("name"),
    parts: &[&Part {
        fields: &[NAME, TYPE],
        sections: &[],
    }],
};

/// `DECISION_TABLE`.
static DECISION_TABLE: NodeSpec = NodeSpec {
    class: "DECISION_TABLE",
    label: Msg::AuthoringKindDecisionTable,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::required(
                "hit_policy",
                Msg::AuthoringFieldHitPolicy,
                Shape::Choice(&[
                    ("unique", Msg::AuthoringHitUnique),
                    ("any", Msg::AuthoringHitAny),
                    ("first", Msg::AuthoringHitFirst),
                    ("priority", Msg::AuthoringHitPriority),
                    ("collect", Msg::AuthoringHitCollect),
                ]),
                Encoding::Text,
            )
            .starting("unique"),
            FieldSpec::optional(
                "aggregation",
                Msg::AuthoringFieldAggregation,
                Shape::Choice(&[
                    ("sum", Msg::AuthoringAggregationSum),
                    ("min", Msg::AuthoringAggregationMin),
                    ("max", Msg::AuthoringAggregationMax),
                    ("count", Msg::AuthoringAggregationCount),
                ]),
                Encoding::Text,
            ),
            flag("complete", Msg::AuthoringFieldComplete),
        ],
        sections: &[
            needed("inputs", Msg::AuthoringSectionTableInputs, &["TABLE_INPUT"]),
            needed(
                "outputs",
                Msg::AuthoringSectionTableOutputs,
                &["TABLE_OUTPUT"],
            ),
            needed("rows", Msg::AuthoringSectionRows, &["TABLE_ROW"]),
        ],
    }],
};

/// `TABLE_INPUT`.
static TABLE_INPUT: NodeSpec = NodeSpec {
    class: "TABLE_INPUT",
    label: Msg::AuthoringKindTableInput,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            EXPRESSION,
            lines("allowed_values", Msg::AuthoringFieldAllowedValues),
        ],
        sections: &[],
    }],
};

/// `TABLE_OUTPUT`.
static TABLE_OUTPUT: NodeSpec = NodeSpec {
    class: "TABLE_OUTPUT",
    label: Msg::AuthoringKindTableOutput,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            TYPE,
            lines("priority_values", Msg::AuthoringFieldPriorityValues),
        ],
        sections: &[],
    }],
};

/// `TABLE_ROW`.
static TABLE_ROW: NodeSpec = NodeSpec {
    class: "TABLE_ROW",
    label: Msg::AuthoringKindTableRow,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            lines("input_entries", Msg::AuthoringFieldInputEntries).mandatory(),
            lines("output_entries", Msg::AuthoringFieldOutputEntries).mandatory(),
            names("evidence", Msg::AuthoringFieldEvidence),
        ],
        sections: &[],
    }],
};

/// `RULE_SET`.
static RULE_SET: NodeSpec = NodeSpec {
    class: "RULE_SET",
    label: Msg::AuthoringKindRuleSet,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::required(
                "policy",
                Msg::AuthoringFieldPolicy,
                Shape::Choice(&[
                    ("all", Msg::AuthoringPolicyAll),
                    ("first", Msg::AuthoringPolicyFirst),
                ]),
                Encoding::Text,
            )
            .starting("all"),
        ],
        sections: &[needed("rules", Msg::AuthoringSectionRules, &["RULE"])],
    }],
};

/// `RULE`.
static RULE: NodeSpec = NodeSpec {
    class: "RULE",
    label: Msg::AuthoringKindRule,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::required(
                "priority",
                Msg::AuthoringFieldRulePriority,
                Shape::Number,
                Encoding::Integer,
            )
            .starting("1"),
            FieldSpec::required(
                "condition",
                Msg::AuthoringFieldCondition,
                Shape::Code,
                Encoding::Text,
            ),
            names("emits", Msg::AuthoringFieldEmits).mandatory(),
            names("evidence", Msg::AuthoringFieldEvidence),
        ],
        sections: &[],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &DEFINITION,
    &FUNCTION_DEFINITION,
    &FUNCTION_PARAMETER,
    &DECISION_TABLE,
    &TABLE_INPUT,
    &TABLE_OUTPUT,
    &TABLE_ROW,
    &RULE_SET,
    &RULE,
];
