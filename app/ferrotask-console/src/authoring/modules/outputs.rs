// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of what a decision module gives back.
//!
//! They follow the CDS 3.0.0 draft master09: `OUTPUT_DEFINITION`,
//! `ACTION_DEFINITION` with its value bindings, and `CARD_DEFINITION` with
//! its `SUGGESTION_DEFINITION`s and `CARD_LINK`s.

use super::{EXPRESSION, TYPE, list, names};
use crate::authoring::data::NAME;
use crate::authoring::plans::flag;
use crate::authoring::spec::{Encoding, FieldSpec, NodeSpec, Part, Shape};
use crate::locale::messages::Msg;

/// The `ACTION_CLASS` values (CDS 3.0.0 draft master03, "Automation ceiling
/// and action classes").
const ACTION_CLASSES: &[(&str, Msg)] = &[
    ("order", Msg::AuthoringClassOrder),
    ("order_cancel", Msg::AuthoringClassOrderCancel),
    ("discharge_transfer", Msg::AuthoringClassDischargeTransfer),
    ("dose_change", Msg::AuthoringClassDoseChange),
    ("score", Msg::AuthoringClassScore),
    ("observation_note", Msg::AuthoringClassObservationNote),
    ("logistics", Msg::AuthoringClassLogistics),
    ("other_clinical", Msg::AuthoringClassOtherClinical),
];

/// An `RM_ENTRY_CLASS` member.
const RM_CLASS: FieldSpec = FieldSpec::optional(
    "rm_class",
    Msg::AuthoringFieldRmClass,
    Shape::Choice(&[
        ("OBSERVATION", Msg::AuthoringEntryObservation),
        ("EVALUATION", Msg::AuthoringEntryEvaluation),
        ("INSTRUCTION", Msg::AuthoringEntryInstruction),
        ("ACTION", Msg::AuthoringEntryAction),
        ("ADMIN_ENTRY", Msg::AuthoringEntryAdminEntry),
    ]),
    Encoding::Text,
);

/// `OUTPUT_DEFINITION`.
static OUTPUT_DEFINITION: NodeSpec = NodeSpec {
    class: "OUTPUT_DEFINITION",
    label: Msg::AuthoringKindOutputDefinition,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            TYPE,
            EXPRESSION,
            FieldSpec::optional(
                "precision",
                Msg::AuthoringFieldPrecision,
                Shape::Number,
                Encoding::Integer,
            ),
            FieldSpec::optional(
                "action_class",
                Msg::AuthoringFieldActionClass,
                Shape::Choice(ACTION_CLASSES),
                Encoding::Text,
            ),
            RM_CLASS,
            FieldSpec::optional(
                "target_template_id",
                Msg::AuthoringFieldTargetTemplateId,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "target_path",
                Msg::AuthoringFieldTargetPath,
                Shape::Code,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// `ACTION_DEFINITION`.
static ACTION_DEFINITION: NodeSpec = NodeSpec {
    class: "ACTION_DEFINITION",
    label: Msg::AuthoringKindActionDefinition,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::required(
                "kind",
                Msg::AuthoringFieldActionKind,
                Shape::Choice(&[
                    ("draft_entry", Msg::AuthoringActionDraftEntry),
                    ("plan_activation", Msg::AuthoringActionPlanActivation),
                ]),
                Encoding::Text,
            )
            .starting("draft_entry"),
            FieldSpec::required(
                "action_class",
                Msg::AuthoringFieldActionClass,
                Shape::Choice(ACTION_CLASSES),
                Encoding::Text,
            )
            .starting("order"),
            RM_CLASS,
            FieldSpec::optional(
                "template_id",
                Msg::AuthoringFieldTemplateId,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "plan_id",
                Msg::AuthoringFieldPlanId,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[list(
            "values",
            Msg::AuthoringSectionValues,
            &["VALUE_BINDING"],
        )],
    }],
};

/// `CARD_DEFINITION`, whose texts are term codes of the module's terminology.
static CARD_DEFINITION: NodeSpec = NodeSpec {
    class: "CARD_DEFINITION",
    label: Msg::AuthoringKindCardDefinition,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::identifier("summary", Msg::AuthoringFieldSummary),
            FieldSpec::optional(
                "detail",
                Msg::AuthoringFieldDetail,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "indicator",
                Msg::AuthoringFieldIndicator,
                Shape::Choice(&[
                    ("info", Msg::AuthoringIndicatorInfo),
                    ("warning", Msg::AuthoringIndicatorWarning),
                    ("critical", Msg::AuthoringIndicatorCritical),
                ]),
                Encoding::Text,
            )
            .starting("info"),
            FieldSpec::identifier("source_label", Msg::AuthoringFieldSourceLabel),
            FieldSpec::optional(
                "source_url",
                Msg::AuthoringFieldSourceUrl,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "selection_behavior",
                Msg::AuthoringFieldSelectionBehavior,
                Shape::Choice(&[
                    ("at_most_one", Msg::AuthoringSelectionAtMostOne),
                    ("any", Msg::AuthoringSelectionAny),
                ]),
                Encoding::Text,
            ),
            names("override_reasons", Msg::AuthoringFieldOverrideReasons),
        ],
        sections: &[
            list(
                "suggestions",
                Msg::AuthoringSectionSuggestions,
                &["SUGGESTION_DEFINITION"],
            ),
            list("links", Msg::AuthoringSectionLinks, &["CARD_LINK"]),
        ],
    }],
};

/// `SUGGESTION_DEFINITION`.
static SUGGESTION_DEFINITION: NodeSpec = NodeSpec {
    class: "SUGGESTION_DEFINITION",
    label: Msg::AuthoringKindSuggestionDefinition,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::identifier("label", Msg::AuthoringFieldLabel),
            flag("recommended", Msg::AuthoringFieldRecommended),
            names("actions", Msg::AuthoringFieldActions),
        ],
        sections: &[],
    }],
};

/// `CARD_LINK`.
static CARD_LINK: NodeSpec = NodeSpec {
    class: "CARD_LINK",
    label: Msg::AuthoringKindCardLink,
    title: Some("label"),
    parts: &[&Part {
        fields: &[
            FieldSpec::identifier("label", Msg::AuthoringFieldLabel),
            FieldSpec::identifier("url", Msg::AuthoringFieldUri),
            FieldSpec::required(
                "kind",
                Msg::AuthoringFieldLinkKind,
                Shape::Choice(&[
                    ("absolute", Msg::AuthoringLinkAbsolute),
                    ("smart", Msg::AuthoringLinkSmart),
                ]),
                Encoding::Text,
            )
            .starting("absolute"),
        ],
        sections: &[],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &OUTPUT_DEFINITION,
    &ACTION_DEFINITION,
    &CARD_DEFINITION,
    &SUGGESTION_DEFINITION,
    &CARD_LINK,
];
