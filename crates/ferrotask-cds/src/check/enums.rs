// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The enumeration members of `L-JSON-SHAPE` (CDS 3.0.0 draft, master12,
//! JSON form: "Enumerations are the literal name"): the generated codec
//! keeps a literal outside an enumeration's set as its `Other` variant, and
//! the loader refuses each one with its pointer.

use crate::check::{Ctx, items};
use crate::refusal::LoadCode;

/// An enumeration whose generated type keeps an out-of-set literal as its
/// `Other` variant.
trait Closed {
    /// Returns whether the value is a literal outside the set.
    fn is_other(&self) -> bool;
}

macro_rules! closed {
    ($($path:path),* $(,)?) => {
        $(impl Closed for $path {
            fn is_other(&self) -> bool {
                matches!(self, Self::Other(_))
            }
        })*
    };
}

closed!(
    openehr_cds::draft::cds_3_0::module::module_kind::ModuleKind,
    openehr_cds::draft::cds_3_0::module::module_lifecycle_state::ModuleLifecycleState,
    openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling,
    openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind,
    openehr_cds::draft::cds_3_0::module::signature_format::SignatureFormat,
    openehr_cds::draft::cds_3_0::module::evidence_quality::EvidenceQuality,
    openehr_cds::draft::cds_3_0::module::recommendation_strength::RecommendationStrength,
    openehr_cds::draft::cds_3_0::module::art22_ground::Art22Ground,
    openehr_cds::draft::cds_3_0::module::art9_ground::Art9Ground,
    openehr_cds::draft::cds_3_0::data::cardinality_kind::CardinalityKind,
    openehr_cds::draft::cds_3_0::data::reduction_kind::ReductionKind,
    openehr_cds::draft::cds_3_0::data::order_direction::OrderDirection,
    openehr_cds::draft::cds_3_0::logic::visibility::Visibility,
    openehr_cds::draft::cds_3_0::logic::hit_policy::HitPolicy,
    openehr_cds::draft::cds_3_0::logic::aggregation_kind::AggregationKind,
    openehr_cds::draft::cds_3_0::logic::rule_set_policy::RuleSetPolicy,
    openehr_cds::draft::cds_3_0::output::rm_entry_class::RmEntryClass,
    openehr_cds::draft::cds_3_0::output::action_kind::ActionKind,
    openehr_cds::draft::cds_3_0::output::card_indicator::CardIndicator,
    openehr_cds::draft::cds_3_0::output::selection_behavior::SelectionBehavior,
    openehr_cds::draft::cds_3_0::output::link_kind::LinkKind,
    openehr_cds::draft::cds_3_0::test::terminology_function::TerminologyFunction,
    openehr_cds::draft::cds_3_0::test::fixture_answer::FixtureAnswer,
    openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus,
    openehr_cds::draft::cds_3_0::result::value_state::ValueState,
    openehr_cds::draft::cds_3_0::result::rule_outcome_kind::RuleOutcomeKind,
);

impl Closed for openehr_cds::draft::cds_3_0::output::action_class::ActionClass {
    fn is_other(&self) -> bool {
        // NOTE: CDS 3.0.0 draft master09, ACTION_CLASS: worklist_priority and task_cancel are outside the closed list.
        matches!(
            self,
            Self::Other(_) | Self::WorklistPriority | Self::TaskCancel
        )
    }
}

/// Runs the enumeration check over the module.
pub(crate) fn check(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let mut found: Vec<String> = Vec::new();
    let mut see = |off: bool, at: String| {
        if off {
            found.push(at);
        }
    };
    see(Closed::is_other(&module.kind), "/kind".into());
    see(
        Closed::is_other(&module.lifecycle_state),
        "/lifecycle_state".into(),
    );
    see(
        Closed::is_other(&module.intended_use.automation_ceiling),
        "/intended_use/automation_ceiling".into(),
    );
    for (i, r) in items(&module.data_requirements).iter().enumerate() {
        see(
            Closed::is_other(&r.cardinality),
            format!("/data_requirements/{i}/cardinality"),
        );
        if let Some(reduction) = &r.reduction {
            see(
                Closed::is_other(reduction),
                format!("/data_requirements/{i}/reduction"),
            );
        }
        for (j, key) in items(&r.order).iter().enumerate() {
            see(
                Closed::is_other(&key.direction),
                format!("/data_requirements/{i}/order/{j}/direction"),
            );
        }
    }
    for (i, d) in items(&module.definitions).iter().enumerate() {
        see(
            Closed::is_other(&d.visibility),
            format!("/definitions/{i}/visibility"),
        );
    }
    for (i, f) in items(&module.functions).iter().enumerate() {
        see(
            Closed::is_other(&f.visibility),
            format!("/functions/{i}/visibility"),
        );
    }
    for (i, t) in items(&module.decision_tables).iter().enumerate() {
        see(
            Closed::is_other(&t.hit_policy),
            format!("/decision_tables/{i}/hit_policy"),
        );
        if let Some(aggregation) = &t.aggregation {
            see(
                Closed::is_other(aggregation),
                format!("/decision_tables/{i}/aggregation"),
            );
        }
    }
    for (i, s) in items(&module.rule_sets).iter().enumerate() {
        see(
            Closed::is_other(&s.policy),
            format!("/rule_sets/{i}/policy"),
        );
    }
    outputs(module, &mut see);
    tests(module, &mut see);
    for at in found {
        ctx.refuse(
            LoadCode::JsonShape,
            at,
            "the literal is no member of its enumeration",
        );
    }
}

/// The enumerations of the test suites' cases.
fn tests(
    module: &openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule,
    see: &mut impl FnMut(bool, String),
) {
    for (s, suite) in items(&module.test_suites).iter().enumerate() {
        for (c, case) in suite.cases.iter().enumerate() {
            let at = format!("/test_suites/{s}/cases/{c}");
            if let Some(ceiling) = &case.deployment_ceiling {
                see(
                    Closed::is_other(ceiling),
                    format!("{at}/deployment_ceiling"),
                );
            }
            if let Some(grant) = &case.grant {
                see(
                    Closed::is_other(&grant.art22_ground),
                    format!("{at}/grant/art22_ground"),
                );
                see(
                    Closed::is_other(&grant.art9_ground),
                    format!("{at}/grant/art9_ground"),
                );
            }
            for (j, fixture) in items(&case.terminology).iter().enumerate() {
                see(
                    Closed::is_other(&fixture.function),
                    format!("{at}/terminology/{j}/function"),
                );
                see(
                    Closed::is_other(&fixture.answer),
                    format!("{at}/terminology/{j}/answer"),
                );
            }
            if let Some(status) = &case.expected_status {
                see(Closed::is_other(status), format!("{at}/expected_status"));
            }
            for (j, output) in items(&case.expected_outputs).iter().enumerate() {
                see(
                    Closed::is_other(&output.state),
                    format!("{at}/expected_outputs/{j}/state"),
                );
            }
            for (j, outcome) in items(&case.expected_rule_outcomes).iter().enumerate() {
                see(
                    Closed::is_other(&outcome.outcome),
                    format!("{at}/expected_rule_outcomes/{j}/outcome"),
                );
            }
            for (j, outcome) in items(&case.expected_table_outcomes).iter().enumerate() {
                see(
                    Closed::is_other(&outcome.state),
                    format!("{at}/expected_table_outcomes/{j}/state"),
                );
            }
        }
    }
}

/// The enumerations of the outputs, actions, cards, evidence, pins and
/// signatures.
fn outputs(
    module: &openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule,
    see: &mut impl FnMut(bool, String),
) {
    for (i, o) in items(&module.outputs).iter().enumerate() {
        see(
            Closed::is_other(&o.action_class),
            format!("/outputs/{i}/action_class"),
        );
        if let Some(rm_class) = &o.rm_class {
            see(Closed::is_other(rm_class), format!("/outputs/{i}/rm_class"));
        }
    }
    for (i, a) in items(&module.actions).iter().enumerate() {
        see(Closed::is_other(&a.kind), format!("/actions/{i}/kind"));
        see(
            Closed::is_other(&a.action_class),
            format!("/actions/{i}/action_class"),
        );
        if let Some(rm_class) = &a.rm_class {
            see(Closed::is_other(rm_class), format!("/actions/{i}/rm_class"));
        }
    }
    for (i, c) in items(&module.cards).iter().enumerate() {
        see(
            Closed::is_other(&c.indicator),
            format!("/cards/{i}/indicator"),
        );
        if let Some(behavior) = &c.selection_behavior {
            see(
                Closed::is_other(behavior),
                format!("/cards/{i}/selection_behavior"),
            );
        }
        for (j, link) in items(&c.links).iter().enumerate() {
            see(
                Closed::is_other(&link.kind),
                format!("/cards/{i}/links/{j}/kind"),
            );
        }
    }
    for (i, e) in items(&module.evidence).iter().enumerate() {
        if let Some(quality) = &e.quality {
            see(Closed::is_other(quality), format!("/evidence/{i}/quality"));
        }
        if let Some(strength) = &e.strength {
            see(
                Closed::is_other(strength),
                format!("/evidence/{i}/strength"),
            );
        }
    }
    for (i, pin) in items(&module.dependencies.artefacts).iter().enumerate() {
        see(
            Closed::is_other(&pin.kind),
            format!("/dependencies/artefacts/{i}/kind"),
        );
    }
    if let Some(authentication) = &module.authentication {
        for (i, signature) in items(&authentication.signatures).iter().enumerate() {
            see(
                Closed::is_other(&signature.format),
                format!("/authentication/signatures/{i}/format"),
            );
        }
    }
}
