// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of the decision module form.
//!
//! They follow the CDS 3.0.0 draft's module model: master03 for the module,
//! its lifecycle, inputs, parameters, imports, dependencies and evidence
//! here; master08 for the logic in [`logic`]; master09 for the outputs,
//! actions and cards in [`outputs`]; master07 for the terminology in
//! [`terminology`]; master11 for the module's own test cases in [`cases`];
//! and master06 for the data requirements in `super::data`. Each key is the
//! class's attribute name, so a field's pointer is its member's.

use super::data::{DATA_REQUIREMENTS, NAME};
use super::plans::flag;
use super::resource::AUTHORED_RESOURCE;
use super::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape, Specs};
use crate::locale::messages::Msg;

pub mod cases;
pub mod logic;
pub mod outputs;
pub mod terminology;

/// An optional list at `key`, labelled `label`, of the classes `admits`.
#[must_use]
pub const fn list(key: &'static str, label: Msg, admits: &'static [&'static str]) -> SectionSpec {
    SectionSpec::list(key, (label, Msg::AuthoringEmptyList), admits, 0)
}

/// A required list at `key`, labelled `label`, of the class `admits`.
#[must_use]
pub const fn needed(key: &'static str, label: Msg, admits: &'static [&'static str]) -> SectionSpec {
    SectionSpec::list(key, (label, Msg::AuthoringEmptyList), admits, 1)
}

/// An optional list of names at `key`, labelled `label`, separated by
/// white space.
#[must_use]
pub const fn names(key: &'static str, label: Msg) -> FieldSpec {
    FieldSpec::optional(key, label, Shape::Identifier, Encoding::Words)
        .help(Msg::AuthoringFieldNamesHelp)
}

/// An optional list of texts or expressions at `key`, labelled `label`,
/// one to a line.
#[must_use]
pub const fn lines(key: &'static str, label: Msg) -> FieldSpec {
    FieldSpec::optional(key, label, Shape::Code, Encoding::Lines).help(Msg::AuthoringFieldLinesHelp)
}

/// A required BMM type name.
pub const TYPE: FieldSpec = FieldSpec::required(
    "type",
    Msg::AuthoringFieldType,
    Shape::Identifier,
    Encoding::Text,
);

/// A required expression.
pub const EXPRESSION: FieldSpec = FieldSpec::required(
    "expression",
    Msg::AuthoringFieldExpression,
    Shape::Code,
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

/// An `Iso8601_date` at `key`, labelled `label`.
const fn date(key: &'static str, label: Msg) -> FieldSpec {
    FieldSpec::optional(
        key,
        label,
        Shape::Identifier,
        Encoding::Wrapped("Iso8601_date"),
    )
    .help(Msg::AuthoringFieldDateHelp)
}

/// The `AUTOMATION_CEILING` values (CDS 3.0.0 draft master03, "Automation
/// ceiling and action classes").
pub const CEILINGS: &[(&str, Msg)] = &[
    ("proposal", Msg::AuthoringCeilingProposal),
    ("unattended_derived", Msg::AuthoringCeilingUnattendedDerived),
];

/// `DECISION_MODULE`, of which the server writes the `authentication` when
/// it is published.
static DECISION_MODULE: NodeSpec = NodeSpec {
    class: "DECISION_MODULE",
    label: Msg::KindModule,
    title: None,
    parts: &[
        &Part {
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
                FieldSpec::identifier("language_version", Msg::AuthoringFieldLanguageVersion)
                    .starting("3.0.0-draft"),
                RM_RELEASE,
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
                    Shape::Choice(CEILINGS),
                    Encoding::Text,
                ),
                lines("applicability", Msg::AuthoringFieldApplicability),
            ],
            sections: &[
                SectionSpec::member(
                    "lifecycle",
                    (Msg::AuthoringSectionLifecycle, Msg::AuthoringEmptyLifecycle),
                    &["LIFECYCLE_RECORD"],
                    false,
                ),
                list("inputs", Msg::AuthoringSectionInputs, &["INPUT_DEFINITION"]),
                list(
                    "parameters",
                    Msg::AuthoringSectionParameters,
                    &["PARAMETER_DEFINITION"],
                ),
                list("imports", Msg::AuthoringSectionImports, &["MODULE_IMPORT"]),
                DATA_REQUIREMENTS,
                list(
                    "definitions",
                    Msg::AuthoringSectionDefinitions,
                    &["DEFINITION"],
                ),
                list(
                    "functions",
                    Msg::AuthoringSectionFunctions,
                    &["FUNCTION_DEFINITION"],
                ),
                list(
                    "decision_tables",
                    Msg::AuthoringSectionDecisionTables,
                    &["DECISION_TABLE"],
                ),
                list("rule_sets", Msg::AuthoringSectionRuleSets, &["RULE_SET"]),
                SectionSpec::list(
                    "outputs",
                    (Msg::AuthoringSectionOutputs, Msg::AuthoringEmptyOutputs),
                    &["OUTPUT_DEFINITION"],
                    0,
                ),
                list(
                    "actions",
                    Msg::AuthoringSectionActions,
                    &["ACTION_DEFINITION"],
                ),
                list("cards", Msg::AuthoringSectionCards, &["CARD_DEFINITION"]),
                list(
                    "evidence",
                    Msg::AuthoringSectionEvidence,
                    &["EVIDENCE_REFERENCE"],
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
                list("test_cases", Msg::AuthoringSectionTestCases, &["TEST_CASE"]),
            ],
        },
        &AUTHORED_RESOURCE,
    ],
};

/// `LIFECYCLE_RECORD`.
static LIFECYCLE_RECORD: NodeSpec = NodeSpec {
    class: "LIFECYCLE_RECORD",
    label: Msg::AuthoringKindLifecycleRecord,
    title: None,
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "experimental",
                Msg::AuthoringFieldExperimental,
                Shape::Check,
                Encoding::Flag,
            )
            .starting("true"),
            date("effective_from", Msg::AuthoringFieldEffectiveFrom),
            date("effective_to", Msg::AuthoringFieldEffectiveTo),
            date("last_review_date", Msg::AuthoringFieldLastReviewDate),
            date("next_review_date", Msg::AuthoringFieldNextReviewDate),
            lines("reviewers", Msg::AuthoringFieldReviewers),
            lines("endorsers", Msg::AuthoringFieldEndorsers),
        ],
        sections: &[],
    }],
};

/// `INPUT_DEFINITION`.
static INPUT_DEFINITION: NodeSpec = NodeSpec {
    class: "INPUT_DEFINITION",
    label: Msg::AuthoringKindInputDefinition,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            TYPE,
            FieldSpec::optional(
                "min",
                Msg::AuthoringFieldMin,
                Shape::Number,
                Encoding::Integer,
            ),
            FieldSpec::optional(
                "max",
                Msg::AuthoringFieldMax,
                Shape::Number,
                Encoding::Integer,
            ),
            FieldSpec::optional(
                "data_requirement",
                Msg::AuthoringFieldDataRequirement,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "element",
                Msg::AuthoringFieldElement,
                Shape::Identifier,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// `PARAMETER_DEFINITION`.
static PARAMETER_DEFINITION: NodeSpec = NodeSpec {
    class: "PARAMETER_DEFINITION",
    label: Msg::AuthoringKindParameterDefinition,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            TYPE,
            FieldSpec::required(
                "default_value",
                Msg::AuthoringFieldDefaultValue,
                Shape::Code,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "constraint",
                Msg::AuthoringFieldConstraint,
                Shape::Code,
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// `MODULE_IMPORT`.
static MODULE_IMPORT: NodeSpec = NodeSpec {
    class: "MODULE_IMPORT",
    label: Msg::AuthoringKindModuleImport,
    title: Some("alias"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "module",
                Msg::AuthoringFieldModule,
                Shape::Identifier,
                Encoding::Wrapped("MODULE_ID"),
            ),
            FieldSpec::identifier("alias", Msg::AuthoringFieldAlias),
        ],
        sections: &[list(
            "input_bindings",
            Msg::AuthoringSectionInputBindings,
            &["VALUE_BINDING"],
        )],
    }],
};

/// `VALUE_BINDING`.
static VALUE_BINDING: NodeSpec = NodeSpec {
    class: "VALUE_BINDING",
    label: Msg::AuthoringKindValueBinding,
    title: Some("target"),
    parts: &[&Part {
        fields: &[
            FieldSpec::identifier("target", Msg::AuthoringFieldTarget),
            EXPRESSION,
        ],
        sections: &[],
    }],
};

/// `EVIDENCE_REFERENCE`.
static EVIDENCE_REFERENCE: NodeSpec = NodeSpec {
    class: "EVIDENCE_REFERENCE",
    label: Msg::AuthoringKindEvidenceReference,
    title: Some("name"),
    parts: &[&Part {
        fields: &[
            NAME,
            FieldSpec::required(
                "citation",
                Msg::AuthoringFieldCitation,
                Shape::Prose,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "uri",
                Msg::AuthoringFieldUri,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::optional(
                "quality",
                Msg::AuthoringFieldQuality,
                Shape::Choice(&[
                    ("high", Msg::AuthoringQualityHigh),
                    ("moderate", Msg::AuthoringQualityModerate),
                    ("low", Msg::AuthoringQualityLow),
                    ("very_low", Msg::AuthoringQualityVeryLow),
                ]),
                Encoding::Text,
            ),
            FieldSpec::optional(
                "strength",
                Msg::AuthoringFieldStrength,
                Shape::Choice(&[
                    ("strong", Msg::AuthoringStrengthStrong),
                    ("weak", Msg::AuthoringStrengthWeak),
                ]),
                Encoding::Text,
            ),
        ],
        sections: &[],
    }],
};

/// `DEPENDENCY_MANIFEST`.
static DEPENDENCY_MANIFEST: NodeSpec = NodeSpec {
    class: "DEPENDENCY_MANIFEST",
    label: Msg::AuthoringKindDependencies,
    title: None,
    parts: &[&Part {
        fields: &[RM_RELEASE],
        sections: &[SectionSpec::list(
            "artefacts",
            (Msg::AuthoringSectionArtefacts, Msg::AuthoringEmptyArtefacts),
            &["ARTEFACT_PIN"],
            0,
        )],
    }],
};

/// `ARTEFACT_PIN`.
static ARTEFACT_PIN: NodeSpec = NodeSpec {
    class: "ARTEFACT_PIN",
    label: Msg::AuthoringKindArtefactPin,
    title: Some("id"),
    parts: &[&Part {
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
            FieldSpec::identifier("id", Msg::AuthoringFieldId),
        ],
        sections: &[SectionSpec::member(
            "digest",
            (Msg::AuthoringSectionDigest, Msg::AuthoringEmptyMember),
            &["CONTENT_DIGEST"],
            false,
        )],
    }],
};

/// `CONTENT_DIGEST`.
static CONTENT_DIGEST: NodeSpec = NodeSpec {
    class: "CONTENT_DIGEST",
    label: Msg::AuthoringKindContentDigest,
    title: Some("algorithm"),
    parts: &[&Part {
        fields: &[
            FieldSpec::identifier("algorithm", Msg::AuthoringFieldAlgorithm).starting("sha-256"),
            FieldSpec::identifier("value", Msg::AuthoringFieldValue),
        ],
        sections: &[],
    }],
};

/// The nodes of this module.
const NODES: &[&NodeSpec] = &[
    &DECISION_MODULE,
    &LIFECYCLE_RECORD,
    &INPUT_DEFINITION,
    &PARAMETER_DEFINITION,
    &MODULE_IMPORT,
    &VALUE_BINDING,
    &EVIDENCE_REFERENCE,
    &DEPENDENCY_MANIFEST,
    &ARTEFACT_PIN,
    &CONTENT_DIGEST,
];

/// Every node of the decision module form.
pub const DECISION_MODULE_SPECS: Specs = Specs(&[
    NODES,
    logic::NODES,
    outputs::NODES,
    terminology::NODES,
    cases::NODES,
    super::data::NODES,
    super::values::NODES,
    super::resource::NODES,
    super::values::VALUES,
]);

/// A `public` member, whether an importing module may read it.
pub const PUBLIC: FieldSpec = flag("public", Msg::AuthoringFieldPublic);
