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
//! [`artefact`] checks an artefact file with no CDR, [`cdr`] reads where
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
pub mod cdr;
pub mod change;
pub mod cli;
pub mod commit;
pub mod config;
pub mod contest;
pub mod declaration;
pub mod deploy;
pub mod dispatch;
pub mod done;
pub mod evaluation;
pub mod halt;
pub mod hooks;
pub mod indicator;
pub mod journal;
pub mod limits;
pub mod reconcile;
pub mod recovery;
pub mod reevaluate;
pub mod retention;
pub mod scheduler;
pub mod score;
pub mod serve;
pub mod settings;
pub mod smart;
pub mod subscription;
pub mod task;
pub mod terminology;
pub mod usage_report;
pub mod user_mapping;
pub mod watch;
pub mod worklist;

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
    AnchorCommand, ArtefactCommand, CheckArgs, Cli, Command, ErasureCommand, JournalCommand,
    KeysCommand, RetentionCommand,
};
use crate::config::error::Error;
use crate::config::{Config, Settings};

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
            KeysCommand::JournalCertificates => return journal_certificates(),
            KeysCommand::AnchorKey => return make_key("FerroTASK anchor key"),
            KeysCommand::RotateLookup { .. } => {}
        }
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
        } => anchor_sign(settings).await,
        Command::RestoreAnchor(args) => Box::pin(restore_anchor(settings, &args)).await,
        Command::Verify => verify(settings).await,
        Command::RestoreReport => restore_report(settings).await,
        Command::Erasure { command } => Box::pin(erasure(settings, command)).await,
        Command::Keys {
            command: KeysCommand::RotateLookup { to },
        } => rotate_lookup(settings, &to).await,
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

/// Runs the privacy role's erasure job `command`.
async fn erasure(settings: Settings, command: ErasureCommand) -> Result<ExitCode, Failure> {
    match command {
        ErasureCommand::Run { ehr, pending } => {
            Box::pin(erasure_run(settings, ehr.as_deref(), pending)).await
        }
        ErasureCommand::Reconcile => Box::pin(reconcile::erasure_reconcile(settings)).await,
        ErasureCommand::Replay => Box::pin(erasure_replay(settings)).await,
        ErasureCommand::Confirm {
            candidate,
            cdr_reference,
            by,
        } => {
            Box::pin(reconcile::erasure_decide(
                settings,
                candidate,
                &by,
                ferrotask_store::privacy::Decision::Confirmed {
                    cdr_reference: &cdr_reference,
                },
            ))
            .await
        }
        ErasureCommand::Dismiss {
            candidate,
            reason,
            by,
        } => {
            Box::pin(reconcile::erasure_decide(
                settings,
                candidate,
                &by,
                ferrotask_store::privacy::Decision::Dismissed { reason: &reason },
            ))
            .await
        }
    }
}

/// Runs `erasure replay` as the privacy role and reports what it did; each
/// erasure entry whose subject key the restored store lacks is named.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn erasure_replay(settings: Settings) -> Result<ExitCode, Failure> {
    use ferrotask_store::privacy::Journal;
    let Settings {
        store: stores,
        keys,
        journal: journal_settings,
        ..
    } = settings;
    let (key, sink) = journal_parts(keys.journal, journal_settings.sink)?;
    let (store, lane) = privacy_lane(stores.privacy.as_ref(), key, sink).await?;
    let ran = async {
        let policy = passed(&store, &lane, "replay").await?;
        let journal = Journal {
            signer: lane.signer(),
            view: lane.view(),
        };
        let replayed = ferrotask_store::erasure_replay::erasure_replay(store.pool(), journal)
            .await
            .map_err(|error| Failure::from(error).with_context("the erasure replay failed"))?;
        lane.pass(policy).await.map_err(|error| {
            Failure::from(error).with_context(
                "the erasure replay is complete but its journal entry is not yet published; the next publisher run appends it",
            )
        })?;
        Ok::<_, Failure>(replayed)
    }
    .await;
    store.close().await;
    let replayed = ran?;
    println!(
        "ferrotask: erasure replay complete at entry {}: {} erasures queued again, {} dismissals applied, {} subjects erased",
        replayed.completion,
        replayed.requeued,
        replayed.dismissed,
        replayed.erased.len()
    );
    for (seq, key_id) in &replayed.missing {
        println!(
            "ferrotask: erasure entry {seq} names subject key {key_id}, which the restored store does not hold; make the request again by EHR id"
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Runs `restore-report` as the application role and prints the restore
/// report of the safe mode in effect; it exits 1 outside safe mode.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn restore_report(settings: Settings) -> Result<ExitCode, Failure> {
    let store = ferrotask_store::store::Store::connect(&settings.store.application, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let report = ferrotask_store::recovery::report(store.pool()).await;
    store.close().await;
    let report =
        report.map_err(|error| Failure::from(error).with_context("the report does not read"))?;
    let Some(report) = report else {
        println!("ferrotask: the store is not in safe mode; there is no restore to report");
        return Ok(ExitCode::FAILURE);
    };
    for line in recovery::lines(&report) {
        println!("{line}");
    }
    Ok(ExitCode::SUCCESS)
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
    let mut keyring = Keyring::default();
    for trust in &args.trust {
        let key = TrustedKey::from_jwk(&read(&trust.file)?).map_err(|error| {
            Failure::from(error).with_context(format!("{} is no trusted key", trust.file.display()))
        })?;
        keyring = keyring.with_key(trust.namespace.clone(), key);
    }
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

/// Writes the certificate of every journal key on standard input to
/// standard output, ASCII-armored.
#[expect(
    clippy::print_stdout,
    reason = "the job writes the certificates to standard output"
)]
fn journal_certificates() -> Result<ExitCode, Failure> {
    use ferrohealth_openpgp_pq::certificate::encode_all;
    use ferrohealth_openpgp_pq::encoding::Encoding;
    use std::io::Read as _;
    let mut armored = zeroize::Zeroizing::new(Vec::new());
    std::io::stdin()
        .read_to_end(&mut armored)
        .map_err(|error| Failure::from(error).with_context("standard input does not read"))?;
    let mut certificates = Vec::new();
    for block in config::keys::armored_blocks(&armored) {
        let keys = ferrohealth_openpgp_pq::key::Key::read_all(block).map_err(|error| {
            Failure::from(error)
                .with_context("standard input holds no ML-DSA-65+Ed25519 journal keys")
        })?;
        certificates.extend(keys.iter().map(|key| key.certificate().clone()));
    }
    let written = encode_all(&certificates, Encoding::Armored).map_err(|error| {
        Failure::from(error).with_context("the certificates could not be written")
    })?;
    print!("{}", String::from_utf8_lossy(&written));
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
    if settings.credentials.service_cdr.is_some() {
        println!("{}", change::REQUIREMENTS);
    }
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
    let keyring = settings.keys.journal_certificates.take().ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("keys.journal_certificates_file"),
        })
    })?;
    let installed = telemetry(&settings.telemetry).map_err(Failure::refused_configuration)?;
    let code = match Box::pin(serve::serve(
        settings,
        Arc::new(key),
        keyring,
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

/// The privacy store and the journal lane its privacy role signs through.
async fn privacy_lane(
    options: Option<&ferrotask_store::transport::StoreOptions>,
    key: config::keys::JournalKey,
    sink: ferrotask_store::sink::Sink,
) -> Result<(ferrotask_store::store::Store, Arc<journal::Lane>), Failure> {
    let store = connect(options, "store.privacy_url").await?;
    let lane = journal::Lane::new(
        store.clone(),
        sink,
        Arc::new(key.into_role(ferrotask_store::journal::SigningRole::Privacy)),
    );
    Ok((store, lane))
}

/// Publishes what `lane` owes before the privacy `job` writes, and returns
/// the store's segment policy.
async fn passed(
    store: &ferrotask_store::store::Store,
    lane: &journal::Lane,
    job: &str,
) -> Result<ferrotask_store::journal::publish::SegmentPolicy, Failure> {
    let policy = store_policy(store).await?;
    lane.pass(policy).await.map_err(|error| {
        Failure::from(error)
            .with_context(format!("the journal sink or the store refuses the {job}"))
    })?;
    Ok(policy)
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
    let policy = store_policy(&store).await;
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

/// Runs `restore-anchor` as the signer role, or with `--lost-instances` its
/// lost-instance record, and reports what it signed.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn restore_anchor(
    settings: Settings,
    args: &cli::RestoreAnchorArgs,
) -> Result<ExitCode, Failure> {
    use ferrotask_store::journal::SigningRole;
    let anchor_key = required(settings.keys.anchor, "keys.anchor_file")?;
    let (key, sink) = journal_parts(settings.keys.journal, settings.journal.sink)?;
    let key = key.into_role(SigningRole::Signer);
    let options = required(settings.store.signer, "store.signer_url")?;
    let store = ferrotask_store::store::Store::connect(&options, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let report = match store_policy(&store).await {
        Ok(policy) if args.lost_instances => ferrotask_store::restore::lost_instances(
            store.pool(),
            &sink,
            anchor_key.as_ref(),
            &key,
            policy,
        )
        .await
        .map(|record| {
            format!(
                "ferrotask: lost-instance record {} signed with {} lost instances",
                record.epoch_id,
                record.lost_instances.len()
            )
        }),
        Ok(policy) => ferrotask_store::restore::restore_anchor(
            store.pool(),
            &sink,
            anchor_key.as_ref(),
            &key,
            policy,
        )
        .await
        .map(|restored| {
            format!(
                "ferrotask: restore epoch {} signed for the restore point {}, lost window to {}, \
                 {} published heads superseded{}",
                restored.epoch_id,
                restored.restore_point,
                restored.window_end,
                restored.superseded,
                if restored.entered_safe_mode {
                    "; the store is in safe mode"
                } else {
                    ""
                }
            )
        }),
        Err(failure) => {
            store.close().await;
            return Err(failure);
        }
    };
    store.close().await;
    let report = report
        .map_err(|error| Failure::from(error).with_context("the restore epoch is not written"))?;
    println!("{report}");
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
        "ferrotask: {} anchors, {} chains, {} checkpoints, {} restore records and {} published \
         heads checked, {} of them superseded by a restore epoch",
        report.anchors,
        report.chains,
        report.checkpoints,
        report.epochs,
        report.published,
        report.superseded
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

/// Runs `erasure run --ehr` or `--pending` and reports each outcome; a run
/// that finds no subject key exits 1, never as a success.
///
/// The job reads the sink first and refuses while it cannot be read, so the
/// privacy-role request is checked against it; it commits the request under
/// the privacy journal key and publishes before it exits.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn erasure_run(
    settings: Settings,
    ehr: Option<&str>,
    pending: bool,
) -> Result<ExitCode, Failure> {
    use ferrotask_store::erasure::{self, Erasure};
    use ferrotask_store::privacy::Journal;
    let Settings {
        store: stores,
        keys,
        journal: journal_settings,
        audit,
        ..
    } = settings;
    let (key, sink) = journal_parts(keys.journal, journal_settings.sink)?;
    let job = audit::job(audit.as_deref())?;
    let place = audit::step::reserve(job.log()).await.map_err(|error| {
        Failure::from(error).with_context("the erasure's access record has no place")
    })?;
    let (store, lane) = privacy_lane(stores.privacy.as_ref(), key, sink).await?;
    let ran = async {
        let policy = passed(&store, &lane, "erasure").await?;
        let journal = Journal {
            signer: lane.signer(),
            view: lane.view(),
        };
        let outcomes = match (ehr, pending) {
            (Some(ehr), false) => erasure::erase_ehr(store.pool(), ehr, &keys.lookup, journal)
                .await
                .map(|outcome| vec![outcome]),
            _ => erasure::erase_pending(store.pool())
                .await
                .map(|outcomes| outcomes.into_iter().map(|(_, outcome)| outcome).collect()),
        }
        .map_err(|error| Failure::from(error).with_context("the erasure failed"))?;
        lane.pass(policy).await.map_err(|error| {
            Failure::from(error).with_context(
                "the erasure is committed but its journal entry is not yet published; the next publisher run appends it",
            )
        })?;
        Ok::<_, Failure>(outcomes)
    }
    .await;
    store.close().await;
    erasure_records(job.log(), place, ran.as_ref().map(Vec::as_slice)).await;
    audit::finish_job(job, audit.as_deref()).await;
    let outcomes = ran?;
    let mut found = true;
    for outcome in &outcomes {
        match outcome {
            Erasure::Erased {
                key_id,
                abandoned,
                executions,
            } => {
                tracing::info!(%key_id, abandoned = abandoned.len(), executions = executions.len(), "subject erased");
                println!(
                    "ferrotask: subject key {key_id} destroyed, {} executions abandoned, the operational rows of {} executions deleted",
                    abandoned.len(),
                    executions.len()
                );
            }
            Erasure::NoSubjectKey => {
                tracing::warn!("erasure found no subject key");
                println!("ferrotask: no_subject_key");
                found = false;
            }
        }
    }
    if outcomes.is_empty() {
        println!("ferrotask: the erasure queue is empty");
    }
    Ok(if found || pending {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The accessor an erasure run is recorded under: the privacy role's
/// process, since `erasure run` names no person; the person who confirmed
/// each erasure is named in the confirmation's own record.
const ERASURE_ACCESSOR: &str = "ferrotask:privacy";

/// Records each subject key `ran` destroyed, the first in `place`, and a
/// failed run once, naming no key.
async fn erasure_records(
    log: &audit::AccessLog,
    place: audit::Place,
    ran: Result<&[ferrotask_store::erasure::Erasure], &Failure>,
) {
    use ehds_logging::record::Outcome;
    use ferrotask_store::erasure::Erasure;
    let Ok(outcomes) = ran else {
        let access = audit::step::access(
            audit::step::Step::EraseFailed,
            audit::system(ERASURE_ACCESSOR),
            Outcome::SeriousFailure,
        );
        audit::step::settle(place, access).await;
        return;
    };
    let keys: Vec<String> = outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Erasure::Erased { key_id, .. } => Some(key_id.to_string()),
            Erasure::NoSubjectKey => None,
        })
        .collect();
    let mut place = Some(place);
    for key in &keys {
        let access = audit::step::access(
            audit::step::Step::Erase(key),
            audit::system(ERASURE_ACCESSOR),
            Outcome::Success,
        );
        match place.take() {
            Some(reserved) => audit::step::settle(reserved, access).await,
            None => {
                if let Err(error) = log.store(access).await {
                    tracing::error!(error = %error, "the access record of an erasure could not be stored");
                }
            }
        }
    }
}

/// Runs `keys rotate-lookup --to`.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn rotate_lookup(settings: Settings, to: &str) -> Result<ExitCode, Failure> {
    let kek = settings.keys.kek.as_ref().ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("keys.kek"),
        })
    })?;
    let store = connect(Some(&settings.store.application), "store.url").await?;
    let rewritten =
        ferrotask_store::subject::rotate_lookup(store.pool(), &settings.keys.lookup, to, kek).await;
    store.close().await;
    let rewritten = rewritten
        .map_err(|error| Failure::from(error).with_context("the lookup-key rotation failed"))?;
    println!("ferrotask: {rewritten} subject keys re-indexed under lookup key {to}");
    Ok(ExitCode::SUCCESS)
}
