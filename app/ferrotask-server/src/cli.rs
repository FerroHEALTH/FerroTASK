// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The command line of the `ferrotask` binary.
//!
//! It carries the family's `serve`, `config check` and `healthcheck`;
//! `migrate`, which applies the store's migrations under the schema owner's
//! credential and seeds the runtime settings; `retention run`, which purges
//! the history past its retention under the retention role's credential;
//! `journal resolve-fork`, the signer's resolution of a journal fork;
//! `restore-anchor`, the signer's restore epoch after every restore;
//! `restore-report`, the report read before safe mode is lifted;
//! `erasure run`, the privacy role's erasure, `erasure replay` after a
//! restore, and `erasure reconcile`,
//! `erasure confirm` and `erasure dismiss`, its reconciliation against the
//! CDR's existence check; `keys rotate-lookup`;
//! `anchor sign`, the signer role's scheduled job; `verify`, which checks
//! the history chains, their anchors and the published heads;
//! `keys journal-key` and `keys anchor-key`, which make a key, and `keys
//! journal-certificates`, which writes the certificates of journal keys; and
//! `artefact check`, which reads, validates and compiles artefact files
//! with no CDR; and `artefact sign`, the signer's publication of a
//! release candidate.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use ferrohealth_server::cli::{Common, ConfigArgs};

/// The `ferrotask` command line.
#[derive(Debug, Parser)]
#[command(name = "ferrotask", version, about = "The FerroTASK server")]
pub struct Cli {
    /// `--config` and `--set`, which every subcommand takes.
    #[command(flatten)]
    pub config: ConfigArgs,
    /// The job to run.
    #[command(subcommand)]
    pub command: Command,
}

/// The jobs of the binary.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// `serve`, `config check` and `healthcheck`.
    #[command(flatten)]
    Common(Common),
    /// Applies the store's pending migrations under the schema owner's
    /// credential (`store.owner_url_file`), then seeds and migrates the
    /// runtime settings under the journal key (`keys.journal_file`).
    Migrate,
    /// The signer role's jobs.
    Anchor {
        /// The job to run.
        #[command(subcommand)]
        command: AnchorCommand,
    },
    /// Writes and publishes the signed restore epoch after a restore, as the
    /// signer role (`store.signer_url`) under the anchor key
    /// (`keys.anchor_file`) and the signer journal key (`keys.journal_file`);
    /// run before the server serves, it enters safe mode.
    RestoreAnchor(RestoreAnchorArgs),
    /// Prints the restore report of the safe mode in effect, as the
    /// application role (`store.url_file`): the epoch, the replay and its
    /// refusals, the lost window, the erasure replay, the held commit
    /// points, the lost executions and the superseded entries. The
    /// approver or administrator reads it before the lift.
    RestoreReport,
    /// Checks the history chains against their signed anchors, the head
    /// checkpoints against their leaves and the heads the sink holds
    /// against the store, under the anchor certificates
    /// (`keys.anchor_file`, `keys.anchor_certificate_files`), and the sink's
    /// journal chain from the anchor of its oldest remaining segment under
    /// the journal certificates (`keys.journal_certificates_file`); exits 1 when
    /// anything does not verify.
    Verify,
    /// The control-plane journal in the out-of-store sink.
    Journal {
        /// The journal job.
        #[command(subcommand)]
        command: JournalCommand,
    },
    /// The privacy role's erasures by crypto-shredding.
    Erasure {
        /// The job to run.
        #[command(subcommand)]
        command: ErasureCommand,
    },
    /// The retention role's job.
    Retention {
        /// The job to run.
        #[command(subcommand)]
        command: RetentionCommand,
    },
    /// Key material the bootstrap file names.
    Keys {
        /// The key to make.
        #[command(subcommand)]
        command: KeysCommand,
    },
    /// Artefacts, checked or signed offline.
    Artefact {
        /// What to do with the artefact.
        #[command(subcommand)]
        command: ArtefactCommand,
    },
}

/// The jobs of `ferrotask artefact`.
#[derive(Debug, Subcommand)]
pub enum ArtefactCommand {
    /// Checks artefact files with no CDR and prints the report, exiting 1
    /// when a file is refused.
    Check(CheckArgs),
    /// Signs a `release_candidate` work plan, task definition or decision
    /// module as its `published` version and writes it to standard output;
    /// run by the signer on their own machine, with no configuration.
    Sign(SignArgs),
}

/// The format of the signature `artefact sign` makes (CDS 3.0.0 draft
/// master12, "Digests and signatures").
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SignatureFormat {
    /// An `OpenPGP` v6 detached signature by an RFC 9980
    /// ML-DSA-65+Ed25519 key, ASCII-armored as `ferrotask keys anchor-key`
    /// writes one.
    Openpgp,
    /// A JWS with a detached, unencoded payload by an ML-DSA private key in
    /// PKCS#8 PEM (RFC 9881).
    Jws,
}

/// The arguments of `ferrotask artefact sign`.
#[derive(Debug, Args)]
pub struct SignArgs {
    /// The signature format, which the key file holds the key of.
    #[arg(long, value_enum)]
    pub format: SignatureFormat,
    /// The signer's private key file.
    #[arg(long, value_name = "FILE")]
    pub key: PathBuf,
    /// The file holding the password of a locked `OpenPGP` key.
    #[arg(long, value_name = "FILE", conflicts_with = "key_id")]
    pub password_file: Option<PathBuf>,
    /// The JWS `kid` of the key, as the trusted JSON Web Key names it;
    /// required with `--format jws`.
    #[arg(long, required_if_eq("format", "jws"))]
    pub key_id: Option<String>,
    /// The namespace the signer publishes under, which a trusted key is
    /// listed for.
    #[arg(long, value_name = "NAMESPACE")]
    pub signer: String,
    /// The identity of the person who approves the content; no author the
    /// artefact's `description` names.
    #[arg(long, value_name = "NAME")]
    pub approver: String,
    /// The SHA-256 digest of the release candidate's canonical form in
    /// lower-case hexadecimal, as the console shows it.
    #[arg(long, value_name = "HEX")]
    pub digest: String,
    /// An OPT 1.4 file the artefact's bindings resolve against, keyed by
    /// the `template_id` it states; given once per template.
    #[arg(long = "template", value_name = "FILE")]
    pub templates: Vec<PathBuf>,
    /// A key to trust for a published artefact the input depends on, as
    /// `NAMESPACE=FILE`, as `artefact check --trust` reads it.
    #[arg(long = "trust", value_name = "NAMESPACE=FILE")]
    pub trust: Vec<Trust>,
    /// An artefact file the input depends on, loaded before it in the
    /// order given; given once per file.
    #[arg(long = "depends", value_name = "FILE")]
    pub depends: Vec<PathBuf>,
    /// The release candidate file.
    pub artefact: PathBuf,
}

/// The arguments of `ferrotask artefact check`.
#[derive(Debug, Args)]
pub struct CheckArgs {
    /// A settings document to check against instead of the settings in the
    /// store the configuration names.
    #[arg(long, value_name = "FILE")]
    pub settings: Option<PathBuf>,
    /// An OPT 1.4 file the artefact's bindings resolve against, keyed by
    /// the `template_id` it states; given once per template.
    #[arg(long = "template", value_name = "FILE")]
    pub templates: Vec<PathBuf>,
    /// A signing key to trust for the artefacts a namespace publishes, as
    /// `NAMESPACE=FILE`, the file an ML-DSA public key in a JSON Web Key of
    /// key type `AKP` or an ML-DSA-65+Ed25519 `OpenPGP` certificate; given
    /// once per key.
    #[arg(long = "trust", value_name = "NAMESPACE=FILE")]
    pub trust: Vec<Trust>,
    /// The artefact files, loaded in this order, so a file may depend on
    /// one before it.
    #[arg(required = true)]
    pub artefacts: Vec<PathBuf>,
}

/// A key `artefact check` trusts: the signer namespace and the key file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trust {
    /// The namespace the key signs for, as a signature's `signer` names it.
    pub namespace: String,
    /// The JSON Web Key file.
    pub file: PathBuf,
}

impl std::str::FromStr for Trust {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.split_once('=') {
            Some((namespace, file)) if !namespace.is_empty() && !file.is_empty() => Ok(Self {
                namespace: namespace.to_owned(),
                file: PathBuf::from(file),
            }),
            _ => Err("expected NAMESPACE=FILE"),
        }
    }
}

/// The jobs of `ferrotask journal`.
#[derive(Debug, Subcommand)]
pub enum JournalCommand {
    /// Resolves a journal fork after a human review, as the signer role:
    /// `store.url_file` names the signer's credential and `keys.journal_file`
    /// the signer journal key. The sink is authoritative.
    ResolveFork,
    /// Says what the journal sink cannot say: from when it lacks this store's
    /// entries, when it is empty or an older copy, and which of its entries do
    /// not verify. Runs as the signer role. With `--apply` the named person
    /// accepts that: a patient erased between that time and now can be read
    /// again, and stays readable until you find the request in your own
    /// register and run it again. A request that is not in your register is
    /// not found, and FerroTASK does not check that you ran them before the
    /// lift. The name and the reason are kept in the journal.
    AcceptGap {
        /// Accept it, and begin the journal again where the sink lacks entries.
        #[arg(long)]
        apply: bool,
        /// Who decided, the privacy officer as a rule. `FerroTASK` records what
        /// is typed and does not verify it.
        #[arg(long, value_name = "NAME")]
        by: String,
        /// Why it is accepted.
        #[arg(long, value_name = "TEXT")]
        reason: String,
    },
}

/// The jobs of `ferrotask retention`.
#[derive(Debug, Subcommand)]
pub enum RetentionCommand {
    /// Deletes the history rows past the periods of the `retention` runtime
    /// setting that a signed anchor covers, oldest segment first, under the
    /// retention role's credential (`store.retention_url_file`).
    Run,
}

/// The keys `ferrotask keys` makes.
#[derive(Debug, Subcommand)]
pub enum KeysCommand {
    /// Writes a new RFC 9980 ML-DSA-65+Ed25519 journal key of `--role`,
    /// ASCII-armored, to standard output, for `keys.journal_file`; it reads
    /// no configuration.
    JournalKey {
        /// The role the key signs for, which its user ID names.
        #[arg(long, value_enum)]
        role: Role,
    },
    /// Reads journal keys, ASCII-armored, from standard input and writes
    /// their certificates, ASCII-armored, to standard output, for
    /// `keys.journal_certificates_file`; it reads no configuration.
    JournalCertificates,
    /// Makes a signer's publication key for `artefact sign`: writes the
    /// secret key to `--secret` and its public half, as
    /// `[[keys.artefact_trust]]` reads it, to `--public`, and prints the key
    /// id; neither file may exist, and it reads no configuration.
    PublicationKey(PublicationKeyArgs),
    /// Writes a new RFC 9980 ML-DSA-65+Ed25519 anchor key, ASCII-armored,
    /// to standard output, for `keys.anchor_file`; it reads no
    /// configuration.
    AnchorKey,
    /// Re-indexes every subject key under the lookup key `--to`, which
    /// `keys.lookup` lists, and names it current; run as the application
    /// role (`store.url`) with the key-encryption key (`keys.kek`).
    RotateLookup {
        /// The id of the new current lookup key.
        #[arg(long)]
        to: String,
    },
}

/// The arguments of `ferrotask keys publication-key`.
#[derive(Debug, Args)]
pub struct PublicationKeyArgs {
    /// The signature format the key signs: an ASCII-armored ML-DSA-65+Ed25519
    /// `OpenPGP` key and its certificate, or an ML-DSA-65 key in PKCS#8 PEM
    /// and its `AKP` JSON Web Key, whose `kid` is its RFC 7638 thumbprint.
    #[arg(long, value_enum)]
    pub format: SignatureFormat,
    /// The namespace the signer publishes under, which an `OpenPGP` key's
    /// user ID names.
    #[arg(long, value_name = "NAMESPACE")]
    pub signer: String,
    /// The file the secret key is written to, readable by its owner alone.
    #[arg(long, value_name = "FILE")]
    pub secret: PathBuf,
    /// The file the public certificate or JSON Web Key is written to.
    #[arg(long, value_name = "FILE")]
    pub public: PathBuf,
}

/// The signer role's jobs.
#[derive(Debug, Subcommand)]
pub enum AnchorCommand {
    /// Anchors every history segment past its retention, writes a head
    /// checkpoint over every active chain head, and publishes every
    /// unpublished checkpoint to the sink (`journal.sink`), signed with the
    /// anchor key (`keys.anchor_file`). The deployment runs it hourly.
    Sign,
}

/// The privacy role's erasure jobs.
#[derive(Debug, Subcommand)]
pub enum ErasureCommand {
    /// Erases one subject, or drains the erasure queue, as the privacy role
    /// (`store.privacy_url`) under the lookup keys (`keys.lookup`); it holds no
    /// key-encryption key and decrypts nothing.
    Run {
        /// The EHR id to erase, for a controller's GDPR Art 17 request.
        #[arg(long, conflicts_with = "pending", required_unless_present = "pending")]
        ehr: Option<String>,
        /// Drains the queued erasure requests.
        #[arg(long)]
        pending: bool,
    },
    /// After a restore, in safe mode once the journal replay is complete:
    /// re-applies the replay window's erasure requests and decisions,
    /// drains the erasure queue and journals the completion, as the privacy
    /// role (`store.privacy_url`) under the privacy journal key
    /// (`keys.journal_file`).
    Replay,
    /// Reconciles every subject key against the CDR's existence check, as the
    /// privacy role (`store.privacy_url`) with the key-encryption key
    /// (`keys.kek`) under its own CDR client (`credentials.privacy_cdr`), and
    /// lists the undecided candidates.
    Reconcile,
    /// Confirms an erasure candidate, citing the CDR's reference, and queues
    /// its erasure, under the privacy journal key (`keys.journal_file`).
    Confirm {
        /// The candidate's id.
        candidate: i64,
        /// The CDR's reference the confirmation cites, such as the audit
        /// reference of the deletion.
        #[arg(long)]
        cdr_reference: String,
        /// Who decides: the privacy officer's identifier.
        #[arg(long)]
        by: String,
    },
    /// Dismisses an erasure candidate with its reason, under the privacy
    /// journal key (`keys.journal_file`); nothing is erased.
    Dismiss {
        /// The candidate's id.
        candidate: i64,
        /// Why the candidate is dismissed.
        #[arg(long)]
        reason: String,
        /// Who decides: the privacy officer's identifier.
        #[arg(long)]
        by: String,
    },
}

/// The arguments of `ferrotask restore-anchor`.
#[derive(Debug, Args)]
pub struct RestoreAnchorArgs {
    /// Signs the lost-instance record of the current safe mode's epoch
    /// instead, once the recovery has found the lost instances.
    #[arg(long)]
    pub lost_instances: bool,
}

/// A role a journal key signs for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Role {
    /// The application role: `serve` and `migrate`.
    Application,
    /// The privacy role.
    Privacy,
    /// The signer role.
    Signer,
}
