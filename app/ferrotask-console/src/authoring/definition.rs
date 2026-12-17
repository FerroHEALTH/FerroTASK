// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A definition opened into its form and a posted form composed back into
//! the draft's canonical JSON, through the draft's generated model.

use ferrohealth_ui::view::tree_form::pointer::Pointer;
use ferrohealth_ui::view::tree_form::posted::PostedNode;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde_json::value::RawValue;
use serde_json::{Map, Value};

use super::Authored;
use super::authorship::{Authorship, authored_state};
use super::wire;
use crate::locale::messages::Msg;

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

    use super::{compose, open};
    use crate::authoring::authorship::Authorship;
    use crate::authoring::{Authored, spec, wire};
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

    /// A work plan that holds every RM member its form draws.
    const EVERY_RM_PLAN: &str = include_str!("../../tests/fixtures/every_rm_member_work_plan.json");

    /// A decision module that holds every RM member its form draws.
    const EVERY_RM_MODULE: &str =
        include_str!("../../tests/fixtures/every_rm_member_decision_module.json");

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
            (Authored::WorkPlan, EVERY_RM_PLAN),
            (Authored::DecisionModule, EVERY_RM_MODULE),
        ] {
            let root = open(form, text, None).expect("the form draws every construct");
            assert!(spec::drawn_by(form.specs(), &root), "{form:?}");
            let body = compose(form, &root, &Authorship::new("Synthetic Author"))
                .expect("the definition composes");
            assert_eq!(json(text), json(body.get()), "{form:?}");
        }
    }

    #[test]
    fn a_coded_name_opens_and_composes_to_the_same_json() {
        let mut coded = json(AUTHORED);
        coded["plans"][0]["body"]["members"][0]["name"] = serde_json::json!({
            "_type": "DV_CODED_TEXT", "value": "Record",
            "defining_code": {
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
                "code_string": "at1"
            }
        });
        let root = open(Authored::WorkPlan, &coded.to_string(), None)
            .expect("the form draws a coded name");
        let body = compose(
            Authored::WorkPlan,
            &root,
            &Authorship::new("Synthetic Author"),
        )
        .expect("the plan composes");
        assert_eq!(coded, json(body.get()));
    }

    // NOTE: CDS 3.0.0 draft master12, Terminology codes: a language is a Terminology_code with every member of its BASE class.
    #[test]
    fn a_language_with_a_version_and_a_uri_opens_and_composes_to_the_same_json() {
        for (form, text) in [
            (Authored::WorkPlan, EVERY_PLAN),
            (Authored::DecisionModule, EVERY_MODULE),
        ] {
            let mut versioned = json(text);
            let language = serde_json::json!({
                "_type": "Terminology_code",
                "terminology_id": "ISO_639-1",
                "terminology_version": "2002",
                "code_string": "en",
                "uri": "urn:ietf:bcp:47:en"
            });
            versioned["original_language"] = language.clone();
            versioned["description"]["details"][0]["language"] = language.clone();
            let root = open(form, &versioned.to_string(), None)
                .expect("the form draws a language with every member");
            let body = compose(form, &root, &Authorship::new("Synthetic Author"))
                .expect("the definition composes");
            assert_eq!(versioned, json(body.get()), "{form:?}");
        }
    }

    #[test]
    fn a_language_written_as_a_code_phrase_does_not_open() {
        let mut phrased = json(AUTHORED);
        phrased["original_language"] = serde_json::json!({
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "ISO_639-1"},
            "code_string": "en"
        });
        assert!(open(Authored::WorkPlan, &phrased.to_string(), None).is_err());
    }

    #[test]
    fn an_rm_member_no_shape_describes_is_named_by_its_place() {
        let mut task = json(AUTHORED)["plans"][0]["body"]["members"][0].take();
        task["name"]["colour"] = serde_json::json!("synthetic");
        let class = task["_type"].as_str().expect("a class").to_owned();
        let refused = wire::from_json(
            Authored::WorkPlan.specs(),
            &task,
            &[class.as_str()],
            &Pointer::root(),
        )
        .expect_err("a member the RM does not hold is refused");
        assert_eq!("/name/colour", refused.to_string());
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
}
