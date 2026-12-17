// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The authoring forms of the definitions area (`docs/architecture.md` section 12).
//!
//! A work plan, a task definition and a decision module are each written
//! in FerroUI's tree form over its draft's definition model.
//!
//! A posted form becomes the draft's JSON at the seam of [`wire`], which
//! the generated model of `openehr-proc` or `openehr-cds` then reads, so
//! what the console sends is the model's own canonical JSON and a part the
//! model refuses is named by its place. The console writes the authorship
//! and the lifecycle state of the description itself: the signed-in person
//! is the original author of a new definition and a contributor to a new
//! version of another's, and the state is the one the identifier's version
//! modifier requires. The server's dry run answers each refusal with its
//! JSON Pointer, which is the place of the field or node that holds it.

#![expect(
    clippy::disallowed_types,
    reason = "the wire seam: the draft's JSON is completed with its authorship before the generated model reads it"
)]

use ferrohealth_ui::view::tree_form::pointer::Pointer;
use ferrohealth_ui::view::tree_form::posted::PostedNode;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde_json::value::RawValue;
use serde_json::{Map, Value};

use crate::locale::messages::Msg;

pub mod authorship;
pub mod data;
pub mod findings;
pub mod modules;
pub mod plans;
pub mod resource;
pub mod spec;
pub mod values;
pub mod wire;

use authorship::{Authorship, authored_state};
use spec::{NodeSpec, Specs};

/// A kind of definition the console authors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authored {
    /// A PROC 2.0.0 draft `WORK_PLAN`.
    WorkPlan,
    /// A PROC 2.0.0 draft `TASK_DEFINITION`.
    TaskDefinition,
    /// A CDS 3.0.0 draft `DECISION_MODULE`.
    DecisionModule,
}

impl Authored {
    /// Every form, with the segment of its address.
    const ALL: [(Self, &'static str); 3] = [
        (Self::WorkPlan, "work-plan"),
        (Self::TaskDefinition, "task-definition"),
        (Self::DecisionModule, "decision-module"),
    ];

    /// The segment of the form's address.
    #[must_use]
    pub fn segment(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(form, _)| *form == self)
            .map_or("", |(_, segment)| segment)
    }

    /// The form the segment `segment` names.
    #[must_use]
    pub fn named(segment: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, named)| *named == segment)
            .map(|(form, _)| *form)
    }

    /// The form of a definition whose root class is `class`.
    #[must_use]
    pub fn of_class(class: &str) -> Option<Self> {
        [Self::WorkPlan, Self::TaskDefinition, Self::DecisionModule]
            .into_iter()
            .find(|form| form.class() == class)
    }

    /// The draft class of the form's root.
    #[must_use]
    pub const fn class(self) -> &'static str {
        match self {
            Self::WorkPlan => "WORK_PLAN",
            Self::TaskDefinition => "TASK_DEFINITION",
            Self::DecisionModule => "DECISION_MODULE",
        }
    }

    /// Every node the form draws.
    #[must_use]
    pub const fn specs(self) -> Specs {
        match self {
            Self::WorkPlan | Self::TaskDefinition => plans::PROC_SPECS,
            Self::DecisionModule => modules::DECISION_MODULE_SPECS,
        }
    }

    /// The node of the form's root.
    #[must_use]
    pub fn root(self) -> Option<&'static NodeSpec> {
        self.specs().node(self.class())
    }

    /// The title of the form for a new definition.
    #[must_use]
    pub const fn title(self) -> Msg {
        match self {
            Self::WorkPlan => Msg::AuthoringTitleWorkPlan,
            Self::TaskDefinition => Msg::AuthoringTitleTaskDefinition,
            Self::DecisionModule => Msg::AuthoringTitleDecisionModule,
        }
    }

    /// The root member that holds the complete identifier in its `value`
    /// (PROC 2.0.0 draft, `PROC_DEFINITION.definition_id`; CDS 3.0.0 draft,
    /// `DECISION_MODULE.id`).
    #[must_use]
    pub const fn id_member(self) -> &'static str {
        match self {
            Self::WorkPlan | Self::TaskDefinition => "definition_id",
            Self::DecisionModule => "id",
        }
    }

    /// The tree of a new definition of this form.
    #[must_use]
    pub fn blank(self) -> Option<PostedNode> {
        self.root().map(|root| spec::blank(self.specs(), root))
    }
}

/// The tree that draws the definition `json` of `form`, under `id` when it
/// names a new version, its authorship, state and signatures left for the console
/// to write again.
///
/// # Errors
///
/// The pointer of the first place the form does not draw, the root for a
/// definition the draft's model does not read.
pub fn open(form: Authored, json: &str, id: Option<&str>) -> Result<PostedNode, Pointer> {
    let mut value = typed(
        form,
        &serde_json::from_str::<Value>(json).map_err(|_unread| Pointer::root())?,
    )
    .map_err(|_unread| Pointer::root())
    .and_then(|canonical| {
        serde_json::from_str::<Value>(canonical.get()).map_err(|_unread| Pointer::root())
    })?;
    let members = value.as_object_mut().ok_or_else(Pointer::root)?;
    // NOTE: PROC 2.0.0 draft, "Approval and publication": a new version is new content, so the signatures over the old digest are not carried.
    members.remove("authentication");
    if let Some(description) = members
        .get_mut("description")
        .and_then(Value::as_object_mut)
    {
        for written in ["original_author", "other_contributors", "lifecycle_state"] {
            description.remove(written);
        }
    }
    if let (Some(id), Some(identifier)) = (
        id,
        members
            .get_mut(form.id_member())
            .and_then(Value::as_object_mut),
    ) {
        identifier.insert(String::from("value"), Value::from(id));
    }
    wire::from_json(form.specs(), &value, &[form.class()], &Pointer::root())
}

/// The draft's JSON of the posted `root` of `form` with `authorship`, read
/// through the draft's generated model, as the server takes it.
///
/// # Errors
///
/// The findings, in the console's own words and with no code, of every
/// place that does not read: a value the form never posts, an identifier
/// whose version label names no state the console authors, and a part the
/// draft's model refuses.
pub fn compose(
    form: Authored,
    root: &PostedNode,
    authorship: &Authorship,
) -> Result<Box<RawValue>, Vec<Unplaced>> {
    let mut value = wire::to_json(form.specs(), root, &Pointer::root()).map_err(|unread| {
        unread
            .into_iter()
            .map(|place| Unplaced {
                pointer: place.pointer,
                words: place.words,
            })
            .collect::<Vec<_>>()
    })?;
    let id_at = Pointer::root().child(form.id_member());
    let state = value
        .get(form.id_member())
        .and_then(|identifier| identifier.get("value"))
        .and_then(Value::as_str)
        .and_then(authored_state)
        .ok_or_else(|| {
            vec![Unplaced {
                pointer: id_at,
                words: Msg::AuthoringFindingLabel,
            }]
        })?;
    if let Some(members) = value.as_object_mut() {
        let description = members.entry("description").or_insert_with(|| {
            let mut described = Map::new();
            described.insert(String::from("_type"), Value::from("RESOURCE_DESCRIPTION"));
            Value::Object(described)
        });
        if let Some(described) = description.as_object_mut() {
            let mut author = Map::new();
            author.insert(
                String::from("name"),
                Value::from(authorship.original_author.as_str()),
            );
            described.insert(String::from("original_author"), Value::Object(author));
            if !authorship.other_contributors.is_empty() {
                described.insert(
                    String::from("other_contributors"),
                    Value::from(authorship.other_contributors.clone()),
                );
            }
            described.insert(String::from("lifecycle_state"), Value::from(state));
        }
    }
    typed(form, &value).map_err(|pointer| {
        vec![Unplaced {
            pointer,
            words: Msg::AuthoringFindingUnread,
        }]
    })
}

/// `value` read through the generated model of `form`'s draft and written
/// again in its canonical JSON.
///
/// # Errors
///
/// The pointer of the place the model refuses.
fn typed(form: Authored, value: &Value) -> Result<Box<RawValue>, Pointer> {
    let refused =
        |error: serde_path_to_error::Error<serde_json::Error>| wire::pointer_of(error.path());
    let written = match form {
        Authored::WorkPlan | Authored::TaskDefinition => {
            let definition: ProcDefinition =
                serde_path_to_error::deserialize(value).map_err(refused)?;
            let matches = matches!(
                (form, &definition),
                (Authored::WorkPlan, ProcDefinition::WorkPlan(_))
                    | (Authored::TaskDefinition, ProcDefinition::TaskDefinition(_))
            );
            if !matches {
                return Err(Pointer::root());
            }
            serde_json::value::to_raw_value(&definition)
        }
        Authored::DecisionModule => {
            let module: DecisionModule =
                serde_path_to_error::deserialize(value).map_err(refused)?;
            serde_json::value::to_raw_value(&module)
        }
    };
    written.map_err(|_unread| Pointer::root())
}

/// A place the console itself refuses, before any call: its pointer and
/// what is wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unplaced {
    /// The place's JSON Pointer.
    pub pointer: Pointer,
    /// What is wrong with it.
    pub words: Msg,
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "the tests compare the draft's JSON the forms write"
    )]

    use ferrohealth_ui::view::tree_form::pointer::Pointer;
    use ferrohealth_ui::view::tree_form::posted::PostedChild;
    use serde_json::Value;

    use super::{Authored, Authorship, compose, open, spec, wire};
    use crate::locale::messages::Msg;

    /// The work plan the console test authors, as the console sends it.
    const AUTHORED: &str = include_str!("../../tests/fixtures/authored_work_plan.json");

    /// A work plan that uses every construct of its form.
    const EVERY_PLAN: &str = include_str!("../../tests/fixtures/every_construct_work_plan.json");

    /// A task definition that uses every construct of its form.
    const EVERY_TASK: &str =
        include_str!("../../tests/fixtures/every_construct_task_definition.json");

    /// A decision module that uses every construct of its form.
    const EVERY_MODULE: &str =
        include_str!("../../tests/fixtures/every_construct_decision_module.json");

    fn json(text: &str) -> Value {
        serde_json::from_str(text).expect("the text is JSON")
    }

    #[test]
    fn an_authored_plan_opens_and_composes_to_the_same_json() {
        let root = open(Authored::WorkPlan, AUTHORED, None).expect("the form draws the plan");
        let body = compose(
            Authored::WorkPlan,
            &root,
            &Authorship::new("Synthetic Author"),
        )
        .expect("the plan composes");
        assert_eq!(json(AUTHORED), json(body.get()));
        assert_eq!(
            Some("Synthetic Author"),
            Authorship::of(Authored::WorkPlan, body.get())
                .as_ref()
                .map(|authorship| authorship.original_author.as_str())
        );
    }

    #[test]
    fn a_new_version_takes_its_identifier_and_drops_its_signatures() {
        let mut signed = json(AUTHORED);
        signed["authentication"] = serde_json::json!({"_type": "ARTEFACT_AUTHENTICATION"});
        let id = "org.example.hospital::openEHR-PROC-WORK_PLAN.authored_round.v1.0.0-rc.2";
        let root = open(Authored::WorkPlan, AUTHORED, Some(id)).expect("the form draws the plan");
        assert_eq!(Some(id), root.value("definition_id"));
        assert!(root.value("authentication").is_none());
    }

    #[test]
    fn a_definition_using_every_construct_opens_and_composes_to_the_same_json() {
        for (form, text) in [
            (Authored::WorkPlan, EVERY_PLAN),
            (Authored::TaskDefinition, EVERY_TASK),
            (Authored::DecisionModule, EVERY_MODULE),
        ] {
            let root = open(form, text, None).expect("the form draws every construct");
            assert!(spec::drawn_by(form.specs(), &root), "{form:?}");
            let body = compose(form, &root, &Authorship::new("Synthetic Author"))
                .expect("the definition composes");
            assert_eq!(json(text), json(body.get()), "{form:?}");
        }
    }

    #[test]
    fn a_value_no_field_holds_opens_in_no_form() {
        let mut coded = json(AUTHORED);
        coded["plans"][0]["body"]["members"][0]["name"] = serde_json::json!({
            "_type": "DV_CODED_TEXT", "value": "Record",
            "defining_code": {"terminology_id": {"value": "local"}, "code_string": "at1"}
        });
        assert!(open(Authored::WorkPlan, &coded.to_string(), None).is_err());
    }

    #[test]
    fn a_hash_member_that_does_not_read_is_named_by_its_place() {
        let specs = Authored::WorkPlan.specs();
        let mut numbered = json(EVERY_PLAN);
        numbered["description"]["other_details"]["audience"] = serde_json::json!(3);
        assert!(open(Authored::WorkPlan, &numbered.to_string(), None).is_err());
        let description = |mut plan: Value| {
            let mut described = plan["description"].take();
            if let Some(members) = described.as_object_mut() {
                members.retain(|key, _| key != "original_author" && key != "lifecycle_state");
            }
            described
        };
        let at = Pointer::root().child("description");
        let refused = wire::from_json(
            specs,
            &description(numbered),
            &["RESOURCE_DESCRIPTION"],
            &at,
        )
        .expect_err("a number is no text");
        assert_eq!("/description/other_details/audience", refused.to_string());
        let mut listed = json(EVERY_PLAN);
        listed["description"]["references"] = serde_json::json!(["A synthetic reference."]);
        let refused = wire::from_json(specs, &description(listed), &["RESOURCE_DESCRIPTION"], &at)
            .expect_err("a list is no hash");
        assert_eq!("/description/references", refused.to_string());
    }

    #[test]
    fn two_entries_of_one_hash_with_the_same_key_are_refused_on_the_second() {
        let mut root = open(Authored::WorkPlan, EVERY_PLAN, None).expect("the form draws the plan");
        let Some((_, PostedChild::One(description))) = root
            .children
            .iter_mut()
            .find(|(key, _)| key == "description")
        else {
            panic!("the plan has its description");
        };
        let Some((_, PostedChild::List(entries))) = description
            .children
            .iter_mut()
            .find(|(key, _)| key == "references")
        else {
            panic!("the description has its references");
        };
        let mut twin = entries[1].clone();
        twin.values.retain(|(key, _)| key != "key");
        twin.values.push((String::from("key"), String::from("1")));
        entries[1] = twin;
        let refused = compose(
            Authored::WorkPlan,
            &root,
            &Authorship::new("Synthetic Author"),
        )
        .expect_err("a key used twice is refused");
        assert_eq!(1, refused.len());
        assert_eq!(
            "/description/references/1/key",
            refused[0].pointer.to_string()
        );
        assert_eq!(Msg::AuthoringFindingDuplicateKey, refused[0].words);
    }

    #[test]
    fn an_identifier_of_no_authored_state_is_refused_on_its_field() {
        let root = open(
            Authored::WorkPlan,
            AUTHORED,
            Some("org.example.hospital::openEHR-PROC-WORK_PLAN.authored_round.v1.0.0"),
        )
        .expect("the form draws the plan");
        let refused = compose(
            Authored::WorkPlan,
            &root,
            &Authorship::new("Synthetic Author"),
        )
        .expect_err("a published identifier is refused");
        assert_eq!(1, refused.len());
        assert_eq!("/definition_id", refused[0].pointer.to_string());
        assert_eq!(Msg::AuthoringFindingLabel, refused[0].words);
    }

    #[test]
    fn a_count_that_is_no_number_is_refused_on_its_field() {
        let mut root = open(Authored::WorkPlan, AUTHORED, None).expect("the form draws the plan");
        let Some((_, PostedChild::List(plans))) =
            root.children.iter_mut().find(|(key, _)| key == "plans")
        else {
            panic!("the plan has its plans");
        };
        let Some((_, PostedChild::One(body))) =
            plans[0].children.iter_mut().find(|(key, _)| key == "body")
        else {
            panic!("the plan has its body");
        };
        body.values.retain(|(key, _)| key != "join_count");
        body.values
            .push((String::from("join_count"), String::from("several")));
        let refused = compose(
            Authored::WorkPlan,
            &root,
            &Authorship::new("Synthetic Author"),
        )
        .expect_err("a count that is no number is refused");
        assert_eq!("/plans/0/body/join_count", refused[0].pointer.to_string());
        assert_eq!(Msg::AuthoringFindingNumber, refused[0].words);
    }

    #[test]
    fn a_part_the_model_refuses_is_named_by_its_place() {
        let mut root = open(Authored::WorkPlan, AUTHORED, None).expect("the form draws the plan");
        root.children.retain(|(key, _)| key != "plans");
        root.children
            .push((String::from("plans"), PostedChild::List(Vec::new())));
        let refused = compose(
            Authored::WorkPlan,
            &root,
            &Authorship::new("Synthetic Author"),
        )
        .expect_err("a plan with no task plan is refused");
        assert_eq!(Msg::AuthoringFindingUnread, refused[0].words);
        assert!(
            refused[0].pointer.to_string().starts_with("/plans"),
            "{}",
            refused[0].pointer
        );
    }

    #[test]
    fn every_blank_form_holds_only_what_it_draws() {
        for form in [
            Authored::WorkPlan,
            Authored::TaskDefinition,
            Authored::DecisionModule,
        ] {
            let blank = form.blank().expect("every form has its root");
            assert!(spec::drawn_by(form.specs(), &blank), "{form:?}");
            assert_eq!(Some(form), Authored::named(form.segment()));
        }
        assert_eq!(None, Authored::named("unknown"));
    }

    #[test]
    fn a_post_of_a_field_or_choice_the_form_does_not_draw_is_not_drawn_by_it() {
        let mut root = Authored::WorkPlan.blank().expect("the root");
        root.values
            .push((String::from("timeline_origin"), String::from("x")));
        assert!(!spec::drawn_by(Authored::WorkPlan.specs(), &root));
        let mut root = Authored::WorkPlan.blank().expect("the root");
        root.values.retain(|(key, _)| key != "subject_kind");
        root.values
            .push((String::from("subject_kind"), String::from("crowd")));
        assert!(!spec::drawn_by(Authored::WorkPlan.specs(), &root));
        let mut root = Authored::WorkPlan.blank().expect("the root");
        root.kind = spec::kind("DECISION_MODULE");
        assert!(!spec::drawn_by(Authored::WorkPlan.specs(), &root));
    }
}
