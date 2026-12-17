// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of a work plan's tree.
//!
//! They follow the PROC 2.0.0 draft, "Definition model": `TASK_PLAN`, the
//! groups, the discretionary items, every task class with the parts
//! `PLAN_ITEM`, `TASK` and `DISPATCH_TASK` give it, and what a task names:
//! `ENTRY_ACTION`, `PERFORMER_SPEC` and `DATA_SET_SPEC`.

use super::context::{expression, mappings};
use super::timing::{EXIT, REPEAT, START, TIMEOUT, timeout};
use super::{
    CONFIRMATION, DURATION, ID, NODE_ID, OVERRIDE, REQUIRED, TEMPLATE, choice, definition, flag,
};
use crate::authoring::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::authoring::values::{
    ARCHETYPE_DETAILS, FEEDER_AUDIT, LINKS, NAME, UID, coded, coded_list, text,
};
use crate::locale::messages::Msg;

/// Every concrete `PLAN_ITEM`, the one a new place holds first.
pub const PLAN_ITEMS: &[&str] = &[
    "PERFORMABLE_TASK",
    "TASK_GROUP",
    "CHOICE_GROUP",
    "DECISION_TASK",
    "SYSTEM_REQUEST_TASK",
    "EXTERNAL_REQUEST_TASK",
    "HAND_OFF_TASK",
    "SUB_PLAN_TASK",
];

/// A `PERFORMER_SPEC` at `key`, labelled `label`.
#[must_use]
pub const fn performer(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::member(
        key,
        (label, Msg::AuthoringEmptyPerformer),
        &["PERFORMER_SPEC"],
        false,
    )
}

/// A `DATA_SET_SPEC` at `key`, labelled `label`.
#[must_use]
pub const fn data_set(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::member(
        key,
        (label, Msg::AuthoringEmptyDataSet),
        &["DATA_SET_SPEC"],
        false,
    )
}

/// An `action`, the entry a performable task records.
pub const ACTION: SectionSpec = SectionSpec::member(
    "action",
    (Msg::AuthoringSectionAction, Msg::AuthoringEmptyAction),
    &["ENTRY_ACTION"],
    false,
);

/// A `target_plan`, the id of a task plan of the work plan.
const TARGET_PLAN: FieldSpec = FieldSpec::optional(
    "target_plan",
    Msg::AuthoringFieldTargetPlan,
    Shape::Identifier,
    Encoding::Text,
);

/// `PLAN_ITEM` with the `LOCATABLE` members the form draws.
static PLAN_ITEM: Part = Part {
    fields: &[ID, NODE_ID, REQUIRED],
    sections: &[
        NAME,
        UID,
        LINKS,
        ARCHETYPE_DETAILS,
        FEEDER_AUDIT,
        START,
        EXIT,
        REPEAT,
        TIMEOUT,
    ],
};

/// `TASK`.
static TASK: Part = Part {
    fields: &[
        definition("definition_ref", Msg::AuthoringFieldDefinitionRef),
        DURATION,
    ],
    sections: &[
        text("description", Msg::AuthoringFieldInstructions, false).prose(),
        mappings("input_map", Msg::AuthoringSectionInputMap),
        performer("performer", Msg::AuthoringSectionPerformer),
        expression("focus", Msg::AuthoringSectionFocus),
        expression("priority", Msg::AuthoringSectionPriority),
        data_set("capture", Msg::AuthoringSectionCapture),
        data_set("display", Msg::AuthoringSectionDisplay),
    ],
};

/// `DISPATCH_TASK`.
static DISPATCH_TASK: Part = Part {
    fields: &[flag("blocking", Msg::AuthoringFieldBlocking), CONFIRMATION],
    sections: &[timeout(
        "callback_timeout",
        Msg::AuthoringSectionCallbackTimeout,
    )],
};

/// `TASK_PLAN`.
static TASK_PLAN: NodeSpec = NodeSpec {
    class: "TASK_PLAN",
    label: Msg::AuthoringKindTaskPlan,
    title: Some("id"),
    parts: &[&Part {
        fields: &[ID, NODE_ID],
        sections: &[
            NAME,
            UID,
            LINKS,
            ARCHETYPE_DETAILS,
            FEEDER_AUDIT,
            performer("performer", Msg::AuthoringSectionPerformer),
            SectionSpec::member(
                "body",
                (Msg::AuthoringSectionBody, Msg::AuthoringEmptyBody),
                &["TASK_GROUP"],
                true,
            ),
            START,
            EXIT,
            TIMEOUT,
        ],
    }],
};

/// `TASK_GROUP`.
static TASK_GROUP: NodeSpec = NodeSpec {
    class: "TASK_GROUP",
    label: Msg::AuthoringKindTaskGroup,
    title: Some("id"),
    parts: &[
        &PLAN_ITEM,
        &Part {
            fields: &[
                choice(
                    "ordering",
                    Msg::AuthoringFieldOrdering,
                    &[
                        ("sequential", Msg::AuthoringOrderingSequential),
                        ("parallel", Msg::AuthoringOrderingParallel),
                    ],
                ),
                choice(
                    "join",
                    Msg::AuthoringFieldJoin,
                    &[
                        ("all", Msg::AuthoringJoinAll),
                        ("any", Msg::AuthoringJoinAny),
                        ("count", Msg::AuthoringJoinCount),
                    ],
                ),
                FieldSpec::optional(
                    "join_count",
                    Msg::AuthoringFieldJoinCount,
                    Shape::Number,
                    Encoding::Integer,
                ),
            ],
            sections: &[
                SectionSpec::list(
                    "members",
                    (Msg::AuthoringSectionMembers, Msg::AuthoringEmptyMembers),
                    PLAN_ITEMS,
                    1,
                ),
                SectionSpec::list(
                    "discretionary_items",
                    (
                        Msg::AuthoringSectionDiscretionaryItems,
                        Msg::AuthoringEmptyDiscretionaryItems,
                    ),
                    &["DISCRETIONARY_ITEM"],
                    0,
                ),
            ],
        },
    ],
};

/// `CHOICE_GROUP`.
static CHOICE_GROUP: NodeSpec = NodeSpec {
    class: "CHOICE_GROUP",
    label: Msg::AuthoringKindChoiceGroup,
    title: Some("id"),
    parts: &[
        &PLAN_ITEM,
        &Part {
            fields: &[
                FieldSpec::required(
                    "choice_kind",
                    Msg::AuthoringFieldChoiceKind,
                    Shape::Choice(&[
                        ("condition", Msg::AuthoringChoiceCondition),
                        ("value", Msg::AuthoringChoiceValue),
                        ("event", Msg::AuthoringChoiceEvent),
                        ("performer", Msg::AuthoringChoicePerformer),
                    ]),
                    Encoding::Text,
                )
                .starting("condition"),
                OVERRIDE,
                CONFIRMATION,
            ],
            sections: &[
                SectionSpec::list(
                    "branches",
                    (Msg::AuthoringSectionBranches, Msg::AuthoringEmptyBranches),
                    &["CHOICE_BRANCH"],
                    1,
                ),
                expression("selector", Msg::AuthoringSectionSelector),
            ],
        },
    ],
};

/// `CHOICE_BRANCH`.
static CHOICE_BRANCH: NodeSpec = NodeSpec {
    class: "CHOICE_BRANCH",
    label: Msg::AuthoringKindChoiceBranch,
    title: Some("id"),
    parts: &[&Part {
        fields: &[ID, flag("is_default", Msg::AuthoringFieldIsDefault)],
        sections: &[
            expression("condition", Msg::AuthoringSectionCondition),
            expression("value_constraint", Msg::AuthoringSectionValueConstraint),
            SectionSpec::member(
                "event",
                (Msg::AuthoringSectionEvent, Msg::AuthoringEmptyEvents),
                super::timing::PLAN_EVENTS,
                false,
            ),
            SectionSpec::member(
                "body",
                (Msg::AuthoringSectionBody, Msg::AuthoringEmptyBody),
                PLAN_ITEMS,
                true,
            ),
        ],
    }],
};

/// `DISCRETIONARY_ITEM`.
static DISCRETIONARY_ITEM: NodeSpec = NodeSpec {
    class: "DISCRETIONARY_ITEM",
    label: Msg::AuthoringKindDiscretionaryItem,
    title: None,
    parts: &[&Part {
        fields: &[FieldSpec::optional(
            "max_additions",
            Msg::AuthoringFieldMaxAdditions,
            Shape::Number,
            Encoding::Integer,
        )],
        sections: &[
            SectionSpec::member(
                "item",
                (Msg::AuthoringSectionItem, Msg::AuthoringEmptyBody),
                PLAN_ITEMS,
                true,
            ),
            expression("applicability", Msg::AuthoringSectionApplicability),
            coded_list("authorised_roles", Msg::AuthoringSectionAuthorisedRoles),
        ],
    }],
};

/// `PERFORMABLE_TASK`.
static PERFORMABLE_TASK: NodeSpec = NodeSpec {
    class: "PERFORMABLE_TASK",
    label: Msg::AuthoringKindPerformableTask,
    title: Some("id"),
    parts: &[
        &PLAN_ITEM,
        &TASK,
        &Part {
            fields: &[],
            sections: &[ACTION],
        },
    ],
};

/// `SUB_PLAN_TASK`.
static SUB_PLAN_TASK: NodeSpec = NodeSpec {
    class: "SUB_PLAN_TASK",
    label: Msg::AuthoringKindSubPlanTask,
    title: Some("id"),
    parts: &[
        &PLAN_ITEM,
        &TASK,
        &Part {
            fields: &[TARGET_PLAN.mandatory()],
            sections: &[],
        },
    ],
};

/// `HAND_OFF_TASK`.
static HAND_OFF_TASK: NodeSpec = NodeSpec {
    class: "HAND_OFF_TASK",
    label: Msg::AuthoringKindHandOffTask,
    title: Some("id"),
    parts: &[
        &PLAN_ITEM,
        &TASK,
        &DISPATCH_TASK,
        &Part {
            fields: &[
                TARGET_PLAN,
                definition("target_definition", Msg::AuthoringFieldTargetDefinition),
            ],
            sections: &[performer("to", Msg::AuthoringSectionTo)],
        },
    ],
};

/// `EXTERNAL_REQUEST_TASK`.
static EXTERNAL_REQUEST_TASK: NodeSpec = NodeSpec {
    class: "EXTERNAL_REQUEST_TASK",
    label: Msg::AuthoringKindExternalRequestTask,
    title: Some("id"),
    parts: &[
        &PLAN_ITEM,
        &TASK,
        &DISPATCH_TASK,
        &Part {
            fields: &[],
            sections: &[
                coded("request_kind", Msg::AuthoringSectionRequestKind, false),
                performer("recipient", Msg::AuthoringSectionRecipient),
                expression("order", Msg::AuthoringSectionOrderExpression),
            ],
        },
    ],
};

/// `SYSTEM_REQUEST_TASK`.
static SYSTEM_REQUEST_TASK: NodeSpec = NodeSpec {
    class: "SYSTEM_REQUEST_TASK",
    label: Msg::AuthoringKindSystemRequestTask,
    title: Some("id"),
    parts: &[
        &PLAN_ITEM,
        &TASK,
        &DISPATCH_TASK,
        &Part {
            fields: &[],
            sections: &[SectionSpec::member(
                "call",
                (Msg::AuthoringSectionCall, Msg::AuthoringEmptyCall),
                &["SYSTEM_CALL"],
                false,
            )],
        },
    ],
};

/// `DECISION_TASK`.
static DECISION_TASK: NodeSpec = NodeSpec {
    class: "DECISION_TASK",
    label: Msg::AuthoringKindDecisionTask,
    title: Some("id"),
    parts: &[
        &PLAN_ITEM,
        &TASK,
        &Part {
            fields: &[],
            sections: &[SectionSpec::member(
                "call",
                (Msg::AuthoringSectionCall, Msg::AuthoringEmptyCall),
                &["DECISION_CALL"],
                false,
            )],
        },
    ],
};

/// `ENTRY_ACTION`.
static ENTRY_ACTION: NodeSpec = NodeSpec {
    class: "ENTRY_ACTION",
    label: Msg::AuthoringKindEntryAction,
    title: Some("template_id"),
    parts: &[&Part {
        fields: &[TEMPLATE],
        sections: &[
            SectionSpec::rm(
                "prototype",
                (Msg::AuthoringSectionPrototype, Msg::AuthoringEmptyList),
                "ENTRY",
                (true, 0),
            ),
            coded("ism_transition", Msg::AuthoringSectionIsmTransition, false),
            expression("activity", Msg::AuthoringSectionActivity),
        ],
    }],
};

/// `PERFORMER_SPEC`.
static PERFORMER_SPEC: NodeSpec = NodeSpec {
    class: "PERFORMER_SPEC",
    label: Msg::AuthoringKindPerformerSpec,
    title: None,
    parts: &[&Part {
        fields: &[],
        sections: &[
            coded_list("roles", Msg::AuthoringSectionRoles),
            coded("function", Msg::AuthoringSectionFunction, false),
            coded("location", Msg::AuthoringSectionLocation, false),
            SectionSpec::rm(
                "organisation",
                (
                    Msg::AuthoringSectionOrganisation,
                    Msg::AuthoringEmptyOrganisation,
                ),
                "PARTY_REF",
                (false, 0),
            ),
            expression("party", Msg::AuthoringSectionParty),
        ],
    }],
};

/// `DATA_SET_SPEC`.
static DATA_SET_SPEC: NodeSpec = NodeSpec {
    class: "DATA_SET_SPEC",
    label: Msg::AuthoringKindDataSetSpec,
    title: Some("template_id"),
    parts: &[&Part {
        fields: &[
            TEMPLATE,
            FieldSpec::optional(
                "form_id",
                Msg::AuthoringFieldFormId,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &TASK_PLAN,
    &TASK_GROUP,
    &CHOICE_GROUP,
    &CHOICE_BRANCH,
    &DISCRETIONARY_ITEM,
    &PERFORMABLE_TASK,
    &SUB_PLAN_TASK,
    &HAND_OFF_TASK,
    &EXTERNAL_REQUEST_TASK,
    &SYSTEM_REQUEST_TASK,
    &DECISION_TASK,
    &ENTRY_ACTION,
    &PERFORMER_SPEC,
    &DATA_SET_SPEC,
];
