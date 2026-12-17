// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The page statement of the worklist and what it reads and opens: the
//! filter's members as it binds them, its row, the subject keys of a
//! page's tasks and the tasks and executions they open. No specification
//! governs the read: our own design.

use std::collections::BTreeMap;
use std::sync::Arc;

use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row as _};
use uuid::Uuid;

use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use super::{
    Definitions, OWNER_REF, Offering, OpenTask, PARTY, Place, SEEN, Selection, WorklistError, code,
    located, party_key,
};
use crate::execution::{self, ExecutionError, ItemRow, WorkPlanRow};
use crate::seal::{Kek, SubjectKey, clear_index};
use crate::subject::{self, SubjectError};

/// The key id a party in a record kept in the clear is matched under.
const CLEAR: Uuid = Uuid::nil();

/// A filter's members as the page statement binds them.
#[derive(Debug, Default)]
pub(super) struct Filtering {
    pub(super) roles: Option<Vec<String>>,
    pub(super) location: Option<String>,
    pub(super) owner: Option<([u8; 32], [u8; 32])>,
    pub(super) unowned: bool,
    pub(super) subject_keys: Option<Vec<Uuid>>,
    pub(super) subject_indexes: Vec<Vec<u8>>,
    pub(super) definitions: Option<Vec<String>>,
    pub(super) priorities: Option<Vec<String>>,
    pub(super) due_before: Option<(i64, i32)>,
    pub(super) coordination_only: bool,
}

impl Filtering {
    pub(super) fn of(
        selection: &Selection<'_>,
        subject_keys: &BTreeMap<Uuid, SubjectKey>,
    ) -> Result<Self, WorklistError> {
        let filter = selection.filter;
        let codes = |coded: &[DvCodedText]| {
            coded
                .iter()
                .map(code)
                .collect::<Result<Vec<_>, _>>()
                .map_err(WorklistError::Json)
        };
        let mut filtering = Self {
            roles: filter.roles.as_deref().map(codes).transpose()?,
            location: filter
                .location
                .as_deref()
                .map(code)
                .transpose()
                .map_err(WorklistError::Json)?,
            unowned: filter.unowned == Some(true),
            definitions: filter
                .definitions
                .as_ref()
                .map(|wanted| wanted.iter().map(|id| id.value.clone()).collect()),
            priorities: filter
                .priorities
                .as_deref()
                .map(|wanted| {
                    wanted
                        .iter()
                        .map(super::priority_code)
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(WorklistError::Json)
                })
                .transpose()?,
            coordination_only: filter.coordination_only == Some(true),
            ..Self::default()
        };
        if let Some(wanted) = filter.owner.as_deref() {
            let value = party_key(&wanted.namespace, &wanted.id).map_err(WorklistError::Json)?;
            filtering.owner = Some((
                selection.kek.index(OWNER_REF, &value),
                clear_index(OWNER_REF, &value),
            ));
        }
        if let Some(wanted) = &filter.subjects {
            let mut keys = Vec::new();
            for party in wanted {
                let value = party_key(&party.namespace, &party.id).map_err(WorklistError::Json)?;
                keys.push(CLEAR);
                filtering
                    .subject_indexes
                    .push(clear_index(PARTY, &value).to_vec());
                for (key_id, key) in subject_keys {
                    keys.push(*key_id);
                    filtering
                        .subject_indexes
                        .push(key.index(PARTY, &value).to_vec());
                }
            }
            filtering.subject_keys = Some(keys);
        }
        if let Some(before) = filter.due_before.as_deref() {
            let before: jiff::Timestamp = before
                .value
                .parse()
                .map_err(|_not_an_instant| ferrotask_engine::worklist::WorklistError::Instant)?;
            filtering.due_before = Some((before.as_second(), before.subsec_nanosecond()));
        }
        Ok(filtering)
    }
}

/// A subject key's row as the page statement reads it: its wrapped bytes,
/// wrap algorithm and key-encryption key, and its sealed EHR id with the
/// seal's algorithm.
type WrappedKey = (Vec<u8>, String, String, Vec<u8>, String);

/// One row of the page statement: the count when asked for and whether a
/// selected time is no instant, then a page task (none on the row of an
/// empty page) with its execution's artefact and row with the newest
/// segment of its history, its pending proposals and open holds, and the
/// wrapped subject keys of the task and the execution.
#[derive(Debug)]
pub(super) struct PageRow {
    pub(super) place: Option<Place>,
    pub(super) total: Option<i64>,
    pub(super) unread: bool,
    pub(super) task: Option<ItemRow>,
    pub(super) artefact: Option<Vec<u8>>,
    pub(super) execution: Option<WorkPlanRow>,
    pub(super) proposals: Option<String>,
    pub(super) holds: Option<String>,
    pub(super) task_key: Option<WrappedKey>,
    pub(super) execution_key: Option<WrappedKey>,
}

impl PageRow {
    pub(super) fn read(row: &PgRow) -> Result<Self, sqlx::Error> {
        let id: Option<Uuid> = row.try_get("item_execution_id")?;
        let execution_id: Option<Uuid> = row.try_get("execution_id")?;
        let state: Option<String> = row.try_get("state")?;
        let row_version: Option<i64> = row.try_get("row_version")?;
        let task = match (id, execution_id, state, row_version) {
            (Some(id), Some(execution_id), Some(state), Some(row_version)) => Some((
                id,
                execution_id,
                state,
                row.try_get("record")?,
                row.try_get("record_sealed")?,
                row.try_get("key_id")?,
                row.try_get("seal_algorithm")?,
                row_version,
            )),
            _ => None,
        };
        let status: Option<String> = row.try_get("execution_status")?;
        let execution_version: Option<i64> = row.try_get("execution_row_version")?;
        let execution = match (status, execution_version) {
            (Some(status), Some(row_version)) => Some((
                status,
                row.try_get("execution_record")?,
                row.try_get("execution_record_sealed")?,
                row.try_get("execution_key")?,
                row.try_get("execution_seal_algorithm")?,
                row_version,
                row.try_get("head")?,
            )),
            _ => None,
        };
        let wrapped = |prefix: &str| -> Result<Option<WrappedKey>, sqlx::Error> {
            let bytes: Option<Vec<u8>> = row.try_get(format!("{prefix}_wrapped").as_str())?;
            let algorithm: Option<String> =
                row.try_get(format!("{prefix}_wrap_algorithm").as_str())?;
            let kek: Option<String> = row.try_get(format!("{prefix}_kek_id").as_str())?;
            let ehr: Option<Vec<u8>> = row.try_get(format!("{prefix}_ehr").as_str())?;
            let sealed_by: Option<String> =
                row.try_get(format!("{prefix}_seal_algorithm").as_str())?;
            Ok(match (bytes, algorithm, kek, ehr, sealed_by) {
                (Some(bytes), Some(algorithm), Some(kek), Some(ehr), Some(sealed_by)) => {
                    Some((bytes, algorithm, kek, ehr, sealed_by))
                }
                _ => None,
            })
        };
        let place = match id {
            Some(id) => Some(Place {
                rank: row.try_get("rank_key")?,
                due: (
                    row.try_get("due_second_key")?,
                    row.try_get("due_nanosecond_key")?,
                ),
                available: (
                    row.try_get("available_second_key")?,
                    row.try_get("available_nanosecond_key")?,
                ),
                id,
            }),
            None => None,
        };
        Ok(Self {
            place,
            total: row.try_get("total")?,
            unread: row.try_get("unread")?,
            task,
            artefact: row.try_get("artefact_hash")?,
            execution,
            proposals: row.try_get("proposals")?,
            holds: row.try_get("holds")?,
            task_key: wrapped("task_key")?,
            execution_key: wrapped("execution_key")?,
        })
    }
}

/// The page statement over [`SEEN`]: `$10` the subject keys of a
/// compartment, `$11` to `$22` the filter, `$23` to `$28` the place the
/// page starts after ([`Place::BEFORE`] for the first page, so one plan
/// serves every page), `$29` the limit and `$30` whether to count.
///
/// Both CTEs are inlined, so the page walks `item_execution_worklist_order`
/// from the place in the draft's order and stops at the limit; the count is an initplan
/// that runs only when `$25` asks for it, and a selected time that is no
/// instant is found through `item_execution_unread`.
pub(super) fn page_statement() -> String {
    format!(
        "WITH seen AS NOT MATERIALIZED ( \
           SELECT i.item_execution_id, i.execution_id, i.key_id, w.key_id AS execution_key, \
             i.owner_index, i.owner_ref_index, i.focus_index, i.priority_code, \
             coalesce(i.priority_rank::integer, 2147483647) AS rank_key, \
             i.due_second, i.due_nanosecond, i.due_unread, \
             coalesce(i.due_second, 9223372036854775807) AS due_second_key, \
             coalesce(i.due_nanosecond, 0) AS due_nanosecond_key, i.available_unread, \
             coalesce(i.available_second, 9223372036854775807) AS available_second_key, \
             coalesce(i.available_nanosecond, 0) AS available_nanosecond_key, \
             w.definition_id, w.subject_index, f.roles, f.location, f.coordination \
           {SEEN} \
             AND (i.key_id IS NULL \
               OR EXISTS (SELECT 1 FROM subject_key k WHERE k.key_id = i.key_id)) \
             AND (w.key_id IS NULL \
               OR EXISTS (SELECT 1 FROM subject_key k WHERE k.key_id = w.key_id)) \
             AND ($10::uuid[] IS NULL OR (w.key_id = ANY($10) \
               AND (i.key_id IS NULL OR i.key_id = ANY($10)))) \
         ), matched AS NOT MATERIALIZED ( \
           SELECT s.* FROM seen s \
           WHERE ($11::text[] IS NULL OR s.roles ?| $11::text[]) \
             AND ($12::text IS NULL OR s.location = $12) \
             AND ($13::bytea IS NULL \
               OR s.owner_ref_index = CASE WHEN s.key_id IS NULL THEN $14 ELSE $13 END) \
             AND (NOT $15 OR s.owner_index IS NULL) \
             AND ($16::uuid[] IS NULL OR EXISTS ( \
               SELECT 1 FROM unnest($16::uuid[], $17::bytea[]) AS p(key_id, party) \
               WHERE (p.key_id = coalesce(s.execution_key, '{CLEAR}') \
                   AND p.party = s.subject_index) \
                 OR (p.key_id = coalesce(s.key_id, '{CLEAR}') AND p.party = s.focus_index))) \
             AND ($18::text[] IS NULL OR s.definition_id = ANY($18)) \
             AND ($19::text[] IS NULL OR s.priority_code = ANY($19)) \
             AND ($20::bigint IS NULL OR (s.due_second, s.due_nanosecond) < ($20, $21::integer)) \
             AND (NOT $22 OR s.coordination) \
         ) \
         SELECT t.total, t.unread, p.rank_key, p.due_second_key, p.due_nanosecond_key, \
           p.available_second_key, p.available_nanosecond_key, p.item_execution_id, p.state, p.record, p.record_sealed, \
           p.key_id, p.seal_algorithm, p.row_version, p.execution_id, p.artefact_hash, \
           p.execution_status, p.execution_record, p.execution_record_sealed, \
           p.execution_key, p.execution_seal_algorithm, p.execution_row_version, p.head, \
           p.proposals, p.holds, p.task_key_wrapped, p.task_key_wrap_algorithm, \
           p.task_key_kek_id, p.task_key_ehr, p.task_key_seal_algorithm, \
           p.execution_key_wrapped, p.execution_key_wrap_algorithm, p.execution_key_kek_id, \
           p.execution_key_ehr, p.execution_key_seal_algorithm \
         FROM (SELECT CASE WHEN $30 THEN (SELECT count(*) FROM matched) END AS total, \
             EXISTS (SELECT 1 FROM matched m WHERE m.due_unread OR m.available_unread) \
               OR ($20::bigint IS NOT NULL AND EXISTS (SELECT 1 FROM seen s WHERE s.due_unread)) \
               AS unread) t \
         LEFT JOIN LATERAL ( \
           SELECT row_number() OVER ( \
               ORDER BY top.rank_key, top.due_second_key, top.due_nanosecond_key, \
                 top.available_second_key, top.available_nanosecond_key, \
                 top.item_execution_id) AS place, \
             top.rank_key, top.due_second_key, top.due_nanosecond_key, \
             top.available_second_key, top.available_nanosecond_key, top.item_execution_id, i.state, i.record::text AS record, i.record_sealed, \
             i.key_id, i.seal_algorithm, i.row_version, top.execution_id, w.artefact_hash, \
             w.status AS execution_status, w.record::text AS execution_record, \
             w.record_sealed AS execution_record_sealed, w.key_id AS execution_key, \
             w.seal_algorithm AS execution_seal_algorithm, w.row_version AS execution_row_version, \
             (SELECT h.segment_id FROM history_segment h WHERE h.instance_id = top.execution_id \
               ORDER BY h.first_seq DESC LIMIT 1) AS head, \
             (SELECT coalesce(json_agg(r.record ORDER BY r.proposal_id), '[]')::text \
               FROM proposal r WHERE r.execution_id = top.execution_id \
                 AND r.proposal_state = 'pending') AS proposals, \
             (SELECT coalesce(json_agg(o.record ORDER BY o.hold_id), '[]')::text \
               FROM hold o WHERE o.execution_id = top.execution_id AND o.hold_state = 'open') \
               AS holds, \
             ki.wrapped_key AS task_key_wrapped, ki.wrap_algorithm AS task_key_wrap_algorithm, \
             ki.kek_id AS task_key_kek_id, ki.ehr_id_sealed AS task_key_ehr, \
             ki.seal_algorithm AS task_key_seal_algorithm, kw.wrapped_key AS execution_key_wrapped, \
             kw.wrap_algorithm AS execution_key_wrap_algorithm, kw.kek_id AS execution_key_kek_id, \
             kw.ehr_id_sealed AS execution_key_ehr, kw.seal_algorithm AS execution_key_seal_algorithm \
           FROM ( \
             SELECT m.item_execution_id, m.execution_id, m.rank_key, m.due_second_key, \
               m.due_nanosecond_key, m.available_second_key, m.available_nanosecond_key \
             FROM matched m \
             WHERE (m.rank_key, m.due_second_key, m.due_nanosecond_key, m.available_second_key, \
                 m.available_nanosecond_key, m.item_execution_id) \
               > ($23::integer, $24::bigint, $25::integer, $26::bigint, $27::integer, $28::uuid) \
             ORDER BY m.rank_key, m.due_second_key, m.due_nanosecond_key, \
               m.available_second_key, m.available_nanosecond_key, m.item_execution_id \
             LIMIT $29 \
           ) top \
           JOIN item_execution i ON i.item_execution_id = top.item_execution_id \
           JOIN work_plan_execution w ON w.execution_id = top.execution_id \
           LEFT JOIN subject_key ki ON ki.key_id = i.key_id \
           LEFT JOIN subject_key kw ON kw.key_id = w.key_id \
         ) p ON true \
         ORDER BY p.place"
    )
}

/// The subject keys a page opened and the EHR id each is the key of, by
/// key id.
#[derive(Debug, Default)]
pub(super) struct Opened {
    pub(super) keys: BTreeMap<Uuid, SubjectKey>,
    pub(super) ehrs: BTreeMap<Uuid, String>,
}

/// Opens the subject key `key_id` from its row `wrapped` under `kek`, with
/// the EHR id it seals, once per key into `opened`.
pub(super) fn open_into(
    opened: &mut Opened,
    kek: &Kek,
    key_id: Option<Uuid>,
    wrapped: Option<&WrappedKey>,
) -> Result<(), WorklistError> {
    let (Some(key_id), Some((bytes, algorithm, wrapped_under, ehr, sealed_by))) = (key_id, wrapped)
    else {
        return Ok(());
    };
    if opened.keys.contains_key(&key_id) {
        return Ok(());
    }
    if wrapped_under != kek.id() {
        return Err(SubjectError::KekMissing {
            key_id,
            kek_id: wrapped_under.clone(),
        }
        .into());
    }
    let key = kek
        .unwrap_key(key_id, algorithm, bytes)
        .map_err(SubjectError::from)?;
    let ehr = key
        .open(subject::EHR_ID_COLUMN, sealed_by, ehr)
        .map_err(SubjectError::from)?;
    let ehr = String::from_utf8(ehr.to_vec()).map_err(|_not_text| SubjectError::Malformed)?;
    opened.keys.insert(key_id, key);
    opened.ehrs.insert(key_id, ehr);
    Ok(())
}

/// The subject keys a filter's `subjects` are matched under: every key of
/// the tasks the caller sees, opened, since a party's index is derived from
/// each key; none when the filter names no subject.
pub(super) async fn subject_keys(
    pool: &PgPool,
    definitions: &Definitions,
    selection: &Selection<'_>,
) -> Result<BTreeMap<Uuid, SubjectKey>, WorklistError> {
    if selection.filter.subjects.is_none() {
        return Ok(BTreeMap::new());
    }
    let located = located(pool, definitions, selection.states, selection.viewing).await?;
    let key_ids: Vec<Uuid> = located
        .into_iter()
        .filter(|key_id| {
            selection
                .compartment
                .is_none_or(|keys| keys.contains(key_id))
        })
        .collect();
    Ok(subject::with_ehrs(pool, &key_ids, selection.kek)
        .await?
        .into_iter()
        .map(|(key, _ehr)| (key.key_id(), key))
        .collect())
}

/// The page task of `row`, opened with its key, with its execution id;
/// `None` on the row of an empty page.
pub(super) fn row_task(
    row: &mut PageRow,
    keys: &BTreeMap<Uuid, SubjectKey>,
) -> Result<Option<(Uuid, OpenTask)>, WorklistError> {
    let Some(item) = row.task.take() else {
        return Ok(None);
    };
    let (execution_id, key_id) = (item.1, item.5);
    let stored = execution::item_from_row(item, key_id.and_then(|key_id| keys.get(&key_id)))?;
    let ItemExecution::TaskExecution(task) = stored.record else {
        return Err(ExecutionError::Inconsistent.into());
    };
    Ok(Some((
        execution_id,
        OpenTask {
            task: *task,
            row_version: stored.row_version,
            key_id,
        },
    )))
}

/// The execution `execution_id` of `row`, opened with its key, with its
/// definition and its pending proposals and open holds, and no task yet.
pub(super) fn row_offering(
    execution_id: Uuid,
    row: PageRow,
    definitions: &Definitions,
    keys: &BTreeMap<Uuid, SubjectKey>,
) -> Result<Offering, WorklistError> {
    let (Some(artefact), Some(execution)) = (row.artefact, row.execution) else {
        return Err(ExecutionError::Inconsistent.into());
    };
    let key_id = execution.3;
    let key = key_id.and_then(|key_id| keys.get(&key_id));
    let stored = execution::work_plan_from_row(execution_id, execution, key)?;
    let definition = Arc::clone(
        definitions
            .plans
            .get(&artefact)
            .ok_or(ExecutionError::Inconsistent)?,
    );
    Ok(Offering {
        execution: stored.record,
        key_id,
        definition,
        task_definitions: Arc::clone(&definitions.refined),
        tasks: Vec::new(),
        proposals: records(row.proposals.as_deref())?,
        holds: records(row.holds.as_deref())?,
    })
}

/// Reads the JSON array of records `json`.
fn records<T: serde::de::DeserializeOwned>(json: Option<&str>) -> Result<Vec<T>, WorklistError> {
    serde_json::from_str(json.unwrap_or("[]")).map_err(WorklistError::Json)
}
