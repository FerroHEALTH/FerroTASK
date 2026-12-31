// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The FerroTASK server library: the run path the `ferrotask` binary and its
//! integration tests share.
//!
//! [`cli`] parses the command line, [`config`] reads the file and the
//! environment into one [`config::Settings`], `ferrohealth-telemetry`
//! installs the console, the export and the panic hook, and [`mod@serve`] serves
//! the health routes until the process is asked to stop. `migrate` applies
//! the store's migrations under the schema owner's credential and publishes
//! its settings rows to the sink, `retention run` purges the history under
//! the retention role's, [`journal`] is each process's journal lane,
//! [`halt`] holds the halt switches of a recall and the lift of safe mode,
//! [`artefact`] checks an artefact file with no CDR, [`publication`] signs
//! a release candidate as its published version, [`cdr`] reads where
//! the CDR is from the runtime settings, [`commit`] makes the engine's commit
//! points, and [`deploy`] deploys an approved artefact. `main.rs` only
//! hands in the arguments and returns the exit code. No specification
//! governs the run path: our own design, the family's shape.

pub mod api;
pub mod approval;
pub mod artefact;
pub mod audit;
pub mod authority;
pub mod callback;
pub mod cause;
pub mod cdr;
pub mod change;
pub mod cli;
pub mod commit;
pub mod config;
pub mod contest;
pub mod declaration;
pub mod deploy;
pub mod dispatch;
pub mod document;
pub mod done;
pub mod evaluation;
pub mod halt;
pub mod hooks;
pub mod indicator;
pub mod journal;
pub mod limits;
pub mod publication;
pub mod reconcile;
pub mod recovery;
pub mod reevaluate;
pub mod registration;
pub mod retention;
pub mod scheduler;
pub mod score;
pub mod serve;
pub mod settings;
pub mod smart;
pub mod subscription;
pub mod task;
pub mod terminology;
pub mod unstarted;
pub mod usage_report;
pub mod user_mapping;
pub mod wake;
pub mod watch;
pub mod worklist;

mod erasure_cli;
mod journal_cli;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use ferrohealth_config::loader::Loaded;
use ferrohealth_server::cli::{Common, ConfigCommand};
use ferrohealth_server::healthcheck::{Outcome, check, check_tls, target};
use ferrohealth_server::run::{Failure, Run, chain};
use ferrohealth_server::section::ServerSection;
use ferrohealth_server::telemetry::{Installed, TelemetryBuildError};
use ferrohealth_server::tls::{HealthcheckTls, TlsKeys};
use ferrohealth_telemetry::section::TelemetrySection;
use ferrohealth_telemetry::telemetry::Service;
use ferrotask_cds::trust::{Keyring, TrustedKey};

use crate::artefact::{Report, Templates};
use crate::cli::{
    AnchorCommand, ArtefactCommand, CheckArgs, Cli, Command, JournalCommand, KeysCommand,
    RetentionCommand, SignArgs, Trust,
};
use crate::config::error::Error;
use crate::config::{Config, Settings};
use crate::publication::PublicationKey;

/// The scope of the meter the request log records its metrics in.
pub const METER: &str = "ferrotask_server";

/// The run path of the `ferrotask` binary, which names it in every line it writes.
pub const RUN: Run = Run::new("ferrotask");

/// How long `healthcheck` waits for the readiness answer, shorter than the
/// five seconds a container `HEALTHCHECK` commonly allows.
pub const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// Runs the job `cli` names on the runtime of [`RUN`] and returns its exit
/// code.
///
/// # Errors
///
/// Returns the [`Failure`] of a configuration that does not resolve (exit
/// 78, or exit 1 for `healthcheck`) and of a job that fails.
pub async fn dispatch(cli: Cli) -> Result<ExitCode, Failure> {
    if let Command::Keys { command } = &cli.command {
        match command {
            KeysCommand::JournalKey { role } => {
                let role = match role {
                    cli::Role::Application => ferrotask_store::journal::SigningRole::Application,
                    cli::Role::Privacy => ferrotask_store::journal::SigningRole::Privacy,
                    cli::Role::Signer => ferrotask_store::journal::SigningRole::Signer,
                };
                return make_key(&config::keys::journal_user_id(role));
            }
            KeysCommand::JournalCertificates => return journal_cli::journal_certificates(),
            KeysCommand::AnchorKey => return make_key("FerroTASK anchor key"),
            KeysCommand::PublicationKey(args) => return publication_key(args),
            KeysCommand::RotateLookup { .. } => {}
        }
    }
    if let Command::Artefact {
        command: ArtefactCommand::Sign(args),
    } = cli.command
    {
        return Box::pin(artefact_sign(args)).await;
    }
    if let Command::Artefact {
        command: ArtefactCommand::Check(args),
    } = cli.command
    {
        let loaded = Config::load(&cli.config).map_err(Failure::refused_configuration)?;
        return artefact_check(&loaded, args).await;
    }
    let loaded = Config::load(&cli.config).and_then(|loaded| {
        loaded
            .settings()
            .resolve()
            .map(|settings| (loaded, settings))
    });
    let (loaded, settings) = loaded.map_err(|error| match &cli.command {
        Command::Common(common) => common.refused(error),
        Command::Migrate
        | Command::Anchor { .. }
        | Command::RestoreAnchor(_)
        | Command::RestoreReport
        | Command::Verify
        | Command::Erasure { .. }
        | Command::Journal { .. }
        | Command::Retention { .. }
        | Command::Keys { .. }
        | Command::Artefact { .. } => Failure::refused_configuration(error),
    })?;
    match cli.command {
        Command::Common(Common::Config {
            command: ConfigCommand::Check,
        }) => config_check(&loaded, &settings),
        Command::Common(Common::Healthcheck) => Ok(healthcheck(&settings.server).await),
        Command::Common(Common::Serve) => Box::pin(serve(settings)).await,
        Command::Migrate => Box::pin(migrate(settings)).await,
        Command::Anchor {
            command: AnchorCommand::Sign,
        } => journal_cli::anchor_sign(settings).await,
        Command::RestoreAnchor(args) => {
            Box::pin(journal_cli::restore_anchor(settings, &args)).await
        }
        Command::Verify => journal_cli::verify(settings).await,
        Command::RestoreReport => journal_cli::restore_report(settings).await,
        Command::Erasure { command } => Box::pin(erasure_cli::erasure(settings, command)).await,
        Command::Keys {
            command: KeysCommand::RotateLookup { to },
        } => erasure_cli::rotate_lookup(settings, &to).await,
        Command::Keys { .. }
        | Command::Artefact {
            command: ArtefactCommand::Sign(_),
        } => Ok(ExitCode::SUCCESS),
        Command::Journal {
            command: JournalCommand::ResolveFork,
        } => journal_cli::resolve_fork(settings).await,
        Command::Journal {
            command: JournalCommand::AcceptGap { apply, by, reason },
        } => journal_cli::accept_gap(settings, apply, (&by, &reason)).await,
        Command::Retention {
            command: RetentionCommand::Run,
        } => retention_run(settings).await,
        Command::Artefact {
            command: ArtefactCommand::Check(args),
        } => artefact_check(&loaded, args).await,
    }
}

/// Reads the file `path` names, as the context of a failure that names it.
fn read(path: &std::path::Path) -> Result<String, Failure> {
    std::fs::read_to_string(path).map_err(|error| {
        Failure::from(error).with_context(format!("{} does not read", path.display()))
    })
}

/// Runs `artefact check`: the artefact and the OPT files it is given read,
/// under the settings document it is given or the settings of the store the
/// configuration names, and its report printed. It exits 1 when a file is
/// refused.
#[expect(
    clippy::print_stdout,
    reason = "the job's load report goes to standard output"
)]
async fn artefact_check(loaded: &Loaded<Config>, args: CheckArgs) -> Result<ExitCode, Failure> {
    // Every artefact file must read, so a missing one fails the check first.
    let mut artefacts = Vec::with_capacity(args.artefacts.len());
    for path in &args.artefacts {
        artefacts.push((path.display().to_string(), read(path)?));
    }
    let mut files = Vec::with_capacity(args.templates.len());
    for path in &args.templates {
        files.push((path.display().to_string(), read(path)?));
    }
    let templates = Templates::new(files).map_err(|error| {
        Failure::from(error).with_context("the OPT files do not serve the check")
    })?;
    let keyring = trusted(&args.trust)?;
    // NOTE: docs/architecture.md section 25.11: the check runs under valid settings, the document's or the store's.
    match &args.settings {
        Some(path) => {
            let claim = loaded.settings().auth.administrator_claim.as_deref();
            let context = settings::validate::Context {
                administrator_claim: claim.map_or("", |claim| claim),
                cdr_declaration: declaration::Declaration::Unread,
            };
            match settings::document::read(&read(path)?, &context) {
                Ok(_snapshot) => {}
                Err(error) => {
                    println!("ferrotask: {}: refused: {error}", path.display());
                    if let settings::document::DocumentError::Invalid(groups) = &error {
                        for invalid in groups {
                            for field in &invalid.errors {
                                println!(
                                    "{}.{}: must be {}",
                                    invalid.group, field.path, field.rule
                                );
                            }
                        }
                    }
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        None => {
            stored_settings(loaded).await?;
        }
    }
    for template_id in templates.ids() {
        println!("ferrotask: template {template_id} reads");
    }
    for trust in &args.trust {
        println!(
            "ferrotask: key file {} trusted for {}",
            trust.file.display(),
            trust.namespace
        );
    }
    let report = artefact::check(&templates, &keyring, &artefacts);
    match &report {
        Report::Artefacts(error) => println!("ferrotask: refused: the templates: {error}"),
        Report::Files(files) => {
            for (name, finding) in files {
                for line in finding.to_string().lines() {
                    println!("ferrotask: {name}: {line}");
                }
            }
        }
    }
    Ok(if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The keyring that trusts each `--trust` key.
fn trusted(trust: &[Trust]) -> Result<Keyring, Failure> {
    let mut keyring = Keyring::default();
    for entry in trust {
        let file = std::fs::read(&entry.file).map_err(|error| {
            Failure::from(error).with_context(format!("{} does not read", entry.file.display()))
        })?;
        let key = TrustedKey::read(&file).map_err(|error| {
            Failure::from(error).with_context(format!("{} is no trusted key", entry.file.display()))
        })?;
        keyring = keyring.with_key(entry.namespace.clone(), key);
    }
    Ok(keyring)
}

/// Runs `artefact sign`: the dependencies load in order, then the release
/// candidate is signed as its published version, written to standard
/// output. It reads no configuration.
#[expect(
    clippy::print_stdout,
    reason = "the job writes the published artefact to standard output"
)]
async fn artefact_sign(args: SignArgs) -> Result<ExitCode, Failure> {
    let key = match args.format {
        cli::SignatureFormat::Openpgp => {
            PublicationKey::openpgp(&args.key, args.password_file.as_deref())
        }
        cli::SignatureFormat::Jws => {
            PublicationKey::jws(&args.key, args.key_id.clone().unwrap_or_default())
        }
    }
    .map_err(|error| Failure::from(error).with_context("the signing key does not serve"))?;
    let mut files = Vec::with_capacity(args.templates.len());
    for path in &args.templates {
        files.push((path.display().to_string(), read(path)?));
    }
    let templates = Templates::new(files).map_err(|error| {
        Failure::from(error).with_context("the OPT files do not serve the signing")
    })?;
    let mut sets = artefact::Sets::new(&templates, trusted(&args.trust)?).map_err(|error| {
        Failure::from(error).with_context("the OPT files do not serve the signing")
    })?;
    for path in &args.depends {
        let finding = sets.load(&read(path)?);
        if !finding.loaded() {
            return Err(Failure::from(std::io::Error::other(finding.to_string()))
                .with_context(format!("the dependency {} does not load", path.display())));
        }
    }
    let text = read(&args.artefact)?;
    let publication = publication::Publication {
        signer: &args.signer,
        approver: &args.approver,
        digest: &args.digest,
        at: jiff::Timestamp::now(),
    };
    let published = publication::sign(&mut sets, &text, &key, &publication)
        .await
        .map_err(|error| {
            Failure::from(error).with_context(format!("{} is not signed", args.artefact.display()))
        })?;
    println!("{published}");
    Ok(ExitCode::SUCCESS)
}

/// The current settings of the store the configuration names, read as the
/// application role.
async fn stored_settings(
    loaded: &Loaded<Config>,
) -> Result<ferrotask_operator_api::settings::schema::Groups, Failure> {
    let resolved = loaded
        .settings()
        .resolve()
        .map_err(Failure::refused_configuration)?;
    let store = ferrotask_store::store::Store::connect(&resolved.store.application, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let rows = ferrotask_store::settings::current(store.pool()).await;
    store.close().await;
    let rows = rows.map_err(|error| {
        Failure::from(error).with_context("the settings could not be read from the store")
    })?;
    let snapshot = settings::snapshot::from_rows(&rows).map_err(|error| {
        Failure::from(error).with_context("the store's settings cannot be served")
    })?;
    Ok(snapshot.groups().clone())
}

/// Writes a new ML-DSA-65+Ed25519 key with the user id `name` to standard
/// output.
#[expect(
    clippy::print_stdout,
    reason = "the job writes the key it makes on standard output"
)]
fn make_key(name: &str) -> Result<ExitCode, Failure> {
    use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
    let key = ferrohealth_openpgp_pq::key::Key::generate(&[name])
        .map_err(|error| Failure::from(error).with_context("the key could not be made"))?;
    let armored = encode(&[key.signed().clone()], Encoding::Armored)
        .map_err(|error| Failure::from(error).with_context("the key could not be written"))?;
    print!("{}", String::from_utf8_lossy(&armored));
    Ok(ExitCode::SUCCESS)
}

/// Runs `keys publication-key`: makes a signer's key, writes its secret
/// and its public half to new files and prints the key id.
#[expect(
    clippy::print_stdout,
    reason = "the job prints the key id `artefact sign` names"
)]
fn publication_key(args: &cli::PublicationKeyArgs) -> Result<ExitCode, Failure> {
    let made = publication::MadeKey::new(args.format, &args.signer)
        .map_err(|error| Failure::from(error).with_context("the key could not be made"))?;
    write_new(&args.secret, made.secret(), true)?;
    write_new(&args.public, made.public(), false)?;
    println!("ferrotask: key id {}", made.key_id());
    Ok(ExitCode::SUCCESS)
}

/// Writes `text` to `path`, which must not exist; a `secret` file is
/// readable by its owner alone.
fn write_new(path: &std::path::Path, text: &str, secret: bool) -> Result<(), Failure> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let written = options
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()));
    written.map_err(|error| {
        Failure::from(error).with_context(format!("{} is not written", path.display()))
    })
}

/// Installs the telemetry `section` asks for, described as the `ferrotask`
/// service: its console, its export over `[telemetry.otlp.tls]` and the
/// panic hook.
///
/// # Errors
///
/// Returns every [`TelemetryBuildError`] of `ferrohealth-server`'s
/// installer.
pub fn telemetry(section: &TelemetrySection) -> Result<Installed, TelemetryBuildError> {
    ferrohealth_server::telemetry::install(
        section,
        Service::new("ferrotask", env!("CARGO_PKG_VERSION")),
    )
}

/// Runs `config check`: every key printed with where it came from and every
/// secret masked, and nothing bound.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
fn config_check(loaded: &Loaded<Config>, settings: &Settings) -> Result<ExitCode, Failure> {
    let code = ferrohealth_server::run::config_check(loaded)?;
    println!(
        "ferrotask: the configuration is accepted ({} profile)",
        match settings.profile {
            config::Profile::Production => "production",
            config::Profile::Development => "development",
        }
    );
    if settings.credentials.service_cdr.is_some() {
        println!("{}", change::REQUIREMENTS);
    }
    Ok(code)
}

/// Runs `healthcheck` and reports the outcome as one line.
#[expect(
    clippy::print_stdout,
    reason = "the job's one answer goes to standard output"
)]
async fn healthcheck(server: &ServerSection) -> ExitCode {
    let outcome = probe(server).await;
    println!("ferrotask: {outcome}");
    if outcome.exit_code() == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Asks the server `section` configures for `{base}/health/readiness`, over
/// the TLS `[server.tls]` configures, on the loopback when it listens on
/// every interface: the container's `HEALTHCHECK`.
pub async fn probe(section: &ServerSection) -> Outcome {
    let address = target(section.listen);
    let base = section.base_path.as_str();
    match &section.tls {
        None => check(address, base, HEALTHCHECK_TIMEOUT).await,
        Some(tls) => match HealthcheckTls::read_of(tls, TlsKeys::SERVER) {
            Ok(pinned) => check_tls(address, base, HEALTHCHECK_TIMEOUT, &pinned).await,
            Err(error) => Outcome::Failed(format!("the TLS files do not read: {error}")),
        },
    }
}

/// Runs `serve`: the telemetry installed, then the health routes served
/// until `SIGTERM` or `SIGINT` and the bounded drain.
async fn serve(mut settings: Settings) -> Result<ExitCode, Failure> {
    let (key, sink) = journal_parts(settings.keys.journal.take(), settings.journal.sink.take())?;
    let keyring = settings.keys.journal_certificates.take().ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("keys.journal_certificates_file"),
        })
    })?;
    let installed = telemetry(&settings.telemetry).map_err(Failure::refused_configuration)?;
    let code = match Box::pin(serve::serve(
        settings,
        Arc::new(key),
        Arc::from(keyring),
        sink,
        Arc::clone(installed.telemetry()),
    ))
    .await
    {
        Ok(()) => {
            tracing::info!("ferrotask stopped");
            ExitCode::SUCCESS
        }
        Err(error) => {
            tracing::error!(error = %chain(&error), "cannot serve");
            ExitCode::FAILURE
        }
    };
    installed.shutdown();
    Ok(code)
}

/// Runs `migrate`: the store's pending migrations applied under the schema
/// owner's credential, under the advisory lock.
#[expect(
    clippy::print_stdout,
    reason = "the job reports its one answer on standard output"
)]
async fn migrate(settings: Settings) -> Result<ExitCode, Failure> {
    let owner = settings.store.owner.ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("store.owner_url"),
        })
    })?;
    let (journal, sink) = journal_parts(settings.keys.journal, settings.journal.sink)?;
    ferrotask_store::store::migrate(&owner)
        .await
        .map_err(|error| Failure::from(error).with_context("the migrations failed"))?;
    println!("ferrotask: the store's migrations are applied");
    let store = ferrotask_store::store::Store::connect(&owner, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let lane = journal::Lane::new(store.clone(), sink, Arc::new(journal));
    let report = settings::migrate::run(&store, &lane).await;
    store.close().await;
    let report = report
        .map_err(|error| Failure::from(error).with_context("the settings migrations failed"))?;
    for group in &report.seeded {
        println!("ferrotask: the {group} settings are seeded at their defaults");
    }
    for (group, from, to) in &report.migrated {
        println!("ferrotask: the {group} settings are migrated from schema version {from} to {to}");
    }
    if let Some(pass) = &report.published {
        println!(
            "ferrotask: {} journal entries are published to the sink",
            pass.published.appended.len()
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Returns the setting `key` names, or the refusal that it is missing.
fn required<T>(value: Option<T>, key: &str) -> Result<T, Failure> {
    value.ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: key.to_owned(),
        })
    })
}

/// Runs `retention run`: the history rows past the periods of the
/// `retention` runtime setting purged under the retention role's
/// credential, as the store's row-level policy admits them.
#[expect(
    clippy::print_stdout,
    reason = "the job reports its one answer on standard output"
)]
async fn retention_run(settings: Settings) -> Result<ExitCode, Failure> {
    let options = settings.store.retention.ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("store.retention_url"),
        })
    })?;
    let store = ferrotask_store::store::Store::connect(&options, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let report = retention::run(&store).await;
    store.close().await;
    let report =
        report.map_err(|error| Failure::from(error).with_context("the retention run failed"))?;
    println!(
        "ferrotask: {} history rows past retention are deleted",
        report.deleted
    );
    Ok(ExitCode::SUCCESS)
}

/// Connects with one session over `options`, the connection `key` names.
async fn connect(
    options: Option<&ferrotask_store::transport::StoreOptions>,
    key: &str,
) -> Result<ferrotask_store::store::Store, Failure> {
    let options = options.ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: key.to_owned(),
        })
    })?;
    ferrotask_store::store::Store::connect(options, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))
}

/// Returns the journal key and the sink a job that commits a control-plane
/// change needs.
///
/// # Errors
///
/// Returns the refused configuration naming the key that is missing.
fn journal_parts(
    key: Option<config::keys::JournalKey>,
    sink: Option<ferrotask_store::sink::Sink>,
) -> Result<(config::keys::JournalKey, ferrotask_store::sink::Sink), Failure> {
    let key = key.ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("keys.journal_file"),
        })
    })?;
    let sink = sink.ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("journal.sink"),
        })
    })?;
    Ok((key, sink))
}

/// Reads the segment policy of the settings in `store`.
async fn store_policy(
    store: &ferrotask_store::store::Store,
) -> Result<ferrotask_store::journal::publish::SegmentPolicy, Failure> {
    let rows = ferrotask_store::settings::current(store.pool())
        .await
        .map_err(|error| Failure::from(error).with_context("the settings do not read"))?;
    let snapshot = settings::snapshot::from_rows(&rows)
        .map_err(|error| Failure::from(error).with_context("the settings do not read"))?;
    Ok(journal::policy(snapshot.groups()))
}
