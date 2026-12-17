// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of the work plan and task definition forms.
//!
//! They follow the PROC 2.0.0 draft's definition model ("Definition
//! model"): the definitions here, the plan items in [`items`], the start,
//! exit, timeout and repeat specifications with their events in
//! [`timing`], and the context, its expressions and the calls in
//! [`context`]. Each key is the class's attribute name, so a field's
//! pointer is its member's.

use super::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape, Specs};
use super::values::{ARCHETYPE_DETAILS, DESCRIPTION_SECTION};
use crate::locale::messages::Msg;

pub mod context;
pub mod items;
pub mod timing;

/// An item's `id`, unique within the work plan.
pub const ID: FieldSpec = FieldSpec::required(
    "id",
    Msg::AuthoringFieldId,
    Shape::Identifier,
    Encoding::Text,
);

/// A `LOCATABLE`'s `name`, a `DV_TEXT`.
pub const NAME: FieldSpec = FieldSpec::required(
    "name",
    Msg::AuthoringFieldName,
    Shape::Line,
    Encoding::Wrapped("DV_TEXT"),
);

/// A `LOCATABLE`'s `archetype_node_id`.
pub const NODE_ID: FieldSpec = FieldSpec::required(
    "archetype_node_id",
    Msg::AuthoringFieldArchetypeNodeId,
    Shape::Identifier,
    Encoding::Text,
);

/// An `expected_duration`, an ISO 8601 duration.
pub const DURATION: FieldSpec =
    super::data::duration("expected_duration", Msg::AuthoringFieldExpectedDuration);

/// A `TEMPLATE_ID` the draft requires.
pub const TEMPLATE: FieldSpec = FieldSpec::required(
    "template_id",
    Msg::AuthoringFieldTemplateId,
    Shape::Identifier,
    Encoding::Wrapped("TEMPLATE_ID"),
);

/// A `DEFINITION_ID` at `key`, labelled `label`.
#[must_use]
pub const fn definition(key: &'static str, label: Msg) -> FieldSpec {
    FieldSpec::optional(
        key,
        label,
        Shape::Identifier,
        Encoding::Wrapped("DEFINITION_ID"),
    )
}

/// An optional yes-or-no member at `key`, labelled `label`.
#[must_use]
pub const fn flag(key: &'static str, label: Msg) -> FieldSpec {
    FieldSpec::optional(key, label, Shape::Choice(super::spec::FLAG), Encoding::Flag)
}

/// An optional choice at `key`, labelled `label`, of `options`.
#[must_use]
pub const fn choice(
    key: &'static str,
    label: Msg,
    options: &'static [(&'static str, Msg)],
) -> FieldSpec {
    FieldSpec::optional(key, label, Shape::Choice(options), Encoding::Text)
}

/// A `PLAN_ITEM`'s `required`.
pub const REQUIRED: FieldSpec = flag("required", Msg::AuthoringFieldRequired);

/// A `CONFIRMATION_POLICY` member (PROC 2.0.0 draft, "Engine moves, confirmation and the never-list").
pub const CONFIRMATION: FieldSpec = choice(
    "confirmation",
    Msg::AuthoringFieldConfirmation,
    &[
        ("required", Msg::AuthoringConfirmationRequired),
        ("none", Msg::AuthoringConfirmationNone),
    ],
);

/// An `OVERRIDE_POLICY` member.
pub const OVERRIDE: FieldSpec = choice(
    "override",
    Msg::AuthoringFieldOverride,
    &[
        ("prohibited", Msg::AuthoringOverrideProhibited),
        ("with_reason", Msg::AuthoringOverrideWithReason),
        ("allowed", Msg::AuthoringOverrideAllowed),
    ],
);

/// A `PROC_DEFINITION`'s `definition_id`.
const DEFINITION_ID: FieldSpec = FieldSpec::required(
    "definition_id",
    Msg::AuthoringFieldDefinitionId,
    Shape::Identifier,
    Encoding::Wrapped("DEFINITION_ID"),
)
.help(Msg::AuthoringFieldDefinitionIdHelp);

/// An `AUTHORED_RESOURCE`'s `original_language`.
pub const ORIGINAL_LANGUAGE: FieldSpec = FieldSpec::required(
    "original_language",
    Msg::AuthoringFieldOriginalLanguage,
    Shape::Identifier,
    Encoding::Language,
)
.help(Msg::AuthoringFieldLanguageHelp)
.starting("en");

/// A variable's or a term's `description`, a string.
pub const DESCRIPTION: FieldSpec = FieldSpec::optional(
    "description",
    Msg::AuthoringFieldDescription,
    Shape::Prose,
    Encoding::Text,
);

/// `PROC_DEFINITION` with the `AUTHORED_RESOURCE` members the form draws;
/// its `authentication` is written when it is signed.
static PROC_DEFINITION: Part = Part {
    fields: &[
        DEFINITION_ID,
        NAME,
        ORIGINAL_LANGUAGE,
        FieldSpec::optional(
            "archetype_node_id",
            Msg::AuthoringFieldArchetypeNodeId,
            Shape::Identifier,
            Encoding::Text,
        ),
    ],
    sections: &[
        DESCRIPTION_SECTION,
        ARCHETYPE_DETAILS,
        SectionSpec::list(
            "context",
            (Msg::AuthoringSectionContext, Msg::AuthoringEmptyContext),
            context::VARIABLES,
            0,
        ),
    ],
};

/// `WORK_PLAN`.
static WORK_PLAN: NodeSpec = NodeSpec {
    class: "WORK_PLAN",
    label: Msg::KindPlan,
    title: None,
    parts: &[
        &PROC_DEFINITION,
        &Part {
            fields: &[choice(
                "subject_kind",
                Msg::AuthoringFieldSubjectKind,
                &[
                    ("individual", Msg::AuthoringSubjectIndividual),
                    ("group", Msg::AuthoringSubjectGroup),
                ],
            )],
            sections: &[
                context::expression("timeline_origin", Msg::AuthoringSectionTimelineOrigin),
                SectionSpec::list(
                    "indications",
                    (Msg::AuthoringSectionIndications, Msg::AuthoringEmptyTexts),
                    &["DV_TEXT"],
                    0,
                ),
                SectionSpec::list(
                    "guideline_references",
                    (
                        Msg::AuthoringSectionGuidelineReferences,
                        Msg::AuthoringEmptyTexts,
                    ),
                    &["DV_URI"],
                    0,
                ),
                SectionSpec::list(
                    "plans",
                    (Msg::AuthoringSectionPlans, Msg::AuthoringEmptyPlans),
                    &["TASK_PLAN"],
                    1,
                ),
            ],
        },
    ],
};

/// `TASK_DEFINITION`.
static TASK_DEFINITION: NodeSpec = NodeSpec {
    class: "TASK_DEFINITION",
    label: Msg::AuthoringKindTaskDefinition,
    title: None,
    parts: &[
        &PROC_DEFINITION,
        &Part {
            fields: &[
                FieldSpec::required(
                    "task_kind",
                    Msg::AuthoringFieldTaskKind,
                    Shape::Choice(&[
                        ("PERFORMABLE_TASK", Msg::AuthoringKindPerformableTask),
                        ("DECISION_TASK", Msg::AuthoringKindDecisionTask),
                        ("SYSTEM_REQUEST_TASK", Msg::AuthoringKindSystemRequestTask),
                        (
                            "EXTERNAL_REQUEST_TASK",
                            Msg::AuthoringKindExternalRequestTask,
                        ),
                        ("HAND_OFF_TASK", Msg::AuthoringKindHandOffTask),
                        ("SUB_PLAN_TASK", Msg::AuthoringKindSubPlanTask),
                    ]),
                    Encoding::Text,
                )
                .starting("PERFORMABLE_TASK"),
                FieldSpec::optional(
                    "instructions",
                    Msg::AuthoringFieldInstructions,
                    Shape::Prose,
                    Encoding::Wrapped("DV_TEXT"),
                ),
                flag("blocking", Msg::AuthoringFieldBlocking),
                DURATION,
            ],
            sections: &[
                items::performer("performer", Msg::AuthoringSectionPerformer),
                items::ACTION,
                super::values::coded("request_kind", Msg::AuthoringSectionRequestKind, false),
                items::data_set("capture", Msg::AuthoringSectionCapture),
                items::data_set("display", Msg::AuthoringSectionDisplay),
                context::expressions("preconditions", Msg::AuthoringSectionPreconditions),
                context::expression("priority", Msg::AuthoringSectionPriority),
                SectionSpec::member(
                    "call",
                    (Msg::AuthoringSectionCall, Msg::AuthoringEmptyCall),
                    context::CALLS,
                    false,
                ),
            ],
        },
    ],
};

/// The nodes of the definitions.
const NODES: &[&NodeSpec] = &[&WORK_PLAN, &TASK_DEFINITION];

/// Every node of the work plan and task definition forms.
pub const PROC_SPECS: Specs = Specs(&[
    NODES,
    items::NODES,
    timing::NODES,
    context::NODES,
    super::data::NODES,
    super::values::NODES,
]);
