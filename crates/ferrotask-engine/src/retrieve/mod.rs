// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Data requirements: their compiled queries and the retrieve over the rows.
//!
//! The CDS 3.0.0 draft defines both (master06 "Data requirements and the
//! retrieve"), and the PROC 2.0.0 draft reads the same class ("Data
//! requirements and change detection").
//!
//! [`compile`] checks a `DATA_REQUIREMENT` once at load and builds its one
//! AQL query as an `openehr-query` tree, printed by that crate's canonical
//! printer, which reads every candidate entry of the archetype in one EHR.
//! A window or a currency adds the draft's time predicate, which only
//! narrows what the CDR returns: the window and the currency are applied
//! in full to the rows by the draft's temporal rules. [`rows`] runs the steps
//! that follow on the rows the caller expanded from the returned entries:
//! the window, the currency, the selection verdicts, the uncertain-row
//! rule, the order, the reduction and the cardinality. [`templates`] holds the
//! deployment's operational templates every path is checked against.
//! [`versions`] finds the version of each composition the draft reads.

pub mod compile;
pub mod rows;
pub mod templates;
pub mod versions;
