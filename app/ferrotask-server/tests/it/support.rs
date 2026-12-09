// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The suite's harness: a free port, a configuration file, and the
//! `ferrotask` binary started and stopped.

use std::io::Write as _;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::NamedTempFile;

/// The binary under test.
pub(crate) const BINARY: &str = env!("CARGO_BIN_EXE_ferrotask");

/// A loopback address no listener holds now.
pub(crate) fn free_address() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap()
}

/// Writes `text` to a file the configuration names.
pub(crate) fn file(text: &str) -> NamedTempFile {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(text.as_bytes()).unwrap();
    file
}

/// Runs `ferrotask` with `args` under the configuration file `config`.
pub(crate) fn job(config: &Path, args: &[&str]) -> Output {
    Command::new(BINARY)
        .arg("--config")
        .arg(config)
        .args(args)
        .env_remove("RUST_LOG")
        .output()
        .unwrap()
}

/// Starts `ferrotask serve` under `config` and waits until `address`
/// accepts a connection.
pub(crate) fn serve(config: &Path, address: SocketAddr) -> Child {
    let child = Command::new(BINARY)
        .arg("--config")
        .arg(config)
        .arg("serve")
        .env("FERROTASK__USAGE_REPORT__ENABLED", "false")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(address).is_err() {
        assert!(Instant::now() < deadline, "the server listens within 20 s");
        std::thread::sleep(Duration::from_millis(50));
    }
    child
}

/// Starts `ferrotask serve` under `config` with its standard output and
/// error written to `log`, and waits until `address` accepts a connection.
pub(crate) fn serve_logged(config: &Path, address: SocketAddr, log: &Path) -> Child {
    let out = std::fs::File::create(log).unwrap();
    let err = out.try_clone().unwrap();
    let child = Command::new(BINARY)
        .arg("--config")
        .arg(config)
        .arg("serve")
        .env("FERROTASK__USAGE_REPORT__ENABLED", "false")
        .env_remove("RUST_LOG")
        .stdout(out)
        .stderr(err)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(address).is_err() {
        assert!(Instant::now() < deadline, "the server listens within 20 s");
        std::thread::sleep(Duration::from_millis(50));
    }
    child
}

/// Returns the body `GET path` answers on `address`, over plain HTTP/1.1.
pub(crate) fn get(address: SocketAddr, path: &str) -> String {
    use std::io::Read as _;
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

/// Sends `SIGTERM` to `child` and waits for it to exit, at most `bound`.
pub(crate) fn terminate(mut child: Child, bound: Duration) -> ExitStatus {
    let pid = rustix::process::Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    let deadline = Instant::now() + bound;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("the server did not stop within {bound:?} of SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
