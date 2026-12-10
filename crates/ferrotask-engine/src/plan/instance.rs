// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A plan instance through materialisation, activation and window advance
//! (TP §8.1.1 and §8.1.2, `docs/architecture.md` section 7.2).
//!
//! Materialisation copies the definition and unrolls each repeat section up
//! to the end of the first runtime window. Activation starts the timeline
//! clock: it unrolls again from the activation instant, places every
//! `TIMELINE_MOMENT` and `CALENDAR_EVENT` it can, and hands back the timers
//! the window reaches with the global timeout. Each window advance unrolls
//! the iterations that come into reach and hands back the timers that come
//! into reach, each exactly once. Arming a timer in the scope it belongs to
//! is the executor's (section 7.5).

use ferrotask_tp::materialised::{ItemPath, MaterialisedWorkPlan, Repeats};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use openehr_proc::v1_7::task_planning::definition::calendar_event::CalendarEvent;
use openehr_proc::v1_7::task_planning::definition::event_wait::EventWait;
use openehr_proc::v1_7::task_planning::definition::plan_event::PlanEvent;
use openehr_proc::v1_7::task_planning::definition::timeline_moment::TimelineMoment;
use openehr_proc::v1_7::task_planning::definition::tp_event::TpEvent;
use openehr_proc::v1_7::task_planning::definition::work_plan::WorkPlan;

use crate::gdl2::program::ContentHash;
use crate::plan::claim::{Claims, InactivityTime};
use crate::plan::node::Node;
use crate::plan::opening::opening;
use crate::plan::repeat::{RepeatError, RepeatSchedule};
use crate::plan::timeline::{CustomaryTimes, Origins, TimelineError, calendar_instant, resolve};
use crate::plan::window::{RuntimeWindow, WindowError, WindowLength};

/// What a deployment sets for the instances of one artefact: the runtime
/// window, the time zone, the customary times and the global timeout.
#[derive(Debug, Clone)]
pub struct DeploymentTerms {
    /// The length of the runtime window (TP §8.1.2).
    pub window: WindowLength,
    /// The deployment's IANA time zone (section 25.3).
    pub zone: TimeZone,
    /// The local start of each customary time term (section 7.5).
    pub customary: CustomaryTimes,
    /// The work plan global timeout, mandatory with no default (patched TP
    /// §6.9.5, FerroTASK #60).
    pub global_timeout: SignedDuration,
    /// How long a principal performer's claim stays live with no renewal
    /// (section 7.7).
    pub inactivity: InactivityTime,
}

/// Where a timer belongs: the work plan, or the plan item whose scope arms
/// it (section 7.5).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TimerOwner {
    /// The work plan's own scope.
    WorkPlan,
    /// The plan item at the path, in the scope section 7.5 gives its arm.
    Item(ItemPath),
}

/// What makes a timer fire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TimerKind {
    /// A `TIMELINE_MOMENT` reached on the timeline (TP §6.9.2.1).
    TimelineMoment,
    /// A `CALENDAR_EVENT` reached in the plan calendar (TP §6.9.2).
    CalendarEvent,
    /// The work plan global timeout (patched TP §6.9.5).
    GlobalTimeout,
}

/// A durable timer to write, with the instant it is due (section 8.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timer {
    /// The key that makes the write idempotent within the instance.
    pub key: String,
    /// The scope the timer belongs to.
    pub owner: TimerOwner,
    /// What makes it fire.
    pub kind: TimerKind,
    /// The instant it is due, computed once.
    pub due: Timestamp,
}

/// A plan instance: the artefact it was materialised from, for its whole
/// life, and its materialised plan.
#[derive(Debug, Clone)]
pub struct PlanInstance {
    artefact: ContentHash,
    plan: MaterialisedWorkPlan,
    activation: Option<Activation>,
}

/// The timeline of an activated instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activation {
    activated_at: Timestamp,
    window: RuntimeWindow,
}

impl Activation {
    /// Returns the instant the timeline clock started (TP §8.1.2).
    #[must_use]
    pub fn activated_at(&self) -> Timestamp {
        self.activated_at
    }

    /// Returns the runtime window's current position.
    #[must_use]
    pub fn window(&self) -> RuntimeWindow {
        self.window
    }
}

/// A refused materialisation, activation or window advance.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PlanError {
    /// The instance is already activated.
    #[error("the instance is already activated")]
    AlreadyActive,
    /// The instance is not yet activated.
    #[error("the instance is not activated")]
    NotActive,
    /// A task plan with a task in the first runtime window has no live claim
    /// by its principal performer (TP §8.2.1).
    #[error("task plans {task_plans:?} await their principal performer's claim (TP §8.2.1)")]
    AwaitingClaims {
        /// The indexes of the task plans awaiting a claim.
        task_plans: Vec<u32>,
    },
    /// The window would move backwards.
    #[error("a runtime window never moves back")]
    WindowBack,
    /// The global timeout is not a positive duration.
    #[error("the global timeout is not a positive duration")]
    GlobalTimeout,
    /// The runtime window does not fit the clock's range.
    #[error("the runtime window")]
    Window(#[from] WindowError),
    /// A repeat section does not unroll.
    #[error("the repeat section at {path}")]
    Repeat {
        /// The section's path.
        path: String,
        /// Why it does not unroll.
        #[source]
        source: RepeatError,
    },
    /// A timeline moment does not resolve.
    #[error("the timeline moment at {path}")]
    Timeline {
        /// The path of the item holding it.
        path: String,
        /// Why it does not resolve.
        #[source]
        source: TimelineError,
    },
    /// A calendar event's time is not an ISO 8601 date and time.
    #[error("the calendar event at {path} has no readable time")]
    CalendarTime {
        /// The path of the item holding it.
        path: String,
        /// Why the time does not read.
        #[source]
        source: jiff::Error,
    },
    /// An instant lies past the clock's range.
    #[error("an instant lies past the last representable instant")]
    OutOfRange(#[source] jiff::Error),
}

impl PlanInstance {
    /// Materialises `definition`, the artefact with content hash `artefact`,
    /// at `at`: the definition is copied with a history root per task plan,
    /// dead branches kept, and each repeat section unrolled up to the end
    /// of a runtime window opening at `at` (TP §8.1.1).
    ///
    /// # Errors
    ///
    /// Returns a [`PlanError`] when a repeat section does not unroll or the
    /// window does not fit the clock's range.
    pub fn materialise(
        artefact: ContentHash,
        definition: WorkPlan,
        terms: &DeploymentTerms,
        at: Timestamp,
    ) -> Result<Self, PlanError> {
        let mut instance = Self {
            artefact,
            plan: MaterialisedWorkPlan::new(definition),
            activation: None,
        };
        let window = RuntimeWindow::opening_at(at, terms.window)?;
        instance.walk(terms, at, &window, None)?;
        Ok(instance)
    }

    /// Returns the content hash of the artefact the instance was
    /// materialised from, which never changes (section 7.2).
    #[must_use]
    pub fn artefact(&self) -> &ContentHash {
        &self.artefact
    }

    /// Returns the materialised plan.
    #[must_use]
    pub fn plan(&self) -> &MaterialisedWorkPlan {
        &self.plan
    }

    /// Returns the timeline, once the instance is activated.
    #[must_use]
    pub fn activation(&self) -> Option<&Activation> {
        self.activation.as_ref()
    }

    /// Activates the instance at `at` (TP §8.1.2): the runtime window opens
    /// at `at`, repeat sections unroll to its end, and every timer the
    /// window reaches is returned with the global timeout.
    ///
    /// Every task plan with a task in the first window needs a live claim by
    /// its principal performer in `claims` first (TP §8.2.1).
    ///
    /// The global timeout is returned whatever the window, since it bounds
    /// every wait of the instance from activation on (section 7.5).
    ///
    /// # Errors
    ///
    /// Returns [`PlanError::AlreadyActive`] for an active instance,
    /// [`PlanError::AwaitingClaims`] naming each task plan whose claim is
    /// missing, and a [`PlanError`] when a section does not unroll or a
    /// moment does not resolve.
    pub fn activate(
        &mut self,
        terms: &DeploymentTerms,
        at: Timestamp,
        claims: &Claims,
    ) -> Result<Vec<Timer>, PlanError> {
        if self.activation.is_some() {
            return Err(PlanError::AlreadyActive);
        }
        if terms.global_timeout <= SignedDuration::ZERO {
            return Err(PlanError::GlobalTimeout);
        }
        let due = at
            .checked_add(terms.global_timeout)
            .map_err(PlanError::OutOfRange)?;
        let window = RuntimeWindow::opening_at(at, terms.window)?;
        let task_plans = self.unclaimed(terms, at, &window, claims, at)?;
        if !task_plans.is_empty() {
            return Err(PlanError::AwaitingClaims { task_plans });
        }
        let mut timers = self.walk(terms, at, &window, Some(Fresh::Everything))?;
        timers.push(Timer {
            key: "global-timeout".to_owned(),
            owner: TimerOwner::WorkPlan,
            kind: TimerKind::GlobalTimeout,
            due,
        });
        self.activation = Some(Activation {
            activated_at: at,
            window,
        });
        Ok(timers)
    }

    /// Moves the runtime window to open at `at`, unrolls the iterations it
    /// reaches, and returns the timers that come into its reach.
    ///
    /// A timer comes into reach once: when its instant passes into the
    /// window, or when the iteration holding it is unrolled.
    ///
    /// # Errors
    ///
    /// Returns [`PlanError::NotActive`] before activation,
    /// [`PlanError::WindowBack`] for an earlier opening, and a [`PlanError`]
    /// when a section does not unroll or a moment does not resolve.
    pub fn advance(
        &mut self,
        terms: &DeploymentTerms,
        at: Timestamp,
    ) -> Result<Vec<Timer>, PlanError> {
        let Some(activation) = &self.activation else {
            return Err(PlanError::NotActive);
        };
        if at < activation.window.start() {
            return Err(PlanError::WindowBack);
        }
        let activated_at = activation.activated_at;
        let reached = activation.window.end();
        let window = RuntimeWindow::opening_at(at, terms.window)?;
        let timers = self.walk(terms, activated_at, &window, Some(Fresh::From(reached)))?;
        self.activation = Some(Activation {
            activated_at,
            window,
        });
        Ok(timers)
    }

    /// Returns the task plans whose tasks the window holds back at `now`:
    /// those with a task in the current window and no live claim by their
    /// principal performer, which the worklist shows as awaiting a claim.
    ///
    /// A claim that lapses, or that its performer releases, is a
    /// de-allocation (TP §8.2.2), and its task plan is held back again
    /// (`docs/architecture.md` section 7.7, FerroTASK's own design).
    ///
    /// # Errors
    ///
    /// Returns [`PlanError::NotActive`] before activation, and a
    /// [`PlanError`] when a moment of a task plan's first wait does not
    /// resolve.
    pub fn held_back(
        &self,
        terms: &DeploymentTerms,
        claims: &Claims,
        now: Timestamp,
    ) -> Result<Vec<u32>, PlanError> {
        let Some(activation) = &self.activation else {
            return Err(PlanError::NotActive);
        };
        self.unclaimed(
            terms,
            activation.activated_at,
            &activation.window,
            claims,
            now,
        )
    }

    /// Returns the task plans with a task in `window` and no live claim at
    /// `now`, for an instance activated at `activated_at`.
    fn unclaimed(
        &self,
        terms: &DeploymentTerms,
        activated_at: Timestamp,
        window: &RuntimeWindow,
        claims: &Claims,
        now: Timestamp,
    ) -> Result<Vec<u32>, PlanError> {
        let origins = Origins {
            work_plan: activated_at,
            task_plan: activated_at,
            inner_repeat: None,
            outer_repeat: None,
        };
        let mut unclaimed = Vec::new();
        for (task_plan, index) in self
            .plan
            .definition()
            .top_level_plans
            .iter()
            .flatten()
            .zip(0u32..)
        {
            let opens = opening(
                Node::Group(&task_plan.definition),
                activated_at,
                &origins,
                terms,
            )?;
            if window.reaches(opens) && !claims.is_live(index, now, terms.inactivity) {
                unclaimed.push(index);
            }
        }
        Ok(unclaimed)
    }

    fn walk(
        &mut self,
        terms: &DeploymentTerms,
        origin: Timestamp,
        window: &RuntimeWindow,
        fresh: Option<Fresh>,
    ) -> Result<Vec<Timer>, PlanError> {
        let (definition, repeats) = self.plan.split_mut();
        let mut walk = Walk {
            repeats,
            terms,
            origin,
            window,
            fresh,
            timers: Vec::new(),
        };
        for (index, wait) in definition.event_wait_states.iter().flatten().enumerate() {
            if let EventWait::EventWait(wait) = wait {
                let key = format!("work-plan/wait/{index}");
                walk.place_tp_event(&wait.event, &TimerOwner::WorkPlan, &key, &[], false)?;
            }
        }
        for (task_plan, index) in definition.top_level_plans.iter().flatten().zip(0u32..) {
            let path = ItemPath::task_plan(index);
            walk.visit(
                Node::Group(&task_plan.definition),
                &path,
                Some(origin),
                &[],
                false,
            )?;
        }
        Ok(walk.timers)
    }
}

/// Which placed timers an activation or an advance hands back.
#[derive(Debug, Clone, Copy)]
enum Fresh {
    /// Activation: every timer the window reaches.
    Everything,
    /// An advance: a timer due from the previous window's end on, and every
    /// timer of an iteration this advance unrolls.
    From(Timestamp),
}

struct Walk<'a> {
    repeats: &'a mut Repeats,
    terms: &'a DeploymentTerms,
    origin: Timestamp,
    window: &'a RuntimeWindow,
    fresh: Option<Fresh>,
    timers: Vec<Timer>,
}

impl Walk<'_> {
    /// Visits `node` at `path`, entered at `entry` when known, inside the
    /// iterations starting at `enclosing`, outermost first; `new` says the
    /// iteration holding it was unrolled by this walk.
    fn visit(
        &mut self,
        node: Node<'_>,
        path: &ItemPath,
        entry: Option<Timestamp>,
        enclosing: &[Option<Timestamp>],
        new: bool,
    ) -> Result<(), PlanError> {
        let (repeat, _) = node.timing();
        let Some(repeat) = repeat else {
            return self.body(node, path, entry, enclosing, new);
        };
        let refused = |source| PlanError::Repeat {
            path: path.to_string(),
            source,
        };
        let schedule = RepeatSchedule::try_from(repeat).map_err(refused)?;
        let before = self.repeats.unrolled(path);
        let count = schedule
            .unrolled_through(entry, &self.terms.zone, self.window, before)
            .map_err(refused)?;
        self.repeats.unroll_to(path, count);
        if let Some(event) = &repeat.terminate_condition {
            let key = format!("{path}/terminate");
            self.place_plan_event(event, &TimerOwner::Item(path.clone()), &key, enclosing, new)?;
        }
        for iteration in 0..count {
            let start = match entry {
                Some(entry) => schedule
                    .start_of(iteration, entry, &self.terms.zone)
                    .map_err(refused)?,
                None => None,
            };
            let mut inside = enclosing.to_vec();
            inside.push(start);
            let unrolled_now = new || iteration >= before;
            self.body(
                node,
                &path.iteration(iteration),
                start,
                &inside,
                unrolled_now,
            )?;
        }
        Ok(())
    }

    fn body(
        &mut self,
        node: Node<'_>,
        path: &ItemPath,
        entry: Option<Timestamp>,
        enclosing: &[Option<Timestamp>],
        new: bool,
    ) -> Result<(), PlanError> {
        let (_, wait) = node.timing();
        for (index, event) in wait
            .and_then(|wait| wait.events.as_ref())
            .into_iter()
            .flatten()
            .enumerate()
        {
            let key = format!("{path}/wait/{index}");
            self.place_plan_event(event, &TimerOwner::Item(path.clone()), &key, enclosing, new)?;
        }
        let together = node.starts_members_together();
        for (member, index) in node.members().into_iter().zip(0u32..) {
            let member_entry = if together || index == 0 { entry } else { None };
            self.visit(member, &path.member(index), member_entry, enclosing, new)?;
        }
        Ok(())
    }

    fn place_plan_event(
        &mut self,
        event: &PlanEvent,
        owner: &TimerOwner,
        key: &str,
        enclosing: &[Option<Timestamp>],
        new: bool,
    ) -> Result<(), PlanError> {
        match event {
            PlanEvent::TimelineMoment(moment) => {
                self.place_moment(moment, owner, key, enclosing, new)
            }
            PlanEvent::CalendarEvent(event) => self.place_calendar(event, owner, key, new),
            PlanEvent::ManualNotification(_)
            | PlanEvent::StateTrigger(_)
            | PlanEvent::SystemNotification(_)
            | PlanEvent::TaskTransition(_)
            | PlanEvent::TimerEvent(_) => Ok(()),
        }
    }

    fn place_tp_event(
        &mut self,
        event: &TpEvent,
        owner: &TimerOwner,
        key: &str,
        enclosing: &[Option<Timestamp>],
        new: bool,
    ) -> Result<(), PlanError> {
        match event {
            TpEvent::TimelineMoment(moment) => {
                self.place_moment(moment, owner, key, enclosing, new)
            }
            TpEvent::CalendarEvent(event) => self.place_calendar(event, owner, key, new),
            TpEvent::CallbackNotification(_)
            | TpEvent::ManualNotification(_)
            | TpEvent::StateTrigger(_)
            | TpEvent::SystemNotification(_)
            | TpEvent::TaskTransition(_)
            | TpEvent::TimerEvent(_) => Ok(()),
        }
    }

    fn place_moment(
        &mut self,
        moment: &TimelineMoment,
        owner: &TimerOwner,
        key: &str,
        enclosing: &[Option<Timestamp>],
        new: bool,
    ) -> Result<(), PlanError> {
        let origins = Origins {
            work_plan: self.origin,
            task_plan: self.origin,
            inner_repeat: enclosing.last().copied().flatten(),
            outer_repeat: enclosing.first().copied().flatten(),
        };
        match resolve(moment, &origins, &self.terms.zone, &self.terms.customary) {
            Ok(due) => {
                self.offer(
                    Timer {
                        key: format!("moment:{key}"),
                        owner: owner.clone(),
                        kind: TimerKind::TimelineMoment,
                        due,
                    },
                    new,
                );
                Ok(())
            }
            // NOTE: TP §6.9.2.1: a moment counted from an iteration entry no window
            // places yet is placed when the executor enters the iteration.
            Err(TimelineError::OriginUnknown { .. }) => Ok(()),
            Err(source) => Err(PlanError::Timeline {
                path: key.to_owned(),
                source,
            }),
        }
    }

    fn place_calendar(
        &mut self,
        event: &CalendarEvent,
        owner: &TimerOwner,
        key: &str,
        new: bool,
    ) -> Result<(), PlanError> {
        let due = calendar_instant(&event.time.value, &self.terms.zone).map_err(|source| {
            PlanError::CalendarTime {
                path: key.to_owned(),
                source,
            }
        })?;
        self.offer(
            Timer {
                key: format!("calendar:{key}"),
                owner: owner.clone(),
                kind: TimerKind::CalendarEvent,
                due,
            },
            new,
        );
        Ok(())
    }

    /// Keeps `timer` when the window reaches it and it is fresh to this walk.
    fn offer(&mut self, timer: Timer, new: bool) {
        let fresh = match self.fresh {
            None => false,
            Some(Fresh::Everything) => true,
            Some(Fresh::From(reached)) => new || timer.due >= reached,
        };
        if fresh && self.window.reaches(timer.due) {
            self.timers.push(timer);
        }
    }
}
