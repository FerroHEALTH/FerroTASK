// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `ferrotask` binary: the run path of `ferrohealth-server` over the
//! library's dispatch.

fn main() -> std::process::ExitCode {
    ferrotask_server::RUN.run(std::env::args(), ferrotask_server::dispatch)
}
