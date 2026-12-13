// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The appointments an external scheduling system reports to an execution
//! (PROC 2.0.0 draft, `APPOINTMENT_EVENT` and rule E21;
//! `docs/architecture.md` section 7.5).
//!
//! A scheduling system posts `notify` to the execution with the kind
//! `appointment_set`, `appointment_moved` or `appointment_cancelled` and the
//! appointment's `OBJECT_REF` with its start and end. [`record`] keeps the
//! appointment's points in its `appointment` row in the notification's
//! transaction, and the execution's timers are derived again with the
//! points ([`crate::rearm`]): an `APPOINTMENT_EVENT` that names it is armed
//! at its point, moved to the new one, or disarmed when it is cancelled,
//! and a timer already claimed or fired is left as it is. [`Booked`] gives
//! every arming the points the execution was told of, read only when its
//! definition waits for an appointment. FerroTASK names no scheduling
//! standard: our own design over the draft's "when the scheduling system
//! notifies it".

use std::collections::BTreeMap;

use ferrotask_engine::arm::Appointments;
use ferrotask_engine::arm::events::names_appointments;
use ferrotask_engine::focus;
use ferrotask_engine::phase::Supplied;
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_proc::draft::proc_2_0::definition::appointment_event::AppointmentEvent;
use openehr_proc::draft::proc_2_0::definition::item_point::ItemPoint;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, ExecutionError};
use crate::executor::ExecutorError;
use crate::seal::SubjectKey;
use crate::transition::Recording;

/// The notification kind that sets an appointment's points.
pub const SET: &str = "appointment_set";
/// The notification kind that moves an appointment's points.
pub const MOVED: &str = "appointment_moved";
/// The notification kind that cancels an appointment.
pub const CANCELLED: &str = "appointment_cancelled";

/// What a scheduling system reported of one appointment.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The appointment, as its `APPOINTMENT_EVENT`s name it.
    pub appointment: ObjectRef,
    /// Its points now; `None` once cancelled.
    pub points: Option<Points>,
}

/// An appointment's start and end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Points {
    /// Its start.
    pub start: Timestamp,
    /// Its end, when the scheduling system gives one.
    pub end: Option<Timestamp>,
}

/// Keeps `report` in `tx` as the appointment's row of `execution_id`, keyed
/// by the appointment's `OBJECT_REF` as JSON.
///
/// # Errors
///
/// Returns [`ExecutionError`] when the reference does not encode or the
/// statement fails.
pub async fn record(
    tx: &mut PgConnection,
    execution_id: Uuid,
    report: &Report,
) -> Result<(), ExecutionError> {
    let micros = |at: Timestamp| at.as_microsecond();
    let (start, end) = match report.points {
        Some(points) => (Some(micros(points.start)), points.end.map(micros)),
        None => (None, None),
    };
    sqlx::query(
        "INSERT INTO appointment (execution_id, appointment, start_at, end_at, cancelled) \
         VALUES ($1, $2, timestamptz 'epoch' + $3 * interval '1 microsecond', \
           timestamptz 'epoch' + $4 * interval '1 microsecond', $5) \
         ON CONFLICT (execution_id, appointment) DO UPDATE SET start_at = excluded.start_at, \
           end_at = excluded.end_at, cancelled = excluded.cancelled",
    )
    .bind(execution_id)
    .bind(serde_json::to_string(&report.appointment)?)
    .bind(start)
    .bind(end)
    .bind(report.points.is_none())
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Keeps `report`, when a notification reports an appointment, and derives
/// the timers of `execution_id` again with it in `tx`.
///
/// # Errors
///
/// Returns [`ExecutorError::Execution`] when the report is not kept and
/// [`ExecutorError::Read`] when the timers are not derived.
pub(crate) async fn reported(
    tx: &mut PgConnection,
    execution_id: Uuid,
    report: Option<&Report>,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let Some(report) = report else {
        return Ok(());
    };
    record(tx, execution_id, report).await?;
    crate::rearm::execution(
        tx,
        execution_id,
        recording.subject,
        crate::rearm::Held::Kept,
    )
    .await
    .map_err(|error| ExecutorError::Read(Box::new(error)))?;
    Ok(())
}

/// The appointments one execution was told of, with the values its
/// `APPOINTMENT_EVENT`s name them by.
#[derive(Debug, Default)]
pub struct Booked {
    plan: Option<WorkPlan>,
    values: Vec<Supplied>,
    points: BTreeMap<String, (Option<Timestamp>, Option<Timestamp>)>,
}

impl Booked {
    /// The appointments of `execution_id` for arming `definition` in `tx`:
    /// none, with no read, when the definition waits for no appointment.
    ///
    /// # Errors
    ///
    /// Returns [`ExecutionError`] when a read fails or a stored point is
    /// out of range.
    pub async fn read(
        tx: &mut PgConnection,
        execution_id: Uuid,
        definition: &WorkPlan,
        key: Option<&SubjectKey>,
    ) -> Result<Self, ExecutionError> {
        if !names_appointments(definition) {
            return Ok(Self::default());
        }
        let rows: Vec<(String, Option<i64>, Option<i64>)> = sqlx::query_as(
            "SELECT appointment, (extract(epoch FROM start_at) * 1000000)::bigint, \
             (extract(epoch FROM end_at) * 1000000)::bigint \
             FROM appointment WHERE execution_id = $1 AND NOT cancelled",
        )
        .bind(execution_id)
        .fetch_all(&mut *tx)
        .await?;
        let at = |micros: Option<i64>| {
            micros
                .map(Timestamp::from_microsecond)
                .transpose()
                .map_err(|_range| ExecutionError::Inconsistent)
        };
        let mut points = BTreeMap::new();
        for (appointment, start, end) in rows {
            points.insert(appointment, (at(start)?, at(end)?));
        }
        let values = execution::values(tx, execution_id, key).await?;
        Ok(Self {
            plan: Some(definition.clone()),
            values: crate::executor::supplied(&values),
            points,
        })
    }
}

impl Appointments for Booked {
    fn point(&self, event: &AppointmentEvent) -> Option<Timestamp> {
        let plan = self.plan.as_ref()?;
        // NOTE: PROC 2.0.0 draft, APPOINTMENT_EVENT: an expression that names no appointment, or does not evaluate, gives no point, so nothing is armed for it.
        let named = focus::evaluate(plan, &event.appointment, &self.values).ok()??;
        let (start, end) = self.points.get(&serde_json::to_string(&named).ok()?)?;
        match event.point {
            ItemPoint::Start => *start,
            ItemPoint::End => *end,
            ItemPoint::Other(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "the definition and the appointment are built as canonical JSON"
    )]

    use std::collections::BTreeMap;

    use ferrotask_engine::arm::Appointments;
    use ferrotask_engine::phase::Supplied;
    use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
    use openehr_proc::draft::proc_2_0::definition::appointment_event::AppointmentEvent;
    use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
    use serde_json::{Value, json};

    use super::Booked;

    fn visit() -> Value {
        json!({
            "_type": "OBJECT_REF", "namespace": "scheduling", "type": "APPOINTMENT",
            "id": {"_type": "GENERIC_ID", "value": "visit-1", "scheme": "local"}
        })
    }

    fn plan() -> WorkPlan {
        serde_json::from_value(json!({
            "_type": "WORK_PLAN",
            "definition_id": {"_type": "DEFINITION_ID",
                "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.visit.v1.0.0"},
            "name": {"_type": "DV_TEXT", "value": "Visit"},
            "archetype_node_id": "id1",
            "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
            "subject_kind": "individual",
            "context": [{"_type": "PARAMETER_VARIABLE", "name": "clinic_visit", "type": "OBJECT_REF",
                "patient_derived": false, "is_mandatory": true}],
            "plans": [{"_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
                "name": {"_type": "DV_TEXT", "value": "plan"},
                "body": {"_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                    "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                    "ordering": "parallel", "join": "all", "members": [{"_type": "PERFORMABLE_TASK",
                        "id": "prepare", "archetype_node_id": "id9",
                        "name": {"_type": "DV_TEXT", "value": "prepare"}, "required": true}]}}]
        }))
        .unwrap()
    }

    fn event(point: &str) -> AppointmentEvent {
        serde_json::from_value(json!({
            "_type": "APPOINTMENT_EVENT",
            "appointment": {"_type": "CONTEXT_EXPRESSION", "expression": "clinic_visit", "type": "OBJECT_REF"},
            "point": point
        }))
        .unwrap()
    }

    #[test]
    fn an_appointment_event_reads_the_point_of_the_appointment_its_expression_names() {
        let appointment: ObjectRef = serde_json::from_value(visit()).unwrap();
        let start = "2027-01-04T15:00:00Z".parse().unwrap();
        let booked = Booked {
            plan: Some(plan()),
            values: vec![Supplied {
                name: "clinic_visit".to_owned(),
                r#type: "OBJECT_REF".to_owned(),
                value: visit(),
            }],
            points: BTreeMap::from([(
                serde_json::to_string(&appointment).unwrap(),
                (Some(start), None),
            )]),
        };
        assert_eq!(Some(start), booked.point(&event("start")));
        assert_eq!(None, booked.point(&event("end")), "no end was reported");
        assert_eq!(
            None,
            Booked::default().point(&event("start")),
            "an appointment never reported has no point"
        );
    }
}
