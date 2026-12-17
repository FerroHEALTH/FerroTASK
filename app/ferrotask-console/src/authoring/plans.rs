// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of the work plan and task definition forms.
//!
//! They follow the PROC 2.0.0 draft's definition model ("Definition model": `WORK_PLAN`,
//! `TASK_PLAN`, `TASK_GROUP`, the task classes, `DECISION_CALL`,
//! `PARAMETER_MAPPING`, the context variables and `TASK_DEFINITION`), and
//! the resource description both drafts take from BASE
//! (`RESOURCE_DESCRIPTION`). Each key is the class's attribute name, so a
//! field's pointer is its member's. The authorship and the lifecycle state
//! of the description are the console's to write (`crate::authoring`).

use super::spec::{Encoding, FieldSpec, NodeSpec, SectionSpec, Shape, Specs};
use crate::locale::messages::Msg;

/// An item's `id`, unique within the work plan.
const ID: FieldSpec = FieldSpec::required(
    "id",
    Msg::AuthoringFieldId,
    Shape::Identifier,
    Encoding::Text,
);

/// A `LOCATABLE`'s `name`, a `DV_TEXT`.
const NAME: FieldSpec = FieldSpec::required(
    "name",
    Msg::AuthoringFieldName,
    Shape::Line,
    Encoding::Wrapped("DV_TEXT"),
);

/// A `LOCATABLE`'s `archetype_node_id`.
const NODE_ID: FieldSpec = FieldSpec::required(
    "archetype_node_id",
    Msg::AuthoringFieldArchetypeNodeId,
    Shape::Identifier,
    Encoding::Text,
);

/// A definition's optional `archetype_node_id`.
const DEFINITION_NODE_ID: FieldSpec = FieldSpec::optional(
    "archetype_node_id",
    Msg::AuthoringFieldArchetypeNodeId,
    Shape::Identifier,
    Encoding::Text,
);

/// A `PLAN_ITEM`'s `required`.
const REQUIRED: FieldSpec = FieldSpec::optional(
    "required",
    Msg::AuthoringFieldRequired,
    Shape::Choice(super::spec::FLAG),
    Encoding::Flag,
);

/// A task's `description`, its instructions to the performer.
const INSTRUCTIONS: FieldSpec = FieldSpec::optional(
    "description",
    Msg::AuthoringFieldInstructions,
    Shape::Prose,
    Encoding::Wrapped("DV_TEXT"),
);

/// An `expected_duration`, an ISO 8601 duration.
const DURATION: FieldSpec = FieldSpec::optional(
    "expected_duration",
    Msg::AuthoringFieldExpectedDuration,
    Shape::Identifier,
    Encoding::Wrapped("Iso8601_duration"),
)
.help(Msg::AuthoringFieldDurationHelp);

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

/// A `PROC_DEFINITION`'s `context`.
const CONTEXT: SectionSpec = SectionSpec::list(
    "context",
    (Msg::AuthoringSectionContext, Msg::AuthoringEmptyContext),
    &["LOCAL_VARIABLE", "PARAMETER_VARIABLE"],
    0,
);

/// The classes a group's members admit.
const ITEMS: &[&str] = &["PERFORMABLE_TASK", "DECISION_TASK", "TASK_GROUP"];

/// BASE `RESOURCE_DESCRIPTION`, of which the form draws the details by
/// language; the console writes its authors and its lifecycle state.
pub static RESOURCE_DESCRIPTION: NodeSpec = NodeSpec {
    class: "RESOURCE_DESCRIPTION",
    label: Msg::AuthoringKindDescription,
    title: None,
    fields: &[],
    sections: &[SectionSpec::list(
        "details",
        (Msg::AuthoringSectionDetails, Msg::AuthoringEmptyDetails),
        &["RESOURCE_DESCRIPTION_ITEM"],
        0,
    )],
};

/// BASE `RESOURCE_DESCRIPTION_ITEM`.
pub static RESOURCE_DESCRIPTION_ITEM: NodeSpec = NodeSpec {
    class: "RESOURCE_DESCRIPTION_ITEM",
    label: Msg::AuthoringKindDescriptionItem,
    title: None,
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
};

/// `WORK_PLAN`.
static WORK_PLAN: NodeSpec = NodeSpec {
    class: "WORK_PLAN",
    label: Msg::KindPlan,
    title: None,
    fields: &[
        DEFINITION_ID,
        NAME,
        ORIGINAL_LANGUAGE,
        DEFINITION_NODE_ID,
        FieldSpec::optional(
            "subject_kind",
            Msg::AuthoringFieldSubjectKind,
            Shape::Choice(&[
                ("individual", Msg::AuthoringSubjectIndividual),
                ("group", Msg::AuthoringSubjectGroup),
            ]),
            Encoding::Text,
        ),
    ],
    sections: &[
        DESCRIPTION_SECTION,
        CONTEXT,
        SectionSpec::list(
            "plans",
            (Msg::AuthoringSectionPlans, Msg::AuthoringEmptyPlans),
            &["TASK_PLAN"],
            1,
        ),
    ],
};

/// `TASK_PLAN`.
static TASK_PLAN: NodeSpec = NodeSpec {
    class: "TASK_PLAN",
    label: Msg::AuthoringKindTaskPlan,
    title: Some("id"),
    fields: &[ID, NAME, NODE_ID],
    sections: &[SectionSpec::member(
        "body",
        (Msg::AuthoringSectionBody, Msg::AuthoringEmptyBody),
        &["TASK_GROUP"],
        true,
    )],
};

/// `TASK_GROUP`.
static TASK_GROUP: NodeSpec = NodeSpec {
    class: "TASK_GROUP",
    label: Msg::AuthoringKindTaskGroup,
    title: Some("id"),
    fields: &[
        ID,
        NAME,
        NODE_ID,
        REQUIRED,
        FieldSpec::optional(
            "ordering",
            Msg::AuthoringFieldOrdering,
            Shape::Choice(&[
                ("sequential", Msg::AuthoringOrderingSequential),
                ("parallel", Msg::AuthoringOrderingParallel),
            ]),
            Encoding::Text,
        ),
        FieldSpec::optional(
            "join",
            Msg::AuthoringFieldJoin,
            Shape::Choice(&[
                ("all", Msg::AuthoringJoinAll),
                ("any", Msg::AuthoringJoinAny),
                ("count", Msg::AuthoringJoinCount),
            ]),
            Encoding::Text,
        ),
        FieldSpec::optional(
            "join_count",
            Msg::AuthoringFieldJoinCount,
            Shape::Number,
            Encoding::Integer,
        ),
    ],
    sections: &[SectionSpec::list(
        "members",
        (Msg::AuthoringSectionMembers, Msg::AuthoringEmptyMembers),
        ITEMS,
        1,
    )],
};

/// `PERFORMABLE_TASK`.
static PERFORMABLE_TASK: NodeSpec = NodeSpec {
    class: "PERFORMABLE_TASK",
    label: Msg::AuthoringKindPerformableTask,
    title: Some("id"),
    fields: &[
        ID,
        NAME,
        NODE_ID,
        REQUIRED,
        INSTRUCTIONS,
        FieldSpec::optional(
            "definition_ref",
            Msg::AuthoringFieldDefinitionRef,
            Shape::Identifier,
            Encoding::Wrapped("DEFINITION_ID"),
        ),
        DURATION,
    ],
    sections: &[],
};

/// `DECISION_TASK`.
static DECISION_TASK: NodeSpec = NodeSpec {
    class: "DECISION_TASK",
    label: Msg::AuthoringKindDecisionTask,
    title: Some("id"),
    fields: &[ID, NAME, NODE_ID, REQUIRED, INSTRUCTIONS],
    sections: &[SectionSpec::member(
        "call",
        (Msg::AuthoringSectionCall, Msg::AuthoringEmptyCall),
        &["DECISION_CALL"],
        true,
    )],
};

/// `DECISION_CALL`.
static DECISION_CALL: NodeSpec = NodeSpec {
    class: "DECISION_CALL",
    label: Msg::AuthoringKindDecisionCall,
    title: None,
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
    sections: &[
        SectionSpec::list(
            "input_map",
            (Msg::AuthoringSectionInputMap, Msg::AuthoringEmptyInputMap),
            &["PARAMETER_MAPPING"],
            0,
        ),
        SectionSpec::list(
            "output_map",
            (Msg::AuthoringSectionOutputMap, Msg::AuthoringEmptyOutputMap),
            &["PARAMETER_MAPPING"],
            0,
        ),
    ],
};

/// `PARAMETER_MAPPING`, by variable.
static PARAMETER_MAPPING: NodeSpec = NodeSpec {
    class: "PARAMETER_MAPPING",
    label: Msg::AuthoringKindParameterMapping,
    title: Some("parameter"),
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
    sections: &[],
};

/// A `CONTEXT_VARIABLE`'s `name`.
const VARIABLE_NAME: FieldSpec = FieldSpec::required(
    "name",
    Msg::AuthoringFieldName,
    Shape::Identifier,
    Encoding::Text,
);

/// A `CONTEXT_VARIABLE`'s `type`.
const VARIABLE_TYPE: FieldSpec = FieldSpec::required(
    "type",
    Msg::AuthoringFieldType,
    Shape::Identifier,
    Encoding::Text,
);

/// A `CONTEXT_VARIABLE`'s `patient_derived`.
const PATIENT_DERIVED: FieldSpec = FieldSpec::optional(
    "patient_derived",
    Msg::AuthoringFieldPatientDerived,
    Shape::Choice(super::spec::FLAG),
    Encoding::Flag,
);

/// `LOCAL_VARIABLE`.
static LOCAL_VARIABLE: NodeSpec = NodeSpec {
    class: "LOCAL_VARIABLE",
    label: Msg::AuthoringKindLocalVariable,
    title: Some("name"),
    fields: &[VARIABLE_NAME, VARIABLE_TYPE, DESCRIPTION, PATIENT_DERIVED],
    sections: &[],
};

/// `PARAMETER_VARIABLE`.
static PARAMETER_VARIABLE: NodeSpec = NodeSpec {
    class: "PARAMETER_VARIABLE",
    label: Msg::AuthoringKindParameterVariable,
    title: Some("name"),
    fields: &[
        VARIABLE_NAME,
        VARIABLE_TYPE,
        DESCRIPTION,
        PATIENT_DERIVED,
        FieldSpec::optional(
            "is_mandatory",
            Msg::AuthoringFieldIsMandatory,
            Shape::Choice(super::spec::FLAG),
            Encoding::Flag,
        ),
    ],
    sections: &[],
};

/// `TASK_DEFINITION`.
static TASK_DEFINITION: NodeSpec = NodeSpec {
    class: "TASK_DEFINITION",
    label: Msg::AuthoringKindTaskDefinition,
    title: None,
    fields: &[
        DEFINITION_ID,
        NAME,
        ORIGINAL_LANGUAGE,
        DEFINITION_NODE_ID,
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
        DURATION,
    ],
    sections: &[DESCRIPTION_SECTION, CONTEXT],
};

/// Every node of the work plan form, its root first.
pub const WORK_PLAN_SPECS: Specs = Specs(&[
    &WORK_PLAN,
    &RESOURCE_DESCRIPTION,
    &RESOURCE_DESCRIPTION_ITEM,
    &LOCAL_VARIABLE,
    &PARAMETER_VARIABLE,
    &TASK_PLAN,
    &TASK_GROUP,
    &PERFORMABLE_TASK,
    &DECISION_TASK,
    &DECISION_CALL,
    &PARAMETER_MAPPING,
]);

/// Every node of the task definition form, its root first.
pub const TASK_DEFINITION_SPECS: Specs = Specs(&[
    &TASK_DEFINITION,
    &RESOURCE_DESCRIPTION,
    &RESOURCE_DESCRIPTION_ITEM,
    &LOCAL_VARIABLE,
    &PARAMETER_VARIABLE,
]);
