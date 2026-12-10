// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! GDL2 for FerroTASK: the published JSON form read onto `openehr-cds`'s
//! generated model, and the expression grammar that model's expression
//! classes are written in (`docs/architecture.md` sections 4.3 and 5.2).

pub mod expression;
pub mod read;
pub mod write;
