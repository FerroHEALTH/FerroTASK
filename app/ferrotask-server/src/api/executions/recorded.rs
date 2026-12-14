// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The history routes of an execution: its events and the one at a
//! sequence, each opened with the caller's keys or read as an erasure's
//! placeholder.

use super::authorised;

use axum::extract::{Path, RawQuery};
use axum::response::Response;
use ferrotask_store::history::{self, Slice};
use ferrotask_store::seal::SubjectKey;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::api::binding::{self, Page};
use crate::api::entry::Entry;
use crate::api::error::{ApiError, proc};
use crate::api::{Api, Principal, Shared, not_found, uid};

/// The stored JSON of the event of `row`, opened under `key` when it is
/// sealed, with no decode; `None` for a row sealed under another key.
pub(super) fn open(row: history::Row, key: Option<&SubjectKey>) -> Result<Option<Entry>, ApiError> {
    if !history::EVENT_KINDS.contains(&row.event_kind.as_str()) {
        return Err(ApiError::new(
            proc::UNAVAILABLE,
            "a history row is no execution event",
        ));
    }
    let body = match (row.key_id, &row.seal_algorithm, key) {
        (Some(_), Some(algorithm), Some(key)) => key
            .open(history::BODY_COLUMN, algorithm, &row.body)
            .map_err(|error| ApiError::store(&error))?,
        (Some(_), _, _) => return Ok(None),
        _ => Zeroizing::new(row.body),
    };
    Ok(Some(Entry::Event(body)))
}

/// The answer of `entries`, each event's stored JSON written as it is.
pub(super) fn answered(entries: &[Entry]) -> Result<Response, ApiError> {
    let shown = entries
        .iter()
        .map(Entry::shown)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(binding::read(&shown, None))
}

/// The history of the execution the caller may see from sequence `first`
/// to `last`, in sequence order, paged by `page`.
pub(crate) async fn events(
    api: &Api,
    principal: &Principal,
    execution_id: Uuid,
    range: (i64, i64),
    page: Page,
) -> Result<Vec<Entry>, ApiError> {
    let key = api.execution_key(principal, execution_id).await?;
    let stored = api.work_plan_of(execution_id, key.as_ref()).await?;
    authorised(principal, &stored.record)?;
    let key_ids = history::key_ids(api.store.pool(), execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    // NOTE: docs/architecture.md section 11.1: an event of a patient the caller does not read is absent from the answer.
    let (keys, erased) = api.history_keys(principal, key_ids).await?;
    let readable: Vec<Uuid> = keys.keys().chain(&erased).copied().collect();
    let slice = Slice::page(
        execution_id,
        range,
        &readable,
        (page.offset, Some(page.fetch)),
    );
    let rows = history::slice(api.store.pool(), &slice)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let key = row.key_id.and_then(|key_id| keys.get(&key_id));
        match row.key_id.filter(|key_id| erased.contains(key_id)) {
            Some(_) => entries.push(Entry::erased(&row)?),
            None => entries.extend(open(row, key)?),
        }
    }
    Ok(entries)
}

/// `read_history`: the execution's events the caller may see, in sequence
/// order, from `from_sequence` to `to_sequence` or within the history
/// segment `segment`, paged by `offset` and `fetch`.
///
/// # Errors
///
/// [`proc::REQUEST`] for paging that does not read, [`proc::NOT_FOUND`]
/// for no such execution or one the caller may not read, [`proc::CDR`] and
/// [`proc::UNAVAILABLE`].
pub(crate) async fn history(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let execution_id = uid(&text)?;
    let (mut from, mut to) = (i64::MIN, i64::MAX);
    for (name, value) in
        url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes())
    {
        let sequence = || {
            value.parse::<i64>().map_err(|_not_a_number| {
                ApiError::new(proc::REQUEST, format!("{name} is no integer"))
            })
        };
        match name.as_ref() {
            "from_sequence" => from = from.max(sequence()?),
            "to_sequence" => to = to.min(sequence()?),
            "segment" => {
                let segment = history::segment_of(api.store.pool(), uid(&value)?)
                    .await
                    .map_err(|error| ApiError::store(&error))?
                    .filter(|segment| {
                        segment.work_plan_execution.value() == execution_id.to_string()
                    })
                    .ok_or_else(not_found)?;
                from = from.max(segment.first_sequence);
                to = to.min(segment.last_sequence.unwrap_or(i64::MAX));
            }
            "offset" | "fetch" => {}
            _ => {
                return Err(ApiError::new(
                    proc::REQUEST,
                    format!("read_history takes no parameter {name}"),
                ));
            }
        }
    }
    let events = events(&api, &principal, execution_id, (from, to), page).await?;
    answered(&events)
}

/// One event of the execution's history by its sequence number.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such event or one the caller may not read,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub(crate) async fn event(
    api: Shared,
    principal: Principal,
    Path((text, sequence)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let sequence: i64 = sequence
        .parse()
        .map_err(|_not_a_number| ApiError::new(proc::REQUEST, "the sequence is no integer"))?;
    let range = (sequence, sequence);
    let events = events(&api, &principal, uid(&text)?, range, Page::default()).await?;
    let event = events.first().ok_or_else(not_found)?.shown()?;
    Ok(binding::read(&event, None))
}
