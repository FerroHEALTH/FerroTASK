// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR as a scheduler's claim sees it (`docs/architecture.md` section
//! 25.4).
//!
//! A timer's or a hold's effect runs inside the transaction that holds its
//! claim, and makes no CDR call there. [`Answers`] is the CDR port the
//! effect reads through: it answers each call from what was fetched before,
//! and refuses a call it holds no answer for with [`AnswerError::Needed`],
//! noting the call. The scheduler then rolls the effect back, releases the
//! claim and commits, makes the noted calls through the service identity's
//! port with no transaction open ([`Answers::fetch`]), and claims the timer
//! again, so the effect reads the same answers it would have read inside.
//! A failed call is kept as its answer and fails the effect as it did. No
//! specification governs this: our own design.

use std::cell::Cell;
use std::future::{Future, ready};
use std::sync::{Arc, Mutex, PoisonError};

use ferrotask_engine::cdr::{
    CdrPort, Commit, CompositionVersion, ContributionUid, EhrId, QueryRequest, Rows, StoredQuery,
    StoredVersion, Subject, Template, TemplateId, VersionUid,
};

tokio::task_local! {
    /// The calls the claim this task runs missed an answer for.
    static MISSED: Cell<usize>;
}

/// Runs `claim` counting the calls it misses an answer for, which
/// [`missed`] reads inside it; each claim of a scheduler runs in a count of
/// its own, so claims side by side never see each other's misses.
pub async fn counting<F: Future>(claim: F) -> F::Output {
    MISSED.scope(Cell::new(0), claim).await
}

/// The calls the counted claim this task runs has missed an answer for so
/// far; 0 outside one.
#[must_use]
pub fn missed() -> usize {
    MISSED.try_with(Cell::get).unwrap_or(0)
}

/// One CDR call an effect made.
#[derive(Clone, PartialEq)]
enum Call {
    EhrOf(Subject),
    ReadsEhr(EhrId),
    RegisterQuery(StoredQuery),
    Query(QueryRequest),
    Composition(EhrId, VersionUid),
    Version(EhrId, VersionUid),
    Template(TemplateId),
}

/// What the CDR answered a [`Call`].
#[derive(Clone)]
enum Reply {
    Ehr(Option<EhrId>),
    Reads(bool),
    Registered,
    Rows(Rows),
    Composition(Option<CompositionVersion>),
    Version(Option<StoredVersion>),
    Template(Template),
}

/// A call with what the CDR answered it.
type Answer<E> = (Call, Result<Reply, Arc<E>>);

/// A call an [`Answers`] did not answer.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AnswerError<E: std::error::Error + 'static> {
    /// No answer is fetched yet; the call is noted for the next fetch.
    #[error("the CDR's answer is fetched after the claim's transaction")]
    Needed,
    /// The CDR answered the call with a failure.
    #[error("the CDR call failed")]
    Failed(#[source] Arc<E>),
    /// An effect asked for a commit, which only the commit lane makes.
    #[error("a scheduled effect commits nothing to the CDR")]
    Commit,
    /// An answer of another kind is held for the call.
    #[error("the answer held does not fit the call")]
    Mismatch,
}

/// The answers one scheduler holds, and the calls its effects still need.
pub struct Answers<P: CdrPort> {
    cdr: P,
    known: Mutex<Vec<Answer<P::Error>>>,
    needed: Mutex<Vec<Call>>,
}

impl<P: CdrPort> std::fmt::Debug for Answers<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answers").finish_non_exhaustive()
    }
}

impl<P> Answers<P>
where
    P: CdrPort + Clone + Send + Sync + 'static,
    P::Error: Send + Sync,
{
    /// The answers fetched through `cdr`, none yet.
    #[must_use]
    pub fn new(cdr: P) -> Self {
        Self {
            cdr,
            known: Mutex::new(Vec::new()),
            needed: Mutex::new(Vec::new()),
        }
    }

    /// Forgets every answer, so the next claim reads the CDR afresh.
    pub fn clear(&self) {
        self.known
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.needed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Makes every call an effect needed, side by side, and keeps each
    /// answer; the caller holds no transaction open.
    pub async fn fetch(&self) {
        let mut calls =
            std::mem::take(&mut *self.needed.lock().unwrap_or_else(PoisonError::into_inner));
        calls.dedup();
        let mut distinct: Vec<Call> = Vec::with_capacity(calls.len());
        for call in calls {
            if !distinct.contains(&call) {
                distinct.push(call);
            }
        }
        let mut running = tokio::task::JoinSet::new();
        for call in distinct {
            let cdr = self.cdr.clone();
            running.spawn(async move {
                let reply = ask(&cdr, &call).await.map_err(Arc::new);
                (call, reply)
            });
        }
        while let Some(joined) = running.join_next().await {
            match joined {
                Ok(answer) => self
                    .known
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(answer),
                Err(error) => {
                    tracing::warn!(error = %error, "a CDR call for a scheduled effect did not finish; it is asked again");
                }
            }
        }
    }

    fn answer(&self, call: Call) -> Result<Reply, AnswerError<P::Error>> {
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, reply)) = known.iter().find(|(asked, _)| *asked == call) {
            return reply.clone().map_err(AnswerError::Failed);
        }
        drop(known);
        // NOTE: no specification governs this: our own design; outside a counted claim no caller asks how many calls it missed.
        MISSED
            .try_with(|missed| missed.set(missed.get() + 1))
            .unwrap_or(());
        self.needed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
        Err(AnswerError::Needed)
    }
}

/// Makes `call` through `cdr`.
async fn ask<P: CdrPort + Sync>(cdr: &P, call: &Call) -> Result<Reply, P::Error> {
    Ok(match call {
        Call::EhrOf(subject) => Reply::Ehr(cdr.ehr_of(subject).await?),
        Call::ReadsEhr(ehr) => Reply::Reads(cdr.reads_ehr(ehr).await?),
        Call::RegisterQuery(query) => {
            cdr.register_query(query).await?;
            Reply::Registered
        }
        Call::Query(request) => Reply::Rows(cdr.query(request).await?),
        Call::Composition(ehr, version) => Reply::Composition(cdr.composition(ehr, version).await?),
        Call::Version(ehr, version) => Reply::Version(cdr.version(ehr, version).await?),
        Call::Template(id) => Reply::Template(cdr.template(id).await?),
    })
}

impl<P> CdrPort for Answers<P>
where
    P: CdrPort + Clone + Send + Sync + 'static,
    P::Error: Send + Sync,
{
    type Error = AnswerError<P::Error>;

    fn ehr_of(
        &self,
        subject: &Subject,
    ) -> impl Future<Output = Result<Option<EhrId>, Self::Error>> + Send {
        ready(match self.answer(Call::EhrOf(subject.clone())) {
            Ok(Reply::Ehr(ehr)) => Ok(ehr),
            Ok(_) => Err(AnswerError::Mismatch),
            Err(error) => Err(error),
        })
    }

    fn reads_ehr(&self, ehr: &EhrId) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        ready(match self.answer(Call::ReadsEhr(ehr.clone())) {
            Ok(Reply::Reads(reads)) => Ok(reads),
            Ok(_) => Err(AnswerError::Mismatch),
            Err(error) => Err(error),
        })
    }

    fn register_query(
        &self,
        query: &StoredQuery,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        ready(match self.answer(Call::RegisterQuery(query.clone())) {
            Ok(Reply::Registered) => Ok(()),
            Ok(_) => Err(AnswerError::Mismatch),
            Err(error) => Err(error),
        })
    }

    fn query(
        &self,
        request: &QueryRequest,
    ) -> impl Future<Output = Result<Rows, Self::Error>> + Send {
        ready(match self.answer(Call::Query(request.clone())) {
            Ok(Reply::Rows(rows)) => Ok(rows),
            Ok(_) => Err(AnswerError::Mismatch),
            Err(error) => Err(error),
        })
    }

    fn composition(
        &self,
        ehr: &EhrId,
        version: &VersionUid,
    ) -> impl Future<Output = Result<Option<CompositionVersion>, Self::Error>> + Send {
        ready(
            match self.answer(Call::Composition(ehr.clone(), version.clone())) {
                Ok(Reply::Composition(found)) => Ok(found),
                Ok(_) => Err(AnswerError::Mismatch),
                Err(error) => Err(error),
            },
        )
    }

    fn version(
        &self,
        ehr: &EhrId,
        version: &VersionUid,
    ) -> impl Future<Output = Result<Option<StoredVersion>, Self::Error>> + Send {
        ready(
            match self.answer(Call::Version(ehr.clone(), version.clone())) {
                Ok(Reply::Version(found)) => Ok(found),
                Ok(_) => Err(AnswerError::Mismatch),
                Err(error) => Err(error),
            },
        )
    }

    fn template(
        &self,
        id: &TemplateId,
    ) -> impl Future<Output = Result<Template, Self::Error>> + Send {
        ready(match self.answer(Call::Template(id.clone())) {
            Ok(Reply::Template(template)) => Ok(template),
            Ok(_) => Err(AnswerError::Mismatch),
            Err(error) => Err(error),
        })
    }

    fn commit(
        &self,
        _ehr: &EhrId,
        _commit: &Commit,
    ) -> impl Future<Output = Result<ContributionUid, Self::Error>> + Send {
        ready(Err(AnswerError::Commit))
    }
}
