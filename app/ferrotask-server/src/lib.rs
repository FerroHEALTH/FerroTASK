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
//! [`artefact`] checks an artefact file with no CDR, and [`cdr`] reads where
//! the CDR is from the runtime settings. `main.rs` only hands in the
//! arguments and returns the exit code. No specification governs the run
//! path: our own design, the family's shape.

pub mod artefact;
pub mod cdr;
pub mod cli;
pub mod config;
pub mod indicator;
pub mod journal;
pub mod retention;
pub mod serve;
pub mod settings;
pub mod terminology;
pub mod usage_report;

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

use crate::artefact::{CheckTerminology, Report, Templates};
use crate::cli::{
    AnchorCommand, ArtefactCommand, CheckArgs, Cli, Command, JournalCommand, KeysCommand,
    RetentionCommand,
};
use crate::config::error::Error;
use crate::config::{Config, Settings};

/// The scope of the meter the request log records its metrics in.
pub const METER: &str = "ferrotask_server";

/// The run path of the `ferrotask` binary, which names it in every line it
/// writes.
pub const RUN: Run = Run::new("ferrotask");

/// How long `healthcheck` waits for the readiness answer, shorter than the
/// five seconds a container `HEALTHCHECK` commonly allows.
pub const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// Installs `ferrohealth-server`'s `tls::provider()` as the rustls process
/// default, unless one is installed, so a client built over the defaults
/// offers X25519MLKEM768 first, then X25519, P-256 and P-384.
pub fn install_tls_provider() {
    // TODO(#452): drop once ferrohealth-server 0.16.5 installs it in `run::Run`.
    // NOTE: RFC 10024; rustls 0.23.48 orders its default groups P-384 before
    // X25519, and reqwest builds its rustls configuration over the process default.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // An `Err` means another caller installed one first, which serves.
        drop(rustls::crypto::CryptoProvider::install_default(
            Arc::unwrap_or_clone(ferrohealth_server::tls::provider()),
        ));
    }
}

/// Runs the job `cli` names on the runtime of [`RUN`] and returns its exit
/// code.
///
/// # Errors
///
/// Returns the [`Failure`] of a configuration that does not resolve (exit
/// 78, or exit 1 for `healthcheck`) and of a job that fails.
pub async fn dispatch(cli: Cli) -> Result<ExitCode, Failure> {
    install_tls_provider();
    if let Command::Keys { command } = &cli.command {
        return match command {
            KeysCommand::JournalKey => make_key("FerroTASK application journal key"),
            KeysCommand::AnchorKey => make_key("FerroTASK anchor key"),
        };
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
        | Command::Verify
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
        Command::Migrate => migrate(settings).await,
        Command::Anchor {
            command: AnchorCommand::Sign,
        } => anchor_sign(settings).await,
        Command::Verify => verify(settings).await,
        Command::Keys { .. } => Ok(ExitCode::SUCCESS),
        Command::Journal {
            command: JournalCommand::ResolveFork,
        } => resolve_fork(settings).await,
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

/// Runs `artefact check`: the artefact read, validated and compiled against
/// the OPT files it is given, under the settings document it is given or
/// the settings of the store the configuration names, and its load report
/// printed; exit 1 when the artefact or the settings document is refused.
#[expect(
    clippy::print_stdout,
    reason = "the job's load report goes to standard output"
)]
async fn artefact_check(loaded: &Loaded<Config>, args: CheckArgs) -> Result<ExitCode, Failure> {
    let name = args.artefact.display().to_string();
    let text = read(&args.artefact)?;
    let mut files = Vec::with_capacity(args.templates.len());
    for path in &args.templates {
        files.push((path.display().to_string(), read(path)?));
    }
    let templates = Templates::new(files).map_err(|error| {
        Failure::from(error).with_context("the OPT files do not serve the check")
    })?;
    let groups = match &args.settings {
        Some(path) => {
            let claim = loaded.settings().auth.administrator_claim.as_deref();
            let context = settings::validate::Context {
                administrator_claim: claim.map_or("", |claim| claim),
                cdr_binds_system_caller: false,
            };
            match settings::document::read(&read(path)?, &context) {
                Ok(snapshot) => snapshot.groups().clone(),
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
        None => stored_settings(loaded).await?,
    };
    let port = CheckTerminology::of(&groups.terminology).map_err(Failure::from)?;
    let report: Report =
        artefact::check(args.kind, &text, &templates, &groups.terminology, &port).await;
    print!("ferrotask: {name}: {report}");
    Ok(if report.loads() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The current settings of the store the configuration names, read as the
/// application role.
async fn stored_settings(loaded: &Loaded<Config>) -> Result<settings::schema::Groups, Failure> {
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
    ferrohealth_server::run::config_check(loaded)?;
    println!(
        "ferrotask: the configuration is accepted ({} profile)",
        match settings.profile {
            config::Profile::Production => "production",
            config::Profile::Development => "development",
        }
    );
    Ok(ExitCode::SUCCESS)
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
    let installed = telemetry(&settings.telemetry).map_err(Failure::refused_configuration)?;
    let code = match serve::serve(
        settings,
        Arc::new(key),
        sink,
        Arc::clone(installed.telemetry()),
    )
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

/// Runs `journal resolve-fork` as the signer role and reports every row
/// the fork record superseded.
#[expect(
    clippy::print_stdout,
    reason = "the job reports what it superseded on standard output"
)]
async fn resolve_fork(settings: Settings) -> Result<ExitCode, Failure> {
    use ferrotask_store::journal::SigningRole;
    let (key, sink) = journal_parts(settings.keys.journal, settings.journal.sink)?;
    let key = key.into_role(SigningRole::Signer);
    let store = ferrotask_store::store::Store::connect(&settings.store.application, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let policy = ferrotask_store::settings::current(store.pool())
        .await
        .map_err(|error| Failure::from(error).with_context("the settings do not read"))
        .and_then(|rows| {
            settings::snapshot::from_rows(&rows)
                .map_err(|error| Failure::from(error).with_context("the settings do not read"))
        })
        .map(|snapshot| journal::policy(snapshot.groups()));
    let resolved = match policy {
        Ok(policy) => {
            ferrotask_store::journal::fork::resolve_fork(store.pool(), &sink, &key, policy)
                .await
                .map_err(|error| Failure::from(error).with_context("the fork is not resolved"))
        }
        Err(failure) => Err(failure),
    };
    store.close().await;
    let resolved = resolved?;
    println!(
        "ferrotask: the fork at entry {} is resolved by fork record {}",
        resolved.fork_seq, resolved.fork_record
    );
    for row in &resolved.superseded {
        println!(
            "ferrotask: superseded entry {} ({} {}); make it again if it is still wanted",
            row.seq, row.role, row.kind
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

/// Runs `anchor sign` as the signer role (`store.signer_url`): anchors, one
/// head checkpoint and the publication of every unpublished checkpoint.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn anchor_sign(settings: Settings) -> Result<ExitCode, Failure> {
    let key = required(settings.keys.anchor, "keys.anchor_file")?;
    let sink = required(settings.journal.sink, "journal.sink")?;
    let options = required(settings.store.signer, "store.signer_url")?;
    let store = ferrotask_store::store::Store::connect(&options, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let run = ferrotask_store::anchor::run(store.pool(), key.as_ref(), &sink).await;
    store.close().await;
    let run = run.map_err(|error| Failure::from(error).with_context("the signer run failed"))?;
    println!(
        "ferrotask: {} anchors written, head checkpoint {} written, {} checkpoints published",
        run.anchors.len(),
        run.checkpoint
            .map_or_else(|| "not".to_owned(), |id| id.to_string()),
        run.published.len()
    );
    Ok(ExitCode::SUCCESS)
}

/// Runs `verify` and prints each finding; exits 1 when anything does not
/// verify.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn verify(settings: Settings) -> Result<ExitCode, Failure> {
    let sink = required(settings.journal.sink, "journal.sink")?;
    if settings.keys.anchor_certificates.is_empty() {
        return Err(Failure::refused_configuration(Error::Missing {
            key: "keys.anchor_certificate_files".to_owned(),
        }));
    }
    let options = required(settings.store.signer, "store.signer_url")?;
    let store = ferrotask_store::store::Store::connect(&options, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let report =
        ferrotask_store::verify::verify(store.pool(), &sink, &settings.keys.anchor_certificates)
            .await;
    store.close().await;
    let report =
        report.map_err(|error| Failure::from(error).with_context("the verify step failed"))?;
    for finding in &report.findings {
        println!("ferrotask: does not verify: {finding:?}");
    }
    println!(
        "ferrotask: {} anchors, {} chains, {} checkpoints and {} published heads checked",
        report.anchors, report.chains, report.checkpoints, report.published
    );
    Ok(if report.verified() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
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
