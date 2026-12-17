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

use ferrohealth_ui::view::tree_form::posted::{PostedChild, PostedNode};

use crate::locale::messages::Msg;

pub mod authorship;
pub mod data;
pub mod definition;
pub mod dry_run;
pub mod modules;
pub mod plans;
pub mod resource;
pub mod rm;
pub mod spec;
pub mod values;
pub mod wire;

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

    /// The tree of a new definition of this form, its `original_language`
    /// the ISO 639-1 code `language` (see [`iso_639_1`]).
    #[must_use]
    pub fn blank(self, language: &str) -> Option<PostedNode> {
        let mut root = spec::blank(self.specs(), self.root()?);
        // NOTE: PROC 2.0.0 draft, "Serialisation": `original_language` is a BASE `Terminology_code`;
        // no specification governs its starting value: our own design.
        for (key, child) in &mut root.children {
            if let (resource::ORIGINAL_LANGUAGE, PostedChild::One(code)) = (key.as_str(), child) {
                code.values = vec![
                    (String::from("terminology_id"), String::from(ISO_639_1)),
                    (String::from("terminology_version"), String::new()),
                    (String::from("code_string"), language.to_owned()),
                    (String::from("uri"), String::new()),
                ];
            }
        }
        Some(root)
    }
}

/// The terminology of a language code.
pub const ISO_639_1: &str = "ISO_639-1";

/// The ISO 639-1 code of the language of the BCP 47 tag `tag`: its
/// primary subtag when that is two letters, and `en` otherwise.
#[must_use]
pub fn iso_639_1(tag: &str) -> String {
    let primary = tag.split('-').next().unwrap_or_default();
    if primary.len() == 2 && primary.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        primary.to_ascii_lowercase()
    } else {
        String::from("en")
    }
}

#[cfg(test)]
mod tests {
    use ferrohealth_ui::view::tree_form::posted::PostedChild;

    use super::{Authored, iso_639_1, resource, spec};

    /// The values of the `original_language` a new form of `form` starts
    /// with in `language`.
    fn original_language(form: Authored, language: &str) -> Vec<(String, String)> {
        let blank = form.blank(language).expect("every form has its root");
        blank
            .children
            .into_iter()
            .find_map(|(key, child)| match child {
                PostedChild::One(code) if key == resource::ORIGINAL_LANGUAGE => Some(code.values),
                _ => None,
            })
            .expect("a new form holds its original language")
    }

    #[test]
    fn every_new_form_starts_with_its_original_language_in_iso_639_1() {
        for form in [
            Authored::WorkPlan,
            Authored::TaskDefinition,
            Authored::DecisionModule,
        ] {
            for language in ["en", "nl"] {
                let values = original_language(form, language);
                let value = |key: &str| {
                    values
                        .iter()
                        .find(|(held, _)| held == key)
                        .map(|(_, value)| value.as_str())
                };
                assert_eq!(Some("ISO_639-1"), value("terminology_id"), "{form:?}");
                assert_eq!(Some(language), value("code_string"), "{form:?}");
                assert_eq!(Some(""), value("terminology_version"), "{form:?}");
                assert_eq!(Some(""), value("uri"), "{form:?}");
            }
        }
    }

    #[test]
    fn the_language_of_a_tag_is_its_two_letter_primary_subtag_or_english() {
        assert_eq!("en", iso_639_1("en"));
        assert_eq!("nl", iso_639_1("nl-NL"));
        assert_eq!("de", iso_639_1("DE-at"));
        assert_eq!("en", iso_639_1("x-pseudo"));
        assert_eq!("en", iso_639_1("fil"));
        assert_eq!("en", iso_639_1(""));
    }

    #[test]
    fn every_blank_form_holds_only_what_it_draws() {
        for form in [
            Authored::WorkPlan,
            Authored::TaskDefinition,
            Authored::DecisionModule,
        ] {
            let blank = form.blank("en").expect("every form has its root");
            assert!(spec::drawn_by(form.specs(), &blank), "{form:?}");
            assert_eq!(Some(form), Authored::named(form.segment()));
        }
        assert_eq!(None, Authored::named("unknown"));
    }

    #[test]
    fn a_post_of_a_field_or_choice_the_form_does_not_draw_is_not_drawn_by_it() {
        let mut root = Authored::WorkPlan.blank("en").expect("the root");
        root.values
            .push((String::from("timeline_origin"), String::from("x")));
        assert!(!spec::drawn_by(Authored::WorkPlan.specs(), &root));
        let mut root = Authored::WorkPlan.blank("en").expect("the root");
        root.values.retain(|(key, _)| key != "subject_kind");
        root.values
            .push((String::from("subject_kind"), String::from("crowd")));
        assert!(!spec::drawn_by(Authored::WorkPlan.specs(), &root));
        let mut root = Authored::WorkPlan.blank("en").expect("the root");
        root.kind = spec::kind("DECISION_MODULE");
        assert!(!spec::drawn_by(Authored::WorkPlan.specs(), &root));
    }
}
