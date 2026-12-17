// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The runtime settings with no store: the schema's refusals by field path,
//! the safe defaults, a settings document, the rights, and the bootstrap
//! file that no longer takes an operational key.

use ferrotask_operator_api::settings::Group;
use ferrotask_server::declaration::Declaration;
use ferrotask_server::settings::validate::{Context, Invalid, parse};

mod document;
mod journal_keys;
mod schema;
mod systems;

const CONTEXT: Context<'static> = Context {
    administrator_claim: "ferrotask-admin",
    cdr_declaration: Declaration::Undeclared,
};

fn refused(group: Group, json: &str) -> Vec<String> {
    let Invalid { errors, .. } = parse(group, json, &CONTEXT).unwrap_err();
    errors.into_iter().map(|error| error.path).collect()
}
