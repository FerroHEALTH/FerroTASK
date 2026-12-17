// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nodes of when a plan item starts, ends, times out and repeats.
//!
//! They follow the PROC 2.0.0 draft, "Definition model": `START_SPEC`,
//! `EXIT_SPEC`, `TIMEOUT_SPEC`, `REPEAT_SPEC` and `RELATED_TIMING`, and the
//! events they wait on, `PLAN_EVENT` and its subtypes.

use super::context::{expression, expressions};
use super::items::performer;
use super::{CONFIRMATION, OVERRIDE, choice, flag};
use crate::authoring::data::duration;
use crate::authoring::spec::{Encoding, FieldSpec, NodeSpec, Part, SectionSpec, Shape};
use crate::authoring::values::coded;
use crate::locale::messages::Msg;

/// Every concrete `TIMER_EVENT`.
const TIMER_EVENTS: &[&str] = &[
    "DURATION_EVENT",
    "TIMELINE_EVENT",
    "CLOCK_EVENT",
    "APPOINTMENT_EVENT",
];

/// Every concrete `PLAN_EVENT`.
pub const PLAN_EVENTS: &[&str] = &[
    "DURATION_EVENT",
    "TIMELINE_EVENT",
    "CLOCK_EVENT",
    "APPOINTMENT_EVENT",
    "STATE_TRIGGER",
    "NOTIFICATION_EVENT",
    "ITEM_EVENT",
];

/// A list of events at `key`, labelled `label`.
const fn events(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::list(key, (label, Msg::AuthoringEmptyEvents), PLAN_EVENTS, 0)
}

/// A `TIMEOUT_SPEC` at `key`, labelled `label`.
#[must_use]
pub const fn timeout(key: &'static str, label: Msg) -> SectionSpec {
    SectionSpec::member(
        key,
        (label, Msg::AuthoringEmptyTimeout),
        &["TIMEOUT_SPEC"],
        false,
    )
}

/// A plan item's `start`.
pub const START: SectionSpec = SectionSpec::member(
    "start",
    (Msg::AuthoringSectionStart, Msg::AuthoringEmptyStart),
    &["START_SPEC"],
    false,
);

/// A plan item's `exit`.
pub const EXIT: SectionSpec = SectionSpec::member(
    "exit",
    (Msg::AuthoringSectionExit, Msg::AuthoringEmptyExit),
    &["EXIT_SPEC"],
    false,
);

/// A plan item's `repeat`.
pub const REPEAT: SectionSpec = SectionSpec::member(
    "repeat",
    (Msg::AuthoringSectionRepeat, Msg::AuthoringEmptyRepeat),
    &["REPEAT_SPEC"],
    false,
);

/// A plan item's `timeout`.
pub const TIMEOUT: SectionSpec = timeout("timeout", Msg::AuthoringSectionTimeout);

/// A `DV_PERIODIC_TIME_SPECIFICATION` at `schedule`, which must hold one
/// when `required`.
const fn schedule(required: bool) -> SectionSpec {
    SectionSpec::rm(
        "schedule",
        (Msg::AuthoringSectionSchedule, Msg::AuthoringEmptySchedule),
        "DV_PERIODIC_TIME_SPECIFICATION",
        (false, if required { 1 } else { 0 }),
    )
}

/// `START_SPEC`.
static START_SPEC: NodeSpec = NodeSpec {
    class: "START_SPEC",
    label: Msg::AuthoringKindStartSpec,
    title: None,
    parts: &[&Part {
        fields: &[OVERRIDE, CONFIRMATION],
        sections: &[
            events("events", Msg::AuthoringSectionEvents),
            expressions("preconditions", Msg::AuthoringSectionPreconditions),
            SectionSpec::list(
                "related",
                (Msg::AuthoringSectionRelated, Msg::AuthoringEmptyRelated),
                &["RELATED_TIMING"],
                0,
            ),
        ],
    }],
};

/// `EXIT_SPEC`.
static EXIT_SPEC: NodeSpec = NodeSpec {
    class: "EXIT_SPEC",
    label: Msg::AuthoringKindExitSpec,
    title: None,
    parts: &[&Part {
        fields: &[
            flag("interrupting", Msg::AuthoringFieldInterrupting),
            choice(
                "outcome",
                Msg::AuthoringFieldOutcome,
                &[
                    ("completed", Msg::AuthoringExitCompleted),
                    ("cancelled", Msg::AuthoringExitCancelled),
                    ("abandoned", Msg::AuthoringExitAbandoned),
                ],
            ),
            duration("hold", Msg::AuthoringFieldHold),
            CONFIRMATION,
        ],
        sections: &[
            events("events", Msg::AuthoringSectionEvents),
            expression("condition", Msg::AuthoringSectionCondition),
        ],
    }],
};

/// `TIMEOUT_SPEC`.
static TIMEOUT_SPEC: NodeSpec = NodeSpec {
    class: "TIMEOUT_SPEC",
    label: Msg::AuthoringKindTimeoutSpec,
    title: None,
    parts: &[&Part {
        fields: &[
            duration("after", Msg::AuthoringFieldAfter),
            FieldSpec::required(
                "outcome",
                Msg::AuthoringFieldOutcome,
                Shape::Choice(&[
                    ("abandon", Msg::AuthoringTimeoutAbandon),
                    ("fail", Msg::AuthoringTimeoutFail),
                    ("notify", Msg::AuthoringTimeoutNotify),
                ]),
                Encoding::Text,
            )
            .starting("notify"),
        ],
        sections: &[
            SectionSpec::member(
                "at",
                (Msg::AuthoringSectionAt, Msg::AuthoringEmptyEvents),
                TIMER_EVENTS,
                false,
            ),
            performer("notify", Msg::AuthoringSectionNotify),
        ],
    }],
};

/// `REPEAT_SPEC`.
static REPEAT_SPEC: NodeSpec = NodeSpec {
    class: "REPEAT_SPEC",
    label: Msg::AuthoringKindRepeatSpec,
    title: None,
    parts: &[&Part {
        fields: &[
            FieldSpec::optional(
                "min_count",
                Msg::AuthoringFieldMinCount,
                Shape::Number,
                Encoding::Integer,
            ),
            FieldSpec::optional(
                "max_count",
                Msg::AuthoringFieldMaxCount,
                Shape::Number,
                Encoding::Integer,
            ),
            duration("period", Msg::AuthoringFieldPeriod),
            flag("parallel", Msg::AuthoringFieldParallel),
            FieldSpec::optional(
                "instance_variable",
                Msg::AuthoringFieldInstanceVariable,
                Shape::Identifier,
                Encoding::Text,
            ),
            flag("instance_is_focus", Msg::AuthoringFieldInstanceIsFocus),
            FieldSpec::optional(
                "join_count",
                Msg::AuthoringFieldJoinCount,
                Shape::Number,
                Encoding::Integer,
            ),
        ],
        sections: &[
            schedule(false),
            SectionSpec::member(
                "until",
                (Msg::AuthoringSectionUntil, Msg::AuthoringEmptyEvents),
                PLAN_EVENTS,
                false,
            ),
            expression("until_condition", Msg::AuthoringSectionUntilCondition),
            expression("instances", Msg::AuthoringSectionInstances),
        ],
    }],
};

/// `RELATED_TIMING`.
static RELATED_TIMING: NodeSpec = NodeSpec {
    class: "RELATED_TIMING",
    label: Msg::AuthoringKindRelatedTiming,
    title: Some("target_id"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "target_id",
                Msg::AuthoringFieldTargetId,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "relationship",
                Msg::AuthoringFieldRelationship,
                Shape::Choice(&[
                    ("before_start", Msg::AuthoringRelationBeforeStart),
                    ("before_end", Msg::AuthoringRelationBeforeEnd),
                    ("concurrent_with_start", Msg::AuthoringRelationWithStart),
                    ("concurrent_with_end", Msg::AuthoringRelationWithEnd),
                    ("after_start", Msg::AuthoringRelationAfterStart),
                    ("after_end", Msg::AuthoringRelationAfterEnd),
                ]),
                Encoding::Text,
            )
            .starting("after_end"),
            duration("offset_min", Msg::AuthoringFieldOffsetMin),
            duration("offset_max", Msg::AuthoringFieldOffsetMax),
        ],
        sections: &[],
    }],
};

/// `DURATION_EVENT`.
static DURATION_EVENT: NodeSpec = NodeSpec {
    class: "DURATION_EVENT",
    label: Msg::AuthoringKindDurationEvent,
    title: Some("duration"),
    parts: &[&Part {
        fields: &[duration("duration", Msg::AuthoringFieldDuration).mandatory()],
        sections: &[],
    }],
};

/// `TIMELINE_EVENT`.
static TIMELINE_EVENT: NodeSpec = NodeSpec {
    class: "TIMELINE_EVENT",
    label: Msg::AuthoringKindTimelineEvent,
    title: Some("offset"),
    parts: &[&Part {
        fields: &[
            duration("offset", Msg::AuthoringFieldOffset).mandatory(),
            FieldSpec::optional(
                "time_of_day",
                Msg::AuthoringFieldTimeOfDay,
                Shape::Identifier,
                Encoding::Wrapped("Iso8601_time"),
            )
            .help(Msg::AuthoringFieldTimeHelp),
        ],
        sections: &[],
    }],
};

/// `CLOCK_EVENT`.
static CLOCK_EVENT: NodeSpec = NodeSpec {
    class: "CLOCK_EVENT",
    label: Msg::AuthoringKindClockEvent,
    title: None,
    parts: &[&Part {
        fields: &[],
        sections: &[schedule(true)],
    }],
};

/// `APPOINTMENT_EVENT`.
static APPOINTMENT_EVENT: NodeSpec = NodeSpec {
    class: "APPOINTMENT_EVENT",
    label: Msg::AuthoringKindAppointmentEvent,
    title: None,
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "point",
                Msg::AuthoringFieldPoint,
                Shape::Choice(&[
                    ("start", Msg::AuthoringPointStart),
                    ("end", Msg::AuthoringPointEnd),
                ]),
                Encoding::Text,
            )
            .starting("start"),
            duration("offset", Msg::AuthoringFieldOffset),
        ],
        sections: &[SectionSpec::member(
            "appointment",
            (
                Msg::AuthoringSectionAppointment,
                Msg::AuthoringEmptyExpression,
            ),
            &["CONTEXT_EXPRESSION"],
            true,
        )],
    }],
};

/// `STATE_TRIGGER`.
static STATE_TRIGGER: NodeSpec = NodeSpec {
    class: "STATE_TRIGGER",
    label: Msg::AuthoringKindStateTrigger,
    title: None,
    parts: &[&Part {
        fields: &[
            choice(
                "edge",
                Msg::AuthoringFieldEdge,
                &[
                    ("becomes_true", Msg::AuthoringEdgeBecomesTrue),
                    ("is_true", Msg::AuthoringEdgeIsTrue),
                ],
            ),
            CONFIRMATION,
        ],
        sections: &[SectionSpec::member(
            "condition",
            (
                Msg::AuthoringSectionCondition,
                Msg::AuthoringEmptyExpression,
            ),
            &["CONTEXT_EXPRESSION"],
            true,
        )],
    }],
};

/// `NOTIFICATION_EVENT`.
static NOTIFICATION_EVENT: NodeSpec = NodeSpec {
    class: "NOTIFICATION_EVENT",
    label: Msg::AuthoringKindNotificationEvent,
    title: None,
    parts: &[&Part {
        fields: &[],
        sections: &[
            coded("kind", Msg::AuthoringSectionNotificationKind, true),
            performer("from", Msg::AuthoringSectionFrom),
        ],
    }],
};

/// `ITEM_EVENT`.
static ITEM_EVENT: NodeSpec = NodeSpec {
    class: "ITEM_EVENT",
    label: Msg::AuthoringKindItemEvent,
    title: Some("item_id"),
    parts: &[&Part {
        fields: &[
            FieldSpec::required(
                "item_id",
                Msg::AuthoringFieldItemId,
                Shape::Identifier,
                Encoding::Text,
            ),
            FieldSpec::required(
                "states",
                Msg::AuthoringFieldStates,
                Shape::Identifier,
                Encoding::Words,
            )
            .help(Msg::AuthoringFieldStatesHelp),
        ],
        sections: &[],
    }],
};

/// Every node of this module.
pub const NODES: &[&NodeSpec] = &[
    &START_SPEC,
    &EXIT_SPEC,
    &TIMEOUT_SPEC,
    &REPEAT_SPEC,
    &RELATED_TIMING,
    &DURATION_EVENT,
    &TIMELINE_EVENT,
    &CLOCK_EVENT,
    &APPOINTMENT_EVENT,
    &STATE_TRIGGER,
    &NOTIFICATION_EVENT,
    &ITEM_EVENT,
];
