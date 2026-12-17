// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of a decision module's own test cases.
//!
//! They follow the CDS 3.0.0 draft master11 (`TEST_CASE` and
//! `TERMINOLOGY_FIXTURE`) and the master10 classes a case expects
//! (`NAMED_VALUE`, `OUTPUT_VALUE`, `RULE_OUTCOME` and `TABLE_OUTCOME`). A
//! value of type `Any` is one of the value kinds of `crate::authoring::values`.

use super::{CEILINGS, list, names};
use crate::authoring::data::NAME;
use crate::authoring::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::authoring::values::VALUE_KINDS;
use crate::locale::messages::Msg;

/// A `VALUE_STATE` member.
const STATE: FieldSpec = FieldSpec::required(
    "state",
    Msg::AuthoringFieldState,
    Shape::Choice(&[
        ("present", Msg::AuthoringStatePresent),
        ("absent", Msg::AuthoringStateAbsent),
        ("unknown", Msg::AuthoringStateUnknown),
    ]),
    Encoding::Text,
)
.starting("present");

/// `TEST_CASE`.
static TEST_CASE: NodeSpec = NodeSpec {
    class: "TEST_CASE",
    label: Msg::AuthoringKindTestCase,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::optional(
                "description",
                Msg::AuthoringFieldDescription,
                Shape::Prose,
                Encoding::Text,
            ),
            FieldSpec::required(
                "instant",
                Msg::AuthoringFieldInstant,
                Shape::Identifier,
                Encoding::Wrapped("Iso8601_date_time"),
            )
            .help(Msg::AuthoringFieldDateTimeHelp),
            FieldSpec::required(
                "time_zone",
                Msg::AuthoringFieldTimeZone,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "tzdb_version",
                Msg::AuthoringFieldTzdbVersion,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "clinical_use",
                Msg::AuthoringFieldClinicalUse,
                Shape::Check,
                Encoding::Flag,
            )
            .starting("false"),
            FieldSpec::optional(
                "deployment_ceiling",
                Msg::AuthoringFieldDeploymentCeiling,
                Shape::Choice(CEILINGS),
                Encoding::Text,
            ),
            names("authorised_outputs", Msg::AuthoringFieldAuthorisedOutputs),
            names("expected_unattended", Msg::AuthoringFieldExpectedUnattended),
            FieldSpec::optional(
                "expected_status",
                Msg::AuthoringFieldExpectedStatus,
                Shape::Choice(&[
                    ("completed", Msg::AuthoringStatusCompleted),
                    ("not_applicable", Msg::AuthoringStatusNotApplicable),
                    ("data_required", Msg::AuthoringStatusDataRequired),
                    ("failed", Msg::AuthoringStatusFailed),
                ]),
                Encoding::Text,
            ),
            names("expected_actions", Msg::AuthoringFieldExpectedActions),
            names("expected_cards", Msg::AuthoringFieldExpectedCards),
            FieldSpec::optional(
                "expected_refusal",
                Msg::AuthoringFieldExpectedRefusal,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[
            SectionSpec::rm(
                "compositions",
                (Msg::AuthoringSectionCompositions, Msg::AuthoringEmptyList),
                "COMPOSITION",
                (true, 0),
            ),
            list(
                "parameters",
                Msg::AuthoringSectionParameters,
                &["NAMED_VALUE"],
            ),
            list("inputs", Msg::AuthoringSectionInputs, &["NAMED_VALUE"]),
            list(
                "terminology",
                Msg::AuthoringSectionTerminologyFixtures,
                &["TERMINOLOGY_FIXTURE"],
            ),
            list(
                "expected_outputs",
                Msg::AuthoringSectionExpectedOutputs,
                &["OUTPUT_VALUE"],
            ),
            list(
                "expected_rule_outcomes",
                Msg::AuthoringSectionExpectedRuleOutcomes,
                &["RULE_OUTCOME"],
            ),
            list(
                "expected_table_outcomes",
                Msg::AuthoringSectionExpectedTableOutcomes,
                &["TABLE_OUTCOME"],
            ),
        ],
    }],
};

/// `NAMED_VALUE`.
static NAMED_VALUE: NodeSpec = NodeSpec {
    class: "NAMED_VALUE",
    label: Msg::AuthoringKindNamedValue,
    title: Some("name"),
    parts: &[&Part {
        fields: &[NAME],
        sections: &[SectionSpec::member(
            "value",
            (Msg::AuthoringSectionValue, Msg::AuthoringEmptyMember),
            VALUE_KINDS,
            true,
        )],
    }],
};

/// `OUTPUT_VALUE`.
static OUTPUT_VALUE: NodeSpec = NodeSpec {
    class: "OUTPUT_VALUE",
    label: Msg::AuthoringKindOutputValue,
    title: Some("name"),
    parts: &[&Part {
        fields: &[NAME, STATE, names("reasons", Msg::AuthoringFieldReasons)],
        sections: &[SectionSpec::member(
            "value",
            (Msg::AuthoringSectionValue, Msg::AuthoringEmptyMember),
            VALUE_KINDS,
            false,
        )],
    }],
};

/// `RULE_OUTCOME`.
static RULE_OUTCOME: NodeSpec = NodeSpec {
    class: "RULE_OUTCOME",
    label: Msg::AuthoringKindRuleOutcome,
    title: Some("rule"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "rule_set",
                Msg::AuthoringFieldRuleSet,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "rule",
                Msg::AuthoringFieldRule,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "outcome",
                Msg::AuthoringFieldOutcome,
                Shape::Choice(&[
                    ("fired", Msg::AuthoringRuleFired),
                    ("not_fired", Msg::AuthoringRuleNotFired),
                    ("unknown", Msg::AuthoringRuleUnknown),
                    ("not_reached", Msg::AuthoringRuleNotReached),
                ]),
                Encoding::Text,
            )
            .starting("fired"),
            names("reasons", Msg::AuthoringFieldReasons),
        ],
        sections: &[],
    }],
};

/// `TABLE_OUTCOME`.
static TABLE_OUTCOME: NodeSpec = NodeSpec {
    class: "TABLE_OUTCOME",
    label: Msg::AuthoringKindTableOutcome,
    title: Some("table"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "table",
                Msg::AuthoringFieldTable,
                Shape::Identifier,
                Encoding::Text,
            ),
            names("rows", Msg::AuthoringFieldRows),
            names("unknown_rows", Msg::AuthoringFieldUnknownRows),
            STATE,
        ],
        sections: &[],
    }],
};

/// `TERMINOLOGY_FIXTURE`.
static TERMINOLOGY_FIXTURE: NodeSpec = NodeSpec {
    class: "TERMINOLOGY_FIXTURE",
    label: Msg::AuthoringKindTerminologyFixture,
    title: Some("code_a"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "function",
                Msg::AuthoringFieldFunction,
                Shape::Choice(&[
                    ("in_value_set", Msg::AuthoringFunctionInValueSet),
                    ("subsumes", Msg::AuthoringFunctionSubsumes),
                    ("subsumed_by", Msg::AuthoringFunctionSubsumedBy),
                    ("equivalent", Msg::AuthoringFunctionEquivalent),
                ]),
                Encoding::Text,
            )
            .starting("in_value_set"),
            FieldSpec::required(
                "code_a",
                Msg::AuthoringFieldCodeA,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "code_b",
                Msg::AuthoringFieldCodeB,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "value_set",
                Msg::AuthoringFieldValueSet,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "answer",
                Msg::AuthoringFieldAnswer,
                Shape::Choice(&[
                    ("true", Msg::AuthoringAnswerTrue),
                    ("false", Msg::AuthoringAnswerFalse),
                    ("failure", Msg::AuthoringAnswerFailure),
                ]),
                Encoding::Text,
            )
            .starting("true"),
        ],
        sections: &[],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &TEST_CASE,
    &NAMED_VALUE,
    &OUTPUT_VALUE,
    &RULE_OUTCOME,
    &TABLE_OUTCOME,
    &TERMINOLOGY_FIXTURE,
];
