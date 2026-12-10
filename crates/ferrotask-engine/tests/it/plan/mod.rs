// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Materialisation and activation (TP §8.1): plan time to clock time and the
//! unrolling of repeat sections.

mod claim;
mod fixture;
mod instance;
mod repeat;
mod timeline;

use jiff::tz::TimeZone;

/// Central European time with its daylight-saving rule, so the tests read
/// no host time zone database.
fn amsterdam() -> TimeZone {
    TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap()
}

/// An ISO 8601 duration as the canonical JSON of `openehr-base` writes it.
fn duration(value: &str) -> String {
    format!(r#"{{"_type": "Iso8601_duration", "value": "{value}"}}"#)
}
