// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Which EHRs the caller's own token reads, asked of the CDR for the EHRs
//! of a worklist page only (`docs/architecture.md` sections 7.7 and 11.3).
//!
//! [`CdrReadable`] asks the CDR under the caller's own token, at most
//! [`PROBES_IN_FLIGHT`] calls at a time, and keeps each answer in
//! [`ReadAnswers`] for [`ANSWER_LIFE`] per token subject and EHR, in memory
//! only, so a restriction the CDR applies reaches the worklist within that
//! time. No specification governs the probe or its cache: our own design.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ferrotask_engine::cdr::{CdrPort, EhrId};
use tokio::task::JoinSet;

/// The probes [`CdrReadable`] keeps in flight (`docs/architecture.md`
/// section 20, Q8).
pub const PROBES_IN_FLIGHT: usize = 8;

/// How long an answer of the CDR is reused for one token subject and EHR.
pub const ANSWER_LIFE: Duration = Duration::from_secs(60);

/// Which EHRs the caller's own token reads.
pub trait Readable: Sync {
    /// A probe that did not answer.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Returns the EHRs of `ehrs` the caller's token reads.
    fn reads(
        &self,
        ehrs: BTreeSet<String>,
    ) -> impl Future<Output = Result<BTreeSet<String>, Self::Error>> + Send;
}

/// The CDR's answers whether a token subject reads an EHR, each kept for
/// [`ANSWER_LIFE`] and never written anywhere.
#[derive(Debug, Default)]
pub struct ReadAnswers {
    answers: Mutex<BTreeMap<(String, String), (Instant, bool)>>,
}

impl ReadAnswers {
    /// The answer for `subject` and `ehr` given less than [`ANSWER_LIFE`]
    /// before `now`.
    fn get(&self, subject: &str, ehr: &str, now: Instant) -> Option<bool> {
        let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers
            .get(&(subject.to_owned(), ehr.to_owned()))
            .filter(|(at, _)| now.duration_since(*at) < ANSWER_LIFE)
            .map(|(_, reads)| *reads)
    }

    /// Keeps `answered` for `subject` as of `now`, dropping every answer
    /// past its life.
    fn put(&self, subject: &str, answered: &BTreeMap<String, bool>, now: Instant) {
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers.retain(|_, (at, _)| now.duration_since(*at) < ANSWER_LIFE);
        for (ehr, reads) in answered {
            answers.insert((subject.to_owned(), ehr.clone()), (now, *reads));
        }
    }
}

/// The probe over the caller's own CDR port, with the answers it reuses.
#[derive(Debug)]
pub struct CdrReadable<'a, C> {
    /// The CDR port acting for the caller.
    pub cdr: &'a C,
    /// The answers kept across requests.
    pub answers: &'a ReadAnswers,
    /// The caller's token subject, which an answer is kept under.
    pub subject: &'a str,
}

/// A probe that did not answer.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProbeError<E: std::error::Error + 'static> {
    /// The CDR did not answer whether the caller reads an EHR.
    #[error("the CDR did not answer whether the caller reads an EHR")]
    Cdr(#[source] E),
    /// A probe task stopped before it answered.
    #[error("a probe stopped before it answered")]
    Stopped(#[source] tokio::task::JoinError),
}

impl<C> Readable for CdrReadable<'_, C>
where
    C: CdrPort + Clone + Send + Sync + 'static,
    C::Error: Send + Sync,
{
    type Error = ProbeError<C::Error>;

    async fn reads(&self, ehrs: BTreeSet<String>) -> Result<BTreeSet<String>, Self::Error> {
        let now = Instant::now();
        let mut read = BTreeSet::new();
        let mut asked = BTreeMap::new();
        let mut running = JoinSet::new();
        for ehr in ehrs {
            match self.answers.get(self.subject, &ehr, now) {
                Some(true) => {
                    read.insert(ehr);
                }
                Some(false) => {}
                None => {
                    if running.len() >= PROBES_IN_FLIGHT
                        && let Some(done) = running.join_next().await
                    {
                        collect(done, &mut asked)?;
                    }
                    let cdr = self.cdr.clone();
                    running.spawn(async move {
                        let answer = cdr.reads_ehr(&EhrId::new(ehr.clone())).await;
                        (ehr, answer)
                    });
                }
            }
        }
        while let Some(done) = running.join_next().await {
            collect(done, &mut asked)?;
        }
        self.answers.put(self.subject, &asked, now);
        read.extend(
            asked
                .into_iter()
                .filter_map(|(ehr, reads)| reads.then_some(ehr)),
        );
        Ok(read)
    }
}

/// Keeps the answer of one probe.
fn collect<E: std::error::Error + 'static>(
    done: Result<(String, Result<bool, E>), tokio::task::JoinError>,
    asked: &mut BTreeMap<String, bool>,
) -> Result<(), ProbeError<E>> {
    let (ehr, answer) = done.map_err(ProbeError::Stopped)?;
    asked.insert(ehr, answer.map_err(ProbeError::Cdr)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use super::{ANSWER_LIFE, ReadAnswers};

    #[test]
    fn an_answer_is_kept_per_subject_and_ehr_for_its_life_only() {
        let answers = ReadAnswers::default();
        let at = Instant::now();
        answers.put("doctor", &BTreeMap::from([("ehr-1".to_owned(), false)]), at);
        assert_eq!(Some(false), answers.get("doctor", "ehr-1", at));
        assert_eq!(None, answers.get("nurse", "ehr-1", at), "per subject");
        assert_eq!(None, answers.get("doctor", "ehr-2", at), "per EHR");
        let later = at + ANSWER_LIFE;
        assert_eq!(None, answers.get("doctor", "ehr-1", later), "past its life");
        answers.put("doctor", &BTreeMap::new(), later + Duration::from_secs(1));
        assert!(
            answers.answers.lock().unwrap().is_empty(),
            "an answer past its life is dropped"
        );
    }
}
