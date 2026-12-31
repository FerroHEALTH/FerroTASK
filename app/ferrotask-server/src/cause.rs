// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The cause of an unattended score, and the commit key it gives
//! (`docs/architecture.md` section 9.4).
//!
//! A score comes from a module, the committed versions its evaluation
//! rests on and the value they gave. [`Cause::key`] digests these, so the
//! same cause gives the same key on every replica, on every reading of the
//! change feed and after a restore, and the key's one commit point is
//! written once. The digest is keyed with the subject's own data key: a
//! score has few values, so a plain digest would let a reader of the key
//! find the value by trying each. The module's own scores are no part of
//! the cause, or a module that reads the entries it writes would find a new
//! cause in every score. No specification governs this: our own design.

use std::collections::BTreeSet;

use ferrotask_cdr::commit::compose::artefact_reference;
use ferrotask_cdr::commit::key::{CommitKey, KeyError};
use ferrotask_cds::evaluate::retrieve::Basis;
use ferrotask_engine::cdr::{CdrPort, EhrId, VersionAt};
use ferrotask_engine::retrieve::versions::{self, Stamp};
use ferrotask_store::seal::SubjectKey;
use jiff::Timestamp;

use crate::score::POINT;

/// The name the digest of a cause is keyed under.
const DIGEST: &str = "commit_point.commit_key";

/// Why the cause of a score was not found.
#[derive(Debug, thiserror::Error)]
pub enum CauseError<E: std::error::Error + 'static> {
    /// The CDR did not answer the read of the version below a deletion.
    #[error("the CDR did not answer the read of a deleted composition")]
    Cdr(#[source] E),
    /// A composition does not serialise to its canonical JSON.
    #[error("a composition does not serialise to its canonical JSON")]
    Unread(#[source] serde_json::Error),
}

/// Why a cause gives no key.
#[derive(Debug, thiserror::Error)]
pub enum CauseKeyError {
    /// The cause does not encode.
    #[error("the cause of a score does not encode")]
    Encode(#[from] serde_json::Error),
    /// The output's name is no field of a key.
    #[error(transparent)]
    Key(#[from] KeyError),
}

/// The committed versions a module's scores rest on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cause {
    versions: BTreeSet<String>,
    undated: bool,
    newest: Option<Timestamp>,
}

impl Cause {
    /// Finds in `basis` what the scores of the module `id`, of the content
    /// hash `hash`, rest on: every version but those of the module's own
    /// scores.
    ///
    /// A deletion says nothing of what it deleted, so the version below it
    /// is read through `cdr` from `ehr`.
    ///
    /// # Errors
    ///
    /// Returns [`CauseError`] when that version is not read.
    pub async fn of<C: CdrPort + Sync>(
        basis: &Basis,
        (id, hash): (&str, &[u8; 32]),
        ehr: &EhrId,
        cdr: &C,
    ) -> Result<Self, CauseError<C::Error>> {
        let module = artefact_reference(id, hash);
        let own = |stamps: &BTreeSet<Stamp>| {
            stamps.iter().any(|stamp| {
                stamp.module == module
                    && CommitKey::parse(&stamp.key).is_ok_and(|key| key.point() == POINT)
            })
        };
        let mut cause = Self::default();
        for version in &basis.versions {
            if !own(&version.stamps) {
                cause.add(version.uid.as_str(), version.committed);
            }
        }
        for deletion in &basis.deleted {
            let below = match &deletion.preceding {
                Some(uid) => cdr
                    .version(ehr, &VersionAt::Uid(uid.clone()))
                    .await
                    .map_err(CauseError::Cdr)?,
                None => None,
            };
            let stamps = match below {
                Some(below) => {
                    let composition = versions::json(&below.content).map_err(CauseError::Unread)?;
                    versions::entries(composition)
                        .iter()
                        .filter_map(versions::stamp)
                        .collect()
                }
                None => BTreeSet::new(),
            };
            if !own(&stamps) {
                cause.add(deletion.uid.as_str(), deletion.committed);
            }
        }
        Ok(cause)
    }

    fn add(&mut self, uid: &str, committed: Option<Timestamp>) {
        self.versions.insert(uid.to_owned());
        self.undated |= committed.is_none();
        self.newest = self.newest.max(committed);
    }

    /// Returns when the newest version was committed; `None` when there is
    /// no version, or one whose time the CDR does not say.
    #[must_use]
    pub fn newest(&self) -> Option<Timestamp> {
        self.newest.filter(|_| !self.undated)
    }

    /// Returns the commit key of the value `written` that this cause gave
    /// the output `output` of the module of the content hash `module`,
    /// digested under the key of `subject`.
    ///
    /// # Errors
    ///
    /// Returns [`CauseKeyError`] when the cause does not encode or the
    /// output's name is no field of a key.
    pub fn key(
        &self,
        subject: &SubjectKey,
        module: &[u8; 32],
        output: &str,
        written: &str,
    ) -> Result<CommitKey, CauseKeyError> {
        let cause = serde_json::to_vec(&(module, output, &self.versions, written))?;
        Ok(CommitKey::of_cause(
            &subject.index(DIGEST, &cause),
            output,
            POINT,
        )?)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ferrotask_cds::evaluate::retrieve::{Basis, BasisVersion};
    use ferrotask_engine::cdr::{EhrId, VersionUid};
    use ferrotask_store::seal::{Kek, SubjectKey};
    use ferrotask_testkit::cdr::FixtureCdr;

    use super::{Cause, CommitKey};

    const MODULE: [u8; 32] = [7; 32];

    fn version(object: &str, committed: Option<&str>) -> BasisVersion {
        BasisVersion {
            uid: VersionUid::new(format!("{object}::cdr::1")),
            committed: committed.map(|at| at.parse().unwrap()),
            stamps: BTreeSet::new(),
        }
    }

    async fn cause(versions: Vec<BasisVersion>) -> Cause {
        let basis = Basis {
            versions,
            deleted: Vec::new(),
        };
        Cause::of(
            &basis,
            ("risk", &MODULE),
            &EhrId::new("ehr"),
            &FixtureCdr::default(),
        )
        .await
        .unwrap()
    }

    fn kek(id: &str, byte: u8) -> Kek {
        Kek::new(id, &[byte; 32]).unwrap()
    }

    fn key(cause: &Cause, subject: &SubjectKey, written: &str) -> CommitKey {
        cause.key(subject, &MODULE, "risk", written).unwrap()
    }

    #[tokio::test]
    async fn the_order_of_the_versions_changes_no_key_and_each_part_of_a_cause_does() {
        let subject = kek("a", 1).generate_key().unwrap();
        let (a, b) = (version("a", None), version("b", None));
        let one = cause(vec![a.clone(), b.clone()]).await;
        let made = key(&one, &subject, "3");
        assert_eq!(made, key(&cause(vec![b, a.clone()]).await, &subject, "3"));
        assert_eq!(None, made.execution(), "it names no execution");
        assert_ne!(made, key(&one, &subject, "4"), "another value");
        assert_ne!(made, key(&cause(vec![a]).await, &subject, "3"));
        let module = one.key(&subject, &[8; 32], "risk", "3").unwrap();
        assert_ne!(made, module, "another module");
        let other = kek("a", 1).generate_key().unwrap();
        assert_ne!(made, key(&one, &other, "3"), "another subject");
    }

    #[tokio::test]
    async fn a_subject_key_wrapped_again_gives_the_same_key() {
        let (old, new) = (kek("a", 1), kek("b", 2));
        let subject = old.generate_key().unwrap();
        let again = new
            .unwrap_key(
                subject.key_id(),
                ferrotask_store::seal::WRAP_ALGORITHM,
                &new.wrap(&subject).unwrap(),
            )
            .unwrap();
        let cause = cause(vec![version("a", None)]).await;
        assert_eq!(key(&cause, &subject, "3"), key(&cause, &again, "3"));
    }

    #[tokio::test]
    async fn the_newest_time_is_known_only_when_every_time_is() {
        let (early, late) = ("2026-12-01T00:00:00Z", "2026-12-02T00:00:00Z");
        let dated = vec![version("a", Some(late)), version("b", Some(early))];
        let newest = cause(dated.clone()).await.newest();
        assert_eq!(Some(late.parse().unwrap()), newest);
        let undated = [dated, vec![version("c", None)]].concat();
        assert_eq!(None, cause(undated).await.newest());
        assert_eq!(None, cause(Vec::new()).await.newest());
    }
}
