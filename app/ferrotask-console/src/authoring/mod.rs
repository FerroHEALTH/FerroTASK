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

use ferrohealth_ui::view::tree_form::posted::PostedNode;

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

    /// The tree of a new definition of this form.
    #[must_use]
    pub fn blank(self) -> Option<PostedNode> {
        self.root().map(|root| spec::blank(self.specs(), root))
    }
}

#[cfg(test)]
mod tests {
    use super::{Authored, spec};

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
