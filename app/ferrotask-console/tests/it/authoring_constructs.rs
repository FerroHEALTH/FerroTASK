// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every construct of the work plan and task definition forms (PROC 2.0.0
//! draft, "Definition model"): a definition using each one opens in its
//! form with a field for every value it holds, composes back to the same
//! canonical JSON through the dry run and the load, and a refusal of the
//! dry run on a field of each construct is drawn on that field
//! (docs/architecture.md section 12).

#![expect(
    clippy::disallowed_types,
    reason = "the tests compare the draft's JSON the console sends"
)]

use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::view::tree_form::pointer::Pointer;
use ferrohealth_ui::view::tree_form::posted::{PostedChild, PostedNode};
use ferrohealth_ui::view::tree_form::shape::{Leaf, Member};
use ferrohealth_ui::view::tree_form::{CHECK, LIST, NODE};
use ferrotask_console::authoring::rm::class_shape;
use ferrotask_console::authoring::spec::Shape;
use ferrotask_console::authoring::{Authored, definition};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;
use serde_json::Value;
use wiremock::ResponseTemplate;

use crate::authoring::{AUTHOR, field_findings, mount_dry_run, mount_load, report, sent};
use crate::authoring_kinds::mount_artefact;
use crate::lifecycle::encoded;
use crate::support::{Console, FIRST_TOKEN};

/// A work plan that uses every construct of its form.
const EVERY_PLAN: &str = include_str!("../fixtures/every_construct_work_plan.json");

/// A task definition that uses every construct of its form.
const EVERY_TASK: &str = include_str!("../fixtures/every_construct_task_definition.json");

/// A decision module that uses every construct of its form.
const EVERY_MODULE: &str = include_str!("../fixtures/every_construct_decision_module.json");

/// A work plan that holds every RM member its form draws.
const EVERY_RM_PLAN: &str = include_str!("../fixtures/every_rm_member_work_plan.json");

/// A decision module that holds every RM member its form draws.
const EVERY_RM_MODULE: &str = include_str!("../fixtures/every_rm_member_decision_module.json");

/// The empty report of a definition that would load.
const CLEAN: &str = r#"{"_type":"VALIDATION_REPORT"}"#;

/// Each form with a definition that uses every construct of it, the
/// fields a refusal is drawn on, and its complete identifier.
fn every() -> [(Authored, &'static str, &'static [&'static str], String); 5] {
    [
        (Authored::WorkPlan, EVERY_PLAN, PLAN_FIELDS),
        (Authored::TaskDefinition, EVERY_TASK, TASK_FIELDS),
        (Authored::DecisionModule, EVERY_MODULE, MODULE_FIELDS),
        (Authored::WorkPlan, EVERY_RM_PLAN, RM_PLAN_FIELDS),
        (Authored::DecisionModule, EVERY_RM_MODULE, RM_MODULE_FIELDS),
    ]
    .map(|(form, text, fields)| {
        let json: Value = serde_json::from_str(text).expect("the fixture is JSON");
        let id = json[form.id_member()]["value"]
            .as_str()
            .expect("the fixture has its identifier")
            .to_owned();
        (form, text, fields, id)
    })
}

/// Adds to `pairs` the post the tree form makes of `node` at `at`: its
/// marker, each field under its pointer, each checkbox's marker, and each
/// list's marker before its items.
fn posted(form: Authored, node: &PostedNode, at: &Pointer, pairs: &mut Vec<(String, String)>) {
    pairs.push((NODE.to_owned(), format!("{} {at}", node.kind.as_str())));
    let fields: Vec<(String, bool, String)> = match form.specs().node(node.kind.as_str()) {
        Some(spec) => spec
            .fields()
            .map(|field| {
                let value = node.value(field.key).unwrap_or(field.default);
                (
                    field.key.to_owned(),
                    matches!(field.shape, Shape::Check),
                    value.to_owned(),
                )
            })
            .collect(),
        None => class_shape(&Locale::default(), node.kind.as_str())
            .expect("an RM node the form draws")
            .members
            .iter()
            .filter_map(|member| match member {
                Member::Field(field) => Some((
                    field.key.clone(),
                    matches!(field.leaf, Leaf::Boolean),
                    node.value(&field.key).unwrap_or_default().to_owned(),
                )),
                Member::Child(_) => None,
            })
            .collect(),
    };
    for (key, check, value) in fields {
        let here = at.child(key).to_string();
        if check {
            pairs.push((CHECK.to_owned(), here.clone()));
            if value != "true" {
                continue;
            }
        }
        pairs.push((here, value));
    }
    for (key, child) in &node.children {
        let here = at.child(key.clone());
        match child {
            PostedChild::One(one) => posted(form, one, &here, pairs),
            PostedChild::List(items) => {
                pairs.push((LIST.to_owned(), here.to_string()));
                for (index, item) in items.iter().enumerate() {
                    posted(form, item, &here.index(index), pairs);
                }
            }
        }
    }
}

/// The post of the form of `form` holding the definition `text`, then the
/// button `intent`.
fn post_of(form: Authored, text: &str, intent: &str) -> Vec<(String, String)> {
    let root = definition::open(form, text, None).expect("the form draws the definition");
    let mut pairs = Vec::new();
    posted(form, &root, &Pointer::root(), &mut pairs);
    pairs.push((String::from("intent"), intent.to_owned()));
    pairs
}

/// `pairs` borrowed as the test console posts them.
fn borrowed(pairs: &[(String, String)]) -> Vec<(&str, &str)> {
    pairs
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

#[tokio::test]
async fn a_definition_using_every_construct_opens_with_a_field_for_each_value() {
    for (form, text, _, id) in every() {
        let console = Console::start().await;
        let kind = match form {
            Authored::DecisionModule => ArtefactKind::Cds,
            Authored::WorkPlan | Authored::TaskDefinition => ArtefactKind::Tp,
        };
        mount_artefact(&console, &id, kind, text).await;
        let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
        let (response, body) = console
            .get(&format!("/definitions/{}/edit", encoded(&id)), &cookie)
            .await;
        assert_eq!(StatusCode::OK, response.status(), "{form:?}");
        for (name, _) in post_of(form, text, "check") {
            if name.starts_with('/') {
                assert!(
                    body.contains(&format!("name=\"{name}\"")),
                    "{form:?} draws {name}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_definition_using_every_construct_composes_to_its_json_and_saves() {
    for (form, text, _, id) in every() {
        let console = Console::start().await;
        mount_dry_run(&console, ResponseTemplate::new(200).set_body_string(CLEAN)).await;
        mount_load(
            &console,
            ResponseTemplate::new(201).set_body_string(format!(r#"{{"uid":"{id}"}}"#)),
        )
        .await;
        let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
        let path = format!("/authoring/{}", form.segment());
        let check = post_of(form, text, "check");
        let (response, body) = console.post(&path, &cookie, &borrowed(&check)).await;
        assert_eq!(StatusCode::OK, response.status(), "{form:?}");
        assert!(body.contains("The dry run refuses nothing."), "{form:?}");
        let expected: Value = serde_json::from_str(text).expect("the fixture is JSON");
        assert_eq!(
            vec![expected.clone()],
            sent(&console, true).await,
            "{form:?}"
        );
        let save = post_of(form, text, "save");
        let (response, _) = console.post(&path, &cookie, &borrowed(&save)).await;
        assert_eq!(StatusCode::SEE_OTHER, response.status(), "{form:?}");
        assert_eq!(vec![expected], sent(&console, false).await, "{form:?}");
    }
}

/// A field of each construct of the work plan form, in the definition that
/// uses every construct.
const PLAN_FIELDS: &[&str] = &[
    "/uid",
    "/is_controlled",
    "/description/copyright",
    "/description/details/0/use",
    "/description/details/0/keywords",
    "/translations/0/accreditation",
    "/translations/0/other_contributors",
    "/context/0/initial/expression",
    "/context/4/is_mandatory",
    "/context/6/output",
    "/context/6/populating_call/query_name",
    "/context/6/populating_call/input_map/0/parameter",
    "/context/6/data_requirements/0/currency",
    "/context/6/data_requirements/0/elements/0/path",
    "/context/6/data_requirements/0/window/start_offset",
    "/context/6/data_requirements/0/order/0/element",
    "/timeline_origin/type",
    "/indications/0/value",
    "/guideline_references/0/value",
    "/plans/0/id",
    "/plans/0/performer/roles/0/value",
    "/plans/0/performer/roles/0/defining_code/code_string",
    "/plans/0/body/join",
    "/plans/0/body/members/0/call/module",
    "/plans/0/body/members/0/call/output_map/0/variable",
    "/plans/0/body/members/1/expected_duration",
    "/plans/0/body/members/1/performer/organisation/namespace",
    "/plans/0/body/members/1/performer/organisation/id/scheme",
    "/plans/0/body/members/1/capture/form_id",
    "/plans/0/body/members/1/action/template_id",
    "/plans/0/body/members/1/start/override",
    "/plans/0/body/members/1/start/events/0/states",
    "/plans/0/body/members/1/exit/hold",
    "/plans/0/body/members/1/exit/events/0/edge",
    "/plans/0/body/members/1/repeat/max_count",
    "/plans/0/body/members/1/timeout/after",
    "/plans/0/body/members/2/choice_kind",
    "/plans/0/body/members/2/branches/1/is_default",
    "/plans/0/body/members/2/branches/0/body/target_plan",
    "/plans/0/body/members/2/branches/1/body/blocking",
    "/plans/0/body/members/3/request_kind/value",
    "/plans/0/body/members/4/call/operation",
    "/plans/0/body/members/4/callback_timeout/outcome",
    "/plans/0/body/discretionary_items/0/max_additions",
    "/plans/0/timeout/at/offset",
    "/plans/1/body/members/0/start/events/0/schedule/value/formalism",
    "/plans/1/body/members/0/start/events/1/duration",
    "/plans/1/body/members/0/start/events/2/point",
    "/plans/1/body/members/0/start/events/3/kind/value",
    "/plans/1/body/members/0/start/events/4/time_of_day",
    "/plans/1/body/members/0/start/related/0/relationship",
];

/// A field of each construct of the task definition form that the work
/// plan form does not hold, in the definition that uses every construct.
const TASK_FIELDS: &[&str] = &[
    "/task_kind",
    "/archetype_details/rm_version",
    "/performer/organisation/id/value",
    "/performer/party/expression",
    "/action/ism_transition/value",
    "/action/activity/type",
    "/preconditions/0/expression",
    "/call/service/value",
];

#[tokio::test]
async fn a_refusal_on_a_field_of_each_construct_is_drawn_on_that_field() {
    for (form, text, fields, _) in every() {
        let (code, terminology) = match form {
            Authored::WorkPlan | Authored::TaskDefinition => ("D1", "openehr_proc"),
            Authored::DecisionModule => ("L-EXPR-TYPE", "openehr_cds"),
        };
        for pointer in fields {
            let console = Console::start().await;
            mount_dry_run(
                &console,
                ResponseTemplate::new(200).set_body_string(report(&[(code, terminology, pointer)])),
            )
            .await;
            let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
            let path = format!("/authoring/{}", form.segment());
            let check = post_of(form, text, "check");
            let (response, body) = console.post(&path, &cookie, &borrowed(&check)).await;
            assert_eq!(
                StatusCode::UNPROCESSABLE_ENTITY,
                response.status(),
                "{pointer}"
            );
            assert!(
                field_findings(&body, pointer).contains(&format!(">{code}<")),
                "{pointer}"
            );
        }
    }
}

/// A field of each construct of the decision module form that the other
/// forms do not hold, in the definition that uses every construct.
const MODULE_FIELDS: &[&str] = &[
    "/applicability",
    "/lifecycle/next_review_date",
    "/lifecycle/reviewers",
    "/inputs/1/max",
    "/parameters/0/constraint",
    "/imports/0/alias",
    "/definitions/0/public",
    "/functions/0/body",
    "/functions/0/parameters/0/type",
    "/decision_tables/0/hit_policy",
    "/decision_tables/0/inputs/0/allowed_values",
    "/decision_tables/0/outputs/0/type",
    "/decision_tables/0/rows/0/input_entries",
    "/rule_sets/0/policy",
    "/rule_sets/0/rules/0/condition",
    "/outputs/0/expression",
    "/actions/0/rm_class",
    "/actions/0/values/0/target",
    "/cards/0/indicator",
    "/cards/0/suggestions/0/label",
    "/cards/0/links/0/kind",
    "/evidence/0/quality",
    "/terminology/term_definitions/0/terms/1/text",
    "/terminology/code_systems/0/openehr_ids",
    "/terminology/value_sets/0/url",
    "/terminology/codes/0/display",
    "/dependencies/artefacts/2/digest/value",
    "/test_cases/0/time_zone",
    "/test_cases/0/inputs/4/value/code_string",
    "/test_cases/0/inputs/5/value/value",
    "/test_cases/0/terminology/0/answer",
    "/test_cases/0/expected_outputs/0/state",
    "/test_cases/0/expected_rule_outcomes/0/outcome",
    "/test_cases/0/expected_table_outcomes/0/rows",
];

/// A field of each RM member of the work plan form, in the work plan that
/// holds every one.
const RM_PLAN_FIELDS: &[&str] = &[
    "/guideline_references/0/value",
    "/plans/0/name/mappings/0/match",
    "/plans/0/name/language/code_string",
    "/plans/0/uid/value",
    "/plans/0/links/0/target/value",
    "/plans/0/archetype_details/rm_version",
    "/plans/0/feeder_audit/originating_system_audit/provider/name",
    "/plans/0/feeder_audit/originating_system_item_ids/0/issuer",
    "/plans/0/body/members/0/performer/organisation/id/value",
    "/plans/0/body/members/0/action/prototype/0/language/code_string",
    "/plans/0/body/members/0/action/prototype/0/data/events/0/time/value",
    "/plans/0/body/members/0/action/prototype/0/data/events/0/data/items/0/value/magnitude",
    "/plans/0/body/members/0/action/prototype/0/data/events/0/data/items/0/value/normal_range/upper/units",
];

/// A field of each RM member of the decision module form, in the module
/// that holds every one, the RM value of a test case input among them.
const RM_MODULE_FIELDS: &[&str] = &[
    "/test_cases/0/compositions/0/composer/name",
    "/test_cases/0/compositions/0/context/setting/defining_code/code_string",
    "/test_cases/0/compositions/0/content/0/data/origin/value",
    "/test_cases/0/inputs/4/value/terminology_version",
];

#[tokio::test]
async fn a_refusal_inside_an_rm_value_of_type_any_is_drawn_on_its_field() {
    let console = Console::start().await;
    let pointer = "/test_cases/0/inputs/1/value/magnitude";
    mount_dry_run(
        &console,
        ResponseTemplate::new(200).set_body_string(report(&[(
            "L-EXPR-TYPE",
            "openehr_cds",
            pointer,
        )])),
    )
    .await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let form = Authored::DecisionModule;
    let check = post_of(form, EVERY_RM_MODULE, "check");
    let path = format!("/authoring/{}", form.segment());
    let (response, body) = console.post(&path, &cookie, &borrowed(&check)).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(
        field_findings(&body, "/test_cases/0/inputs/1/value/value/magnitude")
            .contains(">L-EXPR-TYPE<"),
        "the node of an RM value holds it one member below its place"
    );
}
