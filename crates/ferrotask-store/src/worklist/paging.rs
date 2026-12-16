// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A worklist page read past its cursor, with the cursor of the next.

use super::{Definitions, Page, WorklistError, statement};
use crate::execution::ExecutionError;
use statement::{Opened, PageRow, row_offering, row_task};
use std::collections::BTreeMap;
use uuid::Uuid;

/// The page of `rows` with the keys `opened` opened them under.
pub(super) fn paged(
    rows: Vec<PageRow>,
    definitions: &Definitions,
    opened: Opened,
    total: Option<usize>,
) -> Result<Page, WorklistError> {
    let Opened { keys, ehrs } = opened;
    let mut paged = Page {
        offerings: Vec::new(),
        order: Vec::new(),
        places: Vec::new(),
        total,
        keys: BTreeMap::new(),
        ehrs,
    };
    let mut at: BTreeMap<Uuid, usize> = BTreeMap::new();
    for mut row in rows {
        let Some(place) = row.place else {
            continue;
        };
        let Some((execution_id, task)) = row_task(&mut row, &keys)? else {
            continue;
        };
        let index = if let Some(index) = at.get(&execution_id) {
            *index
        } else {
            paged
                .offerings
                .push(row_offering(execution_id, row, definitions, &keys)?);
            let index = paged.offerings.len() - 1;
            at.insert(execution_id, index);
            index
        };
        let offering = paged
            .offerings
            .get_mut(index)
            .ok_or(ExecutionError::Inconsistent)?;
        offering.tasks.push(task);
        paged.order.push((index, offering.tasks.len() - 1));
        paged.places.push(place);
    }
    paged.keys = keys;
    Ok(paged)
}
