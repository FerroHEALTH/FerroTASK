// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of the decision module form.
//!
//! They follow the CDS 3.0.0 draft's module model (master03 `DECISION_MODULE` and `LIFECYCLE_RECORD`,
//! master06 `DATA_REQUIREMENT` and `ELEMENT_BINDING`, master09
//! `OUTPUT_DEFINITION`, master07 `MODULE_TERMINOLOGY`, `TERM_SET` and
//! `TERM`, and master03 `DEPENDENCY_MANIFEST` and `ARTEFACT_PIN`). Each key
//! is the class's attribute name, so a field's pointer is its member's.

use super::plans::{
    DESCRIPTION, DESCRIPTION_SECTION, ORIGINAL_LANGUAGE, RESOURCE_DESCRIPTION,
    RESOURCE_DESCRIPTION_ITEM,
};
use super::spec::{Encoding, FieldSpec, NodeSpec, SectionSpec, Shape, Specs};
use crate::locale::messages::Msg;

/// A member's `name`, an identifier.
const NAME: FieldSpec = FieldSpec::required(
    "name",
    Msg::AuthoringFieldName,
    Shape::Identifier,
    Encoding::Text,
);

/// An RM release, such as `1.2.0`.
const RM_RELEASE: FieldSpec = FieldSpec::required(
    "rm_release",
    Msg::AuthoringFieldRmRelease,
    Shape::Identifier,
    Encoding::Text,
)
.starting("1.2.0");

/// `DECISION_MODULE`.
static DECISION_MODULE: NodeSpec = NodeSpec {
    class: "DECISION_MODULE",
    label: Msg::KindModule,
    title: None,
    fields: &[
        FieldSpec::required(
            "id",
            Msg::AuthoringFieldDefinitionId,
            Shape::Identifier,
            Encoding::Wrapped("MODULE_ID"),
        )
        .help(Msg::AuthoringFieldDefinitionIdHelp),
        FieldSpec::required(
            "kind",
            Msg::AuthoringFieldModuleKind,
            Shape::Choice(&[
                ("calculator", Msg::AuthoringModuleCalculator),
                ("decision", Msg::AuthoringModuleDecision),
                ("library", Msg::AuthoringModuleLibrary),
            ]),
            Encoding::Text,
        )
        .starting("calculator"),
        FieldSpec::required(
            "language_version",
            Msg::AuthoringFieldLanguageVersion,
            Shape::Identifier,
            Encoding::Text,
        )
        .starting("3.0.0-draft"),
        RM_RELEASE,
        ORIGINAL_LANGUAGE,
        FieldSpec::optional(
            "population",
            Msg::AuthoringFieldPopulation,
            Shape::Identifier,
            Encoding::Text,
        ),
        FieldSpec::optional(
            "intended_users",
            Msg::AuthoringFieldIntendedUsers,
            Shape::Identifier,
            Encoding::Words,
        )
        .help(Msg::AuthoringFieldCodesHelp),
        FieldSpec::optional(
            "automation_ceiling",
            Msg::AuthoringFieldAutomationCeiling,
            Shape::Choice(&[
                ("proposal", Msg::AuthoringCeilingProposal),
                ("unattended_derived", Msg::AuthoringCeilingUnattendedDerived),
            ]),
            Encoding::Text,
        ),
    ],
    sections: &[
        DESCRIPTION_SECTION,
        SectionSpec::member(
            "lifecycle",
            (Msg::AuthoringSectionLifecycle, Msg::AuthoringEmptyLifecycle),
            &["LIFECYCLE_RECORD"],
            false,
        ),
        SectionSpec::list(
            "data_requirements",
            (
                Msg::AuthoringSectionDataRequirements,
                Msg::AuthoringEmptyDataRequirements,
            ),
            &["DATA_REQUIREMENT"],
            0,
        ),
        SectionSpec::list(
            "outputs",
            (Msg::AuthoringSectionOutputs, Msg::AuthoringEmptyOutputs),
            &["OUTPUT_DEFINITION"],
            0,
        ),
        SectionSpec::member(
            "terminology",
            (
                Msg::AuthoringSectionTerminology,
                Msg::AuthoringEmptyTerminology,
            ),
            &["MODULE_TERMINOLOGY"],
            true,
        ),
        SectionSpec::member(
            "dependencies",
            (
                Msg::AuthoringSectionDependencies,
                Msg::AuthoringEmptyDependencies,
            ),
            &["DEPENDENCY_MANIFEST"],
            true,
        ),
    ],
};

/// `LIFECYCLE_RECORD`.
static LIFECYCLE_RECORD: NodeSpec = NodeSpec {
    class: "LIFECYCLE_RECORD",
    label: Msg::AuthoringKindLifecycleRecord,
    title: None,
    fields: &[FieldSpec::required(
        "experimental",
        Msg::AuthoringFieldExperimental,
        Shape::Check,
        Encoding::Flag,
    )
    .starting("true")],
    sections: &[],
};

/// `DATA_REQUIREMENT`.
static DATA_REQUIREMENT: NodeSpec = NodeSpec {
    class: "DATA_REQUIREMENT",
    label: Msg::AuthoringKindDataRequirement,
    title: Some("name"),
    fields: &[
        NAME,
        FieldSpec::required(
            "archetype_id",
            Msg::AuthoringFieldArchetypeId,
            Shape::Identifier,
            Encoding::Text,
        ),
        FieldSpec::optional(
            "template_id",
            Msg::AuthoringFieldTemplateId,
            Shape::Identifier,
            Encoding::Text,
        ),
        FieldSpec::required(
            "cardinality",
            Msg::AuthoringFieldCardinality,
            Shape::Choice(&[
                ("one", Msg::AuthoringCardinalityOne),
                ("many", Msg::AuthoringCardinalityMany),
            ]),
            Encoding::Text,
        )
        .starting("one"),
    ],
    sections: &[SectionSpec::list(
        "elements",
        (Msg::AuthoringSectionElements, Msg::AuthoringEmptyElements),
        &["ELEMENT_BINDING"],
        1,
    )],
};

/// `ELEMENT_BINDING`.
static ELEMENT_BINDING: NodeSpec = NodeSpec {
    class: "ELEMENT_BINDING",
    label: Msg::AuthoringKindElementBinding,
    title: Some("name"),
    fields: &[
        NAME,
        FieldSpec::required("path", Msg::AuthoringFieldPath, Shape::Code, Encoding::Text),
        FieldSpec::required(
            "rm_type",
            Msg::AuthoringFieldRmType,
            Shape::Identifier,
            Encoding::Text,
        ),
    ],
    sections: &[],
};

/// `OUTPUT_DEFINITION`.
static OUTPUT_DEFINITION: NodeSpec = NodeSpec {
    class: "OUTPUT_DEFINITION",
    label: Msg::AuthoringKindOutputDefinition,
    title: Some("name"),
    fields: &[
        NAME,
        FieldSpec::required(
            "type",
            Msg::AuthoringFieldType,
            Shape::Identifier,
            Encoding::Text,
        ),
        FieldSpec::required(
            "expression",
            Msg::AuthoringFieldExpression,
            Shape::Code,
            Encoding::Text,
        ),
        FieldSpec::optional(
            "action_class",
            Msg::AuthoringFieldActionClass,
            Shape::Choice(&[
                ("order", Msg::AuthoringClassOrder),
                ("order_cancel", Msg::AuthoringClassOrderCancel),
                ("discharge_transfer", Msg::AuthoringClassDischargeTransfer),
                ("dose_change", Msg::AuthoringClassDoseChange),
                ("score", Msg::AuthoringClassScore),
                ("observation_note", Msg::AuthoringClassObservationNote),
                ("logistics", Msg::AuthoringClassLogistics),
                ("other_clinical", Msg::AuthoringClassOtherClinical),
            ]),
            Encoding::Text,
        ),
    ],
    sections: &[],
};

/// `MODULE_TERMINOLOGY`.
static MODULE_TERMINOLOGY: NodeSpec = NodeSpec {
    class: "MODULE_TERMINOLOGY",
    label: Msg::AuthoringKindTerminology,
    title: None,
    fields: &[],
    sections: &[SectionSpec::list(
        "term_definitions",
        (Msg::AuthoringSectionTermSets, Msg::AuthoringEmptyTermSets),
        &["TERM_SET"],
        1,
    )],
};

/// `TERM_SET`.
static TERM_SET: NodeSpec = NodeSpec {
    class: "TERM_SET",
    label: Msg::AuthoringKindTermSet,
    title: Some("language"),
    fields: &[FieldSpec::required(
        "language",
        Msg::AuthoringFieldLanguage,
        Shape::Identifier,
        Encoding::Text,
    )
    .help(Msg::AuthoringFieldLanguageHelp)
    .starting("en")],
    sections: &[SectionSpec::list(
        "terms",
        (Msg::AuthoringSectionTerms, Msg::AuthoringEmptyTerms),
        &["TERM"],
        1,
    )],
};

/// `TERM`.
static TERM: NodeSpec = NodeSpec {
    class: "TERM",
    label: Msg::AuthoringKindTerm,
    title: Some("code"),
    fields: &[
        FieldSpec::required(
            "code",
            Msg::AuthoringFieldCode,
            Shape::Identifier,
            Encoding::Text,
        ),
        FieldSpec::required("text", Msg::AuthoringFieldText, Shape::Line, Encoding::Text),
        DESCRIPTION,
    ],
    sections: &[],
};

/// `DEPENDENCY_MANIFEST`.
static DEPENDENCY_MANIFEST: NodeSpec = NodeSpec {
    class: "DEPENDENCY_MANIFEST",
    label: Msg::AuthoringKindDependencies,
    title: None,
    fields: &[RM_RELEASE],
    sections: &[SectionSpec::list(
        "artefacts",
        (Msg::AuthoringSectionArtefacts, Msg::AuthoringEmptyArtefacts),
        &["ARTEFACT_PIN"],
        0,
    )],
};

/// `ARTEFACT_PIN`.
static ARTEFACT_PIN: NodeSpec = NodeSpec {
    class: "ARTEFACT_PIN",
    label: Msg::AuthoringKindArtefactPin,
    title: Some("id"),
    fields: &[
        FieldSpec::required(
            "kind",
            Msg::AuthoringFieldArtefactKind,
            Shape::Choice(&[
                ("archetype", Msg::AuthoringPinArchetype),
                ("operational_template", Msg::AuthoringPinOperationalTemplate),
                ("work_plan", Msg::AuthoringPinWorkPlan),
                ("module", Msg::AuthoringPinModule),
            ]),
            Encoding::Text,
        )
        .starting("archetype"),
        FieldSpec::required(
            "id",
            Msg::AuthoringFieldId,
            Shape::Identifier,
            Encoding::Text,
        ),
    ],
    sections: &[],
};

/// Every node of the decision module form, its root first.
pub const DECISION_MODULE_SPECS: Specs = Specs(&[
    &DECISION_MODULE,
    &RESOURCE_DESCRIPTION,
    &RESOURCE_DESCRIPTION_ITEM,
    &LIFECYCLE_RECORD,
    &DATA_REQUIREMENT,
    &ELEMENT_BINDING,
    &OUTPUT_DEFINITION,
    &MODULE_TERMINOLOGY,
    &TERM_SET,
    &TERM,
    &DEPENDENCY_MANIFEST,
    &ARTEFACT_PIN,
]);
