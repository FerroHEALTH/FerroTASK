// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `serve` answers the health routes, `healthcheck` fails while the store is
//! unreachable, and `SIGTERM` drains within the bound.

use std::time::Duration;

use crate::support::{Journal, file, free_address, job, serve, terminate};

#[test]
fn healthcheck_fails_while_the_store_is_unreachable_and_serve_drains_on_sigterm() {
    let address = free_address();
    // NOTE: no specification governs this: our own design; port 1 holds no PostgreSQL, so the store is unreachable.
    let journal = Journal::new();
    let config = file(&format!(
        "profile = \"development\"\n\
         [server]\nlisten = \"{address}\"\nshutdown_timeout = \"5s\"\n\
         [store]\nurl = \"postgres://app:pw@localhost:1/ferrotask?sslmode=verify-full\"\n\
         [keys]\n{}{}",
        journal.key_line(),
        journal.sink_table()
    ));
    let server = serve(config.path(), address);
    let output = job(config.path(), &["healthcheck"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        !output.status.success(),
        "not ready without the store: {stdout}"
    );
    assert!(stdout.contains("503"), "readiness answers 503: {stdout}");
    let status = terminate(server, Duration::from_secs(10));
    assert!(status.success(), "a drained stop exits 0: {status:?}");
}
