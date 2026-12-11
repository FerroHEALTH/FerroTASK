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

/// A journal key file, the three roles' journal certificates and a sink
/// directory for a process that commits control-plane changes, with the
/// bootstrap lines that name them.
pub(crate) struct Journal {
    key: NamedTempFile,
    certificates: NamedTempFile,
    sink: tempfile::TempDir,
}

impl Journal {
    /// Makes a new journal key and an empty sink directory.
    pub(crate) fn new() -> Self {
        let key = ferrohealth_openpgp_pq::key::Key::generate(&[
            "FerroTASK application journal key <journal@ferrotask.invalid>",
        ])
        .unwrap();
        Self::of(&key)
    }

    /// Writes `key` to a file, its certificate with a privacy and a signer
    /// role's to another, beside an empty sink directory.
    pub(crate) fn of(key: &ferrohealth_openpgp_pq::key::Key) -> Self {
        use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
        let armored = encode(&[key.signed().clone()], Encoding::Armored).unwrap();
        Self {
            key: file(&String::from_utf8(armored).unwrap()),
            certificates: file(&certificates(key)),
            sink: tempfile::tempdir().unwrap(),
        }
    }

    /// The `journal_file` and `journal_certificates_file` lines of `[keys]`.
    pub(crate) fn key_line(&self) -> String {
        format!(
            "journal_file = {:?}\njournal_certificates_file = {:?}\n",
            self.key.path().display().to_string(),
            self.certificates.path().display().to_string()
        )
    }

    /// The `[journal.sink]` table, which goes after every other table.
    pub(crate) fn sink_table(&self) -> String {
        format!(
            "[journal.sink]\nkind = \"file\"\ndirectory = {:?}\n",
            self.sink.path().display().to_string()
        )
    }

    /// The sink directory.
    pub(crate) fn sink(&self) -> &Path {
        self.sink.path()
    }
}

/// The journal certificates of `application`, the application role's key,
/// and of a new privacy and signer key, ASCII-armored in one bundle.
pub(crate) fn certificates(application: &ferrohealth_openpgp_pq::key::Key) -> String {
    use ferrohealth_openpgp_pq::certificate::encode_all;
    use ferrohealth_openpgp_pq::encoding::Encoding;
    use ferrotask_server::config::keys::journal_user_id;
    use ferrotask_store::journal::SigningRole;
    let others: Vec<_> = [SigningRole::Privacy, SigningRole::Signer]
        .into_iter()
        .map(|role| {
            ferrohealth_openpgp_pq::key::Key::generate(&[journal_user_id(role).as_str()])
                .unwrap()
                .certificate()
                .clone()
        })
        .collect();
    let mut all = vec![application.certificate().clone()];
    all.extend(others);
    String::from_utf8(encode_all(&all, Encoding::Armored).unwrap()).unwrap()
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
