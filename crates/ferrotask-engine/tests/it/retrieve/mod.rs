// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Data requirements: the compiled query, the load-time refusals and the
//! retrieve steps over the returned rows (CDS 3.0.0 draft, master06).

mod compile;
mod definition;
mod paging;
mod predicate;
mod rows;
mod templates;
mod versions;
mod watch;

use ferrotask_engine::retrieve::compile::{CompiledRequirement, Reader};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_rm::Generation;

/// Reads a requirement from its canonical JSON.
fn requirement(json: &str) -> DataRequirement {
    serde_json::from_str(json).unwrap()
}

/// Compiles a requirement for the retrieve.
fn compiled(json: &str) -> CompiledRequirement {
    CompiledRequirement::compile(
        &requirement(json),
        Reader::Retrieve,
        Generation::V1_2,
        &templates::deployed(),
        "/r",
    )
    .unwrap()
}

/// An instant in `Europe/Amsterdam`.
fn amsterdam(text: &str) -> ZonedDateTime {
    text.parse::<Timestamp>()
        .unwrap()
        .to_zoned_datetime(TimeZone::get("Europe/Amsterdam").unwrap())
}
