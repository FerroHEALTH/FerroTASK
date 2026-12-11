// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The commit point's re-check of every entry in a composition
//! (`docs/architecture.md` section 10.3).
//!
//! The commit re-reads each entry's RM class from the composition and its
//! action class from the approval, so a template that differs from what the
//! load saw cannot carry an `INSTRUCTION`, an unclassified output or a
//! never-unattended class through an unattended commit. It also refuses a commit
//! under another person's identity and any change to a human-authored entry.

use std::collections::BTreeMap;
use std::fmt;

use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

use crate::automation::class::{A2bAction, Never, RmClass, never_unattended};
use crate::automation::run::Authorised;
use crate::automation::trigger::Trigger;

/// One entry of the composition about to be committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The output it carries, by output id.
    pub output: String,
    /// The RM class read from the composition; `None` for an item that is no
    /// entry class.
    pub rm_class: Option<RmClass>,
}

/// The identity a commit goes to the CDR under.
#[derive(Clone, PartialEq, Eq)]
pub enum Committer {
    /// A person, by their token subject.
    Person(String),
    /// FerroTASK's service identity.
    Service,
    /// An anonymous or shared account.
    Shared,
}

impl fmt::Debug for Committer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Person(_) => f.write_str("Committer::Person"),
            Self::Service => f.write_str("Committer::Service"),
            Self::Shared => f.write_str("Committer::Shared"),
        }
    }
}

/// Why the commit is made.
#[derive(Clone, PartialEq, Eq)]
pub enum Mode {
    /// A person's own action, in one request under their identity.
    Person {
        /// The token subject of the person whose action triggered it.
        triggered_by: String,
    },
    /// An unattended A1 commit of `logistics` outputs.
    Logistics {
        /// What fired it.
        trigger: Trigger,
    },
    /// An unattended A2b commit of `score` outputs.
    Score(Authorised),
}

impl fmt::Debug for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Person { .. } => f.write_str("Mode::Person"),
            Self::Logistics { trigger } => write!(f, "Mode::Logistics({trigger:?})"),
            Self::Score(authorised) => write!(f, "Mode::Score({authorised:?})"),
        }
    }
}

/// What the commit does to the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// A new composition.
    Create,
    /// A new version of an existing composition.
    Amend {
        /// Whether a person authored the version it replaces.
        human_authored: bool,
    },
    /// A deletion.
    Delete {
        /// Whether a person authored the deleted version.
        human_authored: bool,
    },
}

/// One commit, as the commit point sees it.
#[derive(Debug, Clone)]
pub struct Commit<'a> {
    /// Why the commit is made.
    pub mode: Mode,
    /// The identity it goes under.
    pub committer: Committer,
    /// What it does to the record.
    pub change: Change,
    /// Every entry of the composition.
    pub entries: &'a [Entry],
    /// The approved action class of every output, by output id.
    pub approved: &'a BTreeMap<String, ActionClass>,
}

/// Why the commit point refuses a commit.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CommitRefusal {
    /// An entry whose output has no approved class.
    #[error("the entry for output {0} has no approved action class")]
    Unclassified(String),
    /// An entry of a never-unattended class (CDS master03).
    #[error("the entry for output {output} is of the never-unattended class {class}")]
    Denied {
        /// The output.
        output: String,
        /// Its class.
        class: String,
    },
    /// An `INSTRUCTION` or `ACTION` entry.
    #[error("the entry for output {output} is an {rm:?}")]
    OrderOrCare {
        /// The output.
        output: String,
        /// Its RM class.
        rm: RmClass,
    },
    /// An entry whose class and RM class the commit's automation class does
    /// not admit unattended.
    #[error("the entry for output {output} of class {class} is not committed unattended this way")]
    NotPermitted {
        /// The output.
        output: String,
        /// Its class.
        class: String,
    },
    /// A commit under an identity other than the acting party's.
    #[error("the commit goes under an identity other than the acting party's")]
    ForeignIdentity,
    /// A change to a human-authored entry.
    #[error("the commit changes a human-authored entry")]
    HumanEntryChanged,
}

impl CommitRefusal {
    /// Returns the never-list item the refusal enforces, if any.
    #[must_use]
    pub const fn never(&self) -> Option<Never> {
        match self {
            Self::Unclassified(_) | Self::Denied { .. } | Self::OrderOrCare { .. } => {
                Some(Never::UnattendedOrder)
            }
            Self::ForeignIdentity => Some(Never::ForeignIdentity),
            Self::HumanEntryChanged => Some(Never::HumanEntryChanged),
            Self::NotPermitted { .. } => None,
        }
    }
}

/// A commit the policy refuses, with every reason.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the commit point refuses the commit: {} reason(s)", .refusals.len())]
pub struct CommitRefused {
    /// Every reason, in the order checked.
    pub refusals: Vec<CommitRefusal>,
}

/// Re-checks a commit against the policy.
///
/// # Errors
///
/// Returns [`CommitRefused`] with every reason: an identity other than the
/// acting party's, a change to a human-authored entry, and for an unattended
/// commit each entry that is unclassified, never unattended, an `INSTRUCTION` or
/// `ACTION`, or of a class and RM class its automation class does not admit.
pub fn check(commit: &Commit<'_>) -> Result<(), CommitRefused> {
    let mut refusals = Vec::new();
    let identity_holds = match &commit.mode {
        Mode::Person { triggered_by } => {
            matches!(&commit.committer, Committer::Person(subject) if subject == triggered_by)
        }
        Mode::Logistics { .. } | Mode::Score(_) => commit.committer == Committer::Service,
    };
    if !identity_holds {
        refusals.push(CommitRefusal::ForeignIdentity);
    }
    if matches!(
        commit.change,
        Change::Amend {
            human_authored: true
        } | Change::Delete {
            human_authored: true
        }
    ) {
        refusals.push(CommitRefusal::HumanEntryChanged);
    }
    if !matches!(commit.mode, Mode::Person { .. }) {
        for entry in commit.entries {
            unattended(&commit.mode, entry, commit.approved, &mut refusals);
        }
    }
    if refusals.is_empty() {
        Ok(())
    } else {
        Err(CommitRefused { refusals })
    }
}

/// Checks one entry of an unattended commit.
fn unattended(
    mode: &Mode,
    entry: &Entry,
    approved: &BTreeMap<String, ActionClass>,
    refusals: &mut Vec<CommitRefusal>,
) {
    let output = || entry.output.clone();
    let Some(class) = approved.get(&entry.output) else {
        refusals.push(CommitRefusal::Unclassified(output()));
        return;
    };
    if never_unattended(class) {
        refusals.push(CommitRefusal::Denied {
            output: output(),
            class: class.as_str().to_owned(),
        });
    }
    if let Some(rm) = entry.rm_class.filter(|rm| rm.is_order_or_care()) {
        refusals.push(CommitRefusal::OrderOrCare {
            output: output(),
            rm,
        });
    }
    let wanted = match mode {
        Mode::Logistics {
            trigger: Trigger::Workflow,
        } => Some(ActionClass::Logistics),
        Mode::Score(authorised) if authorised.action() == A2bAction::Score => {
            Some(ActionClass::Score)
        }
        Mode::Logistics { .. } | Mode::Score(_) | Mode::Person { .. } => None,
    };
    let permitted = wanted.as_ref() == Some(class)
        && entry
            .rm_class
            .is_some_and(|rm| rm.carries_unattended(class));
    if !permitted && !never_unattended(class) {
        refusals.push(CommitRefusal::NotPermitted {
            output: output(),
            class: class.as_str().to_owned(),
        });
    }
}
