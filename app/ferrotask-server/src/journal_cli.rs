// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal subcommands: the restore report, the journal's certificates,
//! the fork resolution, the anchor's signature, the restore anchor and the
//! chain's verification.

use crate::{cli, config, journal_parts, recovery, required, store_policy};
use std::process::ExitCode;

use ferrohealth_server::run::Failure;

use crate::config::Settings;
use crate::config::error::Error;

/// Runs `restore-report` as the application role and prints the restore
/// report of the safe mode in effect; it exits 1 outside safe mode.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
pub(crate) async fn restore_report(settings: Settings) -> Result<ExitCode, Failure> {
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

/// Writes the certificate of every journal key on standard input to
/// standard output, ASCII-armored.
#[expect(
    clippy::print_stdout,
    reason = "the job writes the certificates to standard output"
)]
pub(crate) fn journal_certificates() -> Result<ExitCode, Failure> {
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

/// Runs `journal resolve-fork` as the signer role and reports every row
/// the fork record superseded.
#[expect(
    clippy::print_stdout,
    reason = "the job reports what it superseded on standard output"
)]
pub(crate) async fn resolve_fork(settings: Settings) -> Result<ExitCode, Failure> {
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

/// Runs `anchor sign` as the signer role (`store.signer_url`): anchors, one
/// head checkpoint and the publication of every unpublished checkpoint.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
pub(crate) async fn anchor_sign(settings: Settings) -> Result<ExitCode, Failure> {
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
pub(crate) async fn restore_anchor(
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
pub(crate) async fn verify(settings: Settings) -> Result<ExitCode, Failure> {
    let sink = required(settings.journal.sink, "journal.sink")?;
    if settings.keys.anchor_certificates.is_empty() {
        return Err(Failure::refused_configuration(Error::Missing {
            key: "keys.anchor_certificate_files".to_owned(),
        }));
    }
    let journal_keys = settings
        .keys
        .journal_certificates
        .as_deref()
        .ok_or_else(|| {
            Failure::refused_configuration(Error::Missing {
                key: "keys.journal_certificates_file".to_owned(),
            })
        })?;
    let options = required(settings.store.signer, "store.signer_url")?;
    let store = ferrotask_store::store::Store::connect(&options, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let report = ferrotask_store::verify::verify(
        store.pool(),
        &sink,
        &settings.keys.anchor_certificates,
        journal_keys,
    )
    .await;
    store.close().await;
    let report =
        report.map_err(|error| Failure::from(error).with_context("the verify step failed"))?;
    for finding in &report.findings {
        println!("ferrotask: does not verify: {finding:?}");
    }
    println!(
        "ferrotask: {} anchors, {} chains, {} checkpoints, {} restore records, {} published \
         heads and {} journal entries checked, {} heads superseded by a restore epoch",
        report.anchors,
        report.chains,
        report.checkpoints,
        report.epochs,
        report.published,
        report.journal,
        report.superseded
    );
    Ok(if report.verified() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Runs `journal accept-gap` as the signer role: says what no journal can
/// say of the store and, to `apply`, accepts it for the name and the reason
/// `by` holds.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
pub(crate) async fn accept_gap(
    settings: Settings,
    apply: bool,
    by: (&str, &str),
) -> Result<ExitCode, Failure> {
    use ferrotask_store::journal::SigningRole;
    use ferrotask_store::journal::gap;
    let certificates = required(
        settings.keys.journal_certificates,
        "keys.journal_certificates_file",
    )?;
    let (key, sink) = journal_parts(settings.keys.journal, settings.journal.sink)?;
    let key = key.into_role(SigningRole::Signer);
    let store = ferrotask_store::store::Store::connect(&settings.store.application, 1)
        .await
        .map_err(|error| Failure::from(error).with_context("the store does not answer"))?;
    let ran = async {
        let found = gap::find_gap(store.pool(), &sink, &certificates)
            .await
            .map_err(|error| Failure::from(error).with_context("no gap is accepted"))?;
        for line in gap_lines(&found) {
            println!("ferrotask: {line}");
        }
        if !apply {
            println!("ferrotask: nothing is changed: run this again with --apply to accept that");
            return Ok(());
        }
        let policy = store_policy(&store).await?;
        let accepted = gap::accept_gap(store.pool(), &sink, &certificates, &key, policy, by)
            .await
            .map_err(|error| Failure::from(error).with_context("the gap is not accepted"))?;
        println!(
            "ferrotask: accepted at entry {} for the name as typed, which nothing verified; the \
             journal begins again with {} entries; restart every server before the lift",
            accepted.entry, accepted.begun_with
        );
        Ok(())
    }
    .await;
    store.close().await;
    ran.map(|()| ExitCode::SUCCESS)
}

/// What the person who accepts `gap` accepts, line by line.
fn gap_lines(gap: &ferrotask_store::journal::gap::Gap) -> Vec<String> {
    use ferrotask_store::journal::replay::Refusal;
    let mut lines = Vec::new();
    if let Some(lost) = gap.lost {
        lines.push(format!(
            "nothing says what was erased from {} until now",
            lost.silent_from.timestamp()
        ));
    }
    for entry in &gap.refused {
        let why = match entry.refusal {
            Refusal::NotInForce => "was refused by a replay and is not in force".to_owned(),
            other => format!("does not verify ({})", other.name()),
        };
        lines.push(format!(
            "entry {} {why} and claims to be: {}",
            entry.seq,
            entry
                .claims
                .map_or("nothing that reads", |kind| kind.name())
        ));
    }
    for entry in &gap.missing {
        lines.push(format!(
            "entry {} is in neither the sink nor this store: a replay refused it ({}); its hash is {}",
            entry.seq,
            entry.reason,
            hex::encode(entry.entry_hash)
        ));
    }
    lines.push(
        "a patient erased in what is named here can be read again, and stays readable until you \
         find the request in your own register and run it again with `ferrotask erasure run \
         --ehr`; run `ferrotask erasure reconcile` for the EHRs the CDR deleted"
            .to_owned(),
    );
    lines
}
