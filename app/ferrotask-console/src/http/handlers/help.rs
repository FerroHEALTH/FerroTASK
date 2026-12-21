// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `GET /help`: the book, what is new, the diagnostic and About, which
//! states this build of the console (`crate::about`).

use laravel::inertia::{self, Page, props};

use crate::about::BUILD;

/// The help page.
pub async fn show() -> Page {
    inertia::render("Help", props! { build => BUILD })
}
