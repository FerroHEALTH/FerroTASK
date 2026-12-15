// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `ferrotask-console` binary: a thin entry point over the library run
//! path.

fn main() -> std::process::ExitCode {
    ferrotask_console::command::RUN.run(std::env::args(), ferrotask_console::command::dispatch)
}
