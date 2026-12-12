// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Repeated items (PROC 2.0.0 draft, `REPEAT_SPEC`).
//!
//! [`instances`] creates the instances of a parallel repeat when it is
//! reached, and [`sequential`] the next iteration of a sequential repeat
//! when one ends, after [`until`] has evaluated its `until_condition`.

pub mod instances;
pub mod sequential;
pub mod until;
