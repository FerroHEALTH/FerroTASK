// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `update_execution` and `notify` on the ITS-REST binding.
//!
//! They are a `PUT` of the work plan execution with its new fields, and a
//! `POST` of an `UPDATE_NOTIFICATION` to its notifications (PROC 2.0.0
//! draft, "REST binding (ITS)").
//!
//! A `PUT` changes only `based_on`, `encounter` and `timeline_origin`
//! (`update_execution`, rule E28); any other field that differs from the
//! stored record is refused. A notification's `kind` names the code of the
//! `NOTIFICATION_EVENT` kinds the definition declares; the poster holds the
//! `PERFORMER_SPEC` roles their token's role claims map to. A scheduling
//! system reports an appointment through the same route, with the kind
//! `appointment_set`, `appointment_moved` or `appointment_cancelled` and the
//! appointment beside it (`ferrotask_store::appointment`).

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use ferrotask_engine::arm::events::Poster;
use ferrotask_engine::execution::Act;
use ferrotask_engine::history::Attribution;
use ferrotask_store::appointment::{self, Points, Report};
use ferrotask_store::executor::{self, Updating};
use ferrotask_store::timing::{self, Notification};
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_proc::draft::proc_2_0::binding::update_notification::UpdateNotification;
use openehr_proc::draft::proc_2_0::definition::plan_event::PlanEvent;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::{Deserialize, Serialize};

use crate::api::binding::{self, Created, Prefer, Return, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::executions::caller;
use crate::api::tasks::event_created;
use crate::api::{Principal, Shared, executor_error, uid};

/// `PUT /work_plan_execution/{uid}`: `update_execution` of a `planned`
/// execution at the entity tag `If-Match` names, with the body's
/// `based_on`, `encounter` and `timeline_origin`.
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`],
/// [`proc::STATE`] for an execution that is not `planned`,
/// [`proc::PARAMETER`] for a body that changes another field or nothing,
/// and [`proc::UNAVAILABLE`].
pub async fn update(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let execution_id = uid(&text)?;
    binding::no_committer(&headers)?;
    let key = api.execution_key(&principal, execution_id).await?;
    let before = api.work_plan_of(execution_id, key.as_ref()).await?;
    crate::api::executions::authorised(&principal, &before.record)?;
    Tag::new(execution_id, before.row_version).check(&headers)?;
    let wanted: WorkPlanExecution = binding::json(&body)?;
    let mut kept = wanted.clone();
    kept.based_on.clone_from(&before.record.based_on);
    kept.encounter.clone_from(&before.record.encounter);
    kept.timeline_origin
        .clone_from(&before.record.timeline_origin);
    if kept != before.record {
        return Err(ApiError::new(
            proc::PARAMETER,
            "update_execution changes only based_on, encounter and timeline_origin",
        ));
    }
    let running = api.running(execution_id, key).await?;
    let (at, who) = (api.now().await?, caller(&principal));
    executor::update(
        api.store.pool(),
        Updating {
            execution: execution_id,
            definition: &running.plan,
            parameters: &[],
            based_on: wanted.based_on,
            encounter: wanted.encounter.map(|encounter| *encounter),
            timeline_origin: wanted.timeline_origin.map(|origin| *origin),
            act: Act {
                caller: &who,
                at: &at,
                reason: None,
            },
        },
        running.recording(&api),
    )
    .await
    .map_err(executor_error)?;
    let after = api.work_plan_of(execution_id, running.key.as_ref()).await?;
    let prefer = Prefer::of(&headers);
    let status = if prefer.answer == Return::Minimal {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::OK
    };
    Ok(Created {
        location: String::new(),
        tag: Some(Tag::new(execution_id, after.row_version)),
        identifier: Identifier {
            uid: execution_id.to_string(),
        },
        representation: after.record,
    }
    .answer_with(status, prefer))
}

/// The body of an updated record under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// A `notify` body: the binding's `UPDATE_NOTIFICATION`, with the
/// appointment a scheduling system reports beside it. Every other member
/// is read by the notification, which refuses one it does not define.
#[derive(Debug)]
pub struct Notified {
    /// The appointment an `appointment_set`, `appointment_moved` or
    /// `appointment_cancelled` notification reports.
    pub appointment: Option<AppointmentNotice>,
    /// The notification.
    pub notification: UpdateNotification,
}

impl<'de> Deserialize<'de> for Notified {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(NotifiedVisitor)
    }
}

/// Reads a [`Notified`]: `appointment` on its own, the other members
/// together as the notification.
struct NotifiedVisitor;

impl<'de> serde::de::Visitor<'de> for NotifiedVisitor {
    type Value = Notified;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an UPDATE_NOTIFICATION object")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Notified, A::Error> {
        let mut appointment = None;
        let mut rest = Vec::new();
        while let Some(name) = map.next_key::<String>()? {
            if name == "appointment" {
                appointment = map.next_value()?;
            } else {
                let value: Box<serde_json::value::RawValue> = map.next_value()?;
                let name = serde_json::to_string(&name).map_err(serde::de::Error::custom)?;
                rest.push(format!("{name}:{}", value.get()));
            }
        }
        let notification = serde_json::from_str(&format!("{{{}}}", rest.join(",")))
            .map_err(serde::de::Error::custom)?;
        Ok(Notified {
            appointment,
            notification,
        })
    }
}

/// An appointment as a scheduling system reports it: its reference, and its
/// start and end, RFC 3339 instants, unless it is cancelled.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppointmentNotice {
    /// The appointment, as the definition's `APPOINTMENT_EVENT`s name it.
    pub reference: ObjectRef,
    /// Its start.
    pub start: Option<String>,
    /// Its end.
    pub end: Option<String>,
}

/// The appointment report of `body`: one an appointment kind carries,
/// with its points unless it is cancelled; none for any other kind.
///
/// # Errors
///
/// [`proc::REQUEST`] for an appointment kind without its appointment or a
/// set or moved one without its start, an appointment beside another kind,
/// and an instant that does not read.
fn report(body: &Notified) -> Result<Option<Report>, ApiError> {
    let refuse = |detail: &str| ApiError::new(proc::REQUEST, detail.to_owned());
    let instant = |value: &str| {
        value
            .parse::<jiff::Timestamp>()
            .map_err(|_unread| refuse("an appointment instant is no RFC 3339 instant"))
    };
    let kind = body.notification.kind.as_str();
    let Some(notice) = &body.appointment else {
        if [appointment::SET, appointment::MOVED, appointment::CANCELLED].contains(&kind) {
            return Err(refuse("an appointment notification names its appointment"));
        }
        return Ok(None);
    };
    let points = match kind {
        appointment::SET | appointment::MOVED => {
            let start = notice
                .start
                .as_deref()
                .ok_or_else(|| refuse("a set or moved appointment gives its start"))?;
            Some(Points {
                start: instant(start)?,
                end: notice.end.as_deref().map(instant).transpose()?,
            })
        }
        appointment::CANCELLED => None,
        _ => {
            return Err(refuse(
                "only an appointment notification reports an appointment",
            ));
        }
    };
    Ok(Some(Report {
        appointment: notice.reference.clone(),
        points,
    }))
}

/// The `NOTIFICATION_EVENT` kind of `plan` whose code is `kind`, or a local
/// code of that name when the definition declares none, which no event
/// waits for.
fn kind_of(plan: &WorkPlan, kind: &str) -> DvCodedText {
    let mut found = None;
    let mut visit = |events: &[PlanEvent]| {
        for event in events {
            if let PlanEvent::NotificationEvent(event) = event
                && event.kind.defining_code.code_string == kind
            {
                found.get_or_insert_with(|| event.kind.clone());
            }
        }
    };
    let mut pending: Vec<&PlanItem> = Vec::new();
    for spec in &plan.plans {
        let body = spec.body.as_ref();
        if let Some(start) = body.start.as_deref() {
            visit(start.events.as_deref().unwrap_or_default());
        }
        pending.extend(body.members.iter());
        pending.extend(
            body.discretionary_items
                .iter()
                .flatten()
                .map(|offer| offer.item.as_ref()),
        );
        if let Some(start) = spec.start.as_deref() {
            visit(start.events.as_deref().unwrap_or_default());
        }
        if let Some(exit) = spec.exit.as_deref() {
            visit(exit.events.as_deref().unwrap_or_default());
        }
    }
    while let Some(item) = pending.pop() {
        if let Some(start) = ferrotask_engine::phase::start_of(item) {
            visit(start.events.as_deref().unwrap_or_default());
        }
        match item {
            PlanItem::TaskGroup(group) => {
                pending.extend(group.members.iter());
                pending.extend(
                    group
                        .discretionary_items
                        .iter()
                        .flatten()
                        .map(|offer| offer.item.as_ref()),
                );
            }
            PlanItem::ChoiceGroup(choice) => {
                pending.extend(choice.branches.iter().map(|branch| branch.body.as_ref()));
            }
            _ => {}
        }
    }
    found.unwrap_or_else(|| DvCodedText {
        value: kind.to_owned(),
        hyperlink: None,
        formatting: None,
        mappings: None,
        language: None,
        encoding: None,
        defining_code: CodePhrase {
            terminology_id: TerminologyId {
                value: "local".to_owned(),
            },
            code_string: kind.to_owned(),
            preferred_term: None,
        },
    })
}

/// `POST /work_plan_execution/{uid}/notification`: `notify`.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such execution or one the caller may not
/// read, [`proc::FORBIDDEN`] when an item waits for the kind and no event
/// of it admits the caller, [`proc::REQUEST`] for a body that does not read,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn notify(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let execution_id = uid(&text)?;
    binding::no_committer(&headers)?;
    let key = api.execution_key(&principal, execution_id).await?;
    api.authorise_execution(&principal, execution_id, key.as_ref())
        .await?;
    let body: Notified = binding::json(&body)?;
    let report = report(&body)?;
    let running = api.running(execution_id, key).await?;
    let kind = kind_of(&running.plan, &body.notification.kind);
    let attribution = Attribution::new(EventSource::Notification, Some(principal.actor.clone()))
        .map_err(|error| ApiError::store(&error))?;
    let at = api.now().await?;
    let now = at
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|error| ApiError::store(&error))?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC);
    let (head, _) = timing::notify(
        api.store.pool(),
        api.service.cdr(),
        execution_id,
        Notification {
            kind: &kind,
            poster: Poster {
                roles: &principal.roles,
                function: None,
                location: None,
                organisation: None,
                party: None,
            },
            attribution: &attribution,
            reason: body.notification.reason.as_deref(),
            appointment: report.as_ref(),
        },
        &now,
        running.recording(&api),
    )
    .await
    .map_err(executor_error)?;
    let sequence = head.seq;
    let after = api.work_plan_of(execution_id, running.key.as_ref()).await?;
    Ok(event_created(
        (execution_id, sequence),
        Tag::new(execution_id, after.row_version),
        after.record,
        &headers,
    ))
}

#[cfg(test)]
mod tests {
    use super::{Notified, report};

    fn body(json: &str) -> Notified {
        serde_json::from_str(json).unwrap()
    }

    const VISIT: &str = r#"{"_type": "OBJECT_REF", "namespace": "scheduling", "type": "APPOINTMENT",
        "id": {"_type": "GENERIC_ID", "value": "visit-1", "scheme": "local"}}"#;

    #[test]
    fn a_member_neither_the_notification_nor_the_appointment_defines_is_refused() {
        assert!(serde_json::from_str::<Notified>(r#"{"kind": "arrived", "priority": 1}"#).is_err());
    }

    #[test]
    fn an_appointment_notification_reports_its_appointment_and_points() {
        let moved = report(&body(&format!(
            r#"{{"kind": "appointment_moved", "appointment": {{"reference": {VISIT},
                "start": "2027-01-04T17:00:00Z", "end": "2027-01-04T17:30:00Z"}}}}"#
        )))
        .unwrap()
        .unwrap();
        let points = moved.points.unwrap();
        assert_eq!("2027-01-04T17:00:00Z", points.start.to_string());
        assert_eq!(
            Some("2027-01-04T17:30:00Z".to_owned()),
            points.end.map(|end| end.to_string())
        );
        let cancelled = report(&body(&format!(
            r#"{{"kind": "appointment_cancelled", "appointment": {{"reference": {VISIT}}}}}"#
        )))
        .unwrap()
        .unwrap();
        assert_eq!(
            None, cancelled.points,
            "a cancelled appointment has no point"
        );
        assert!(report(&body(r#"{"kind": "arrived"}"#)).unwrap().is_none());
    }

    #[test]
    fn an_appointment_notification_without_its_appointment_or_start_is_refused() {
        assert!(report(&body(r#"{"kind": "appointment_set"}"#)).is_err());
        assert!(
            report(&body(&format!(
                r#"{{"kind": "appointment_set", "appointment": {{"reference": {VISIT}}}}}"#
            )))
            .is_err(),
            "a set appointment gives its start"
        );
        assert!(
            report(&body(&format!(
                r#"{{"kind": "arrived", "appointment": {{"reference": {VISIT}}}}}"#
            )))
            .is_err(),
            "only an appointment kind reports an appointment"
        );
        assert!(
            report(&body(&format!(
                r#"{{"kind": "appointment_moved", "appointment": {{"reference": {VISIT}, "start": "tomorrow"}}}}"#
            )))
            .is_err()
        );
    }
}
