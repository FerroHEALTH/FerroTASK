// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The terminology port: how a GDL2 `is_a` becomes a terminology call.
//!
//! GDL2 names `is_a` the subsumption operator (§5.3.2.5) and lets a
//! `term_bindings` entry name terms, concepts or ref-sets (§5.4.2), and says
//! nothing of how a binding becomes a query (errata entry ERR-GDL2-016). The
//! rules here are FerroTASK's own design (`docs/architecture.md` section
//! 5.4):
//!
//! - [`mapping`] maps an openEHR terminology id to a FHIR system URI through
//!   a versioned [`SystemMapping`](mapping::SystemMapping), with the shipped
//!   defaults of the FHIR R4 registry.
//! - [`compile`] classifies every code a reached binding holds at load: a
//!   code goes to `CodeSystem/$subsumes`, an implicit value set and a value
//!   set canonical to `ValueSet/$validate-code`, and a value set canonical
//!   is checked to exist with `ValueSet/$expand` and `count` 0.
//! - [`evaluate`] answers one `is_a` or `!is_a` for one tested value in a
//!   data-binding predicate or in a `when` or pre-condition, with unknown for
//!   a value in another terminology or under an unmapped id, and a typed
//!   failure for a failed call.
//!
//! The deployment's FHIR terminology server answers every call through the
//! [`TerminologyPort`] its caller injects; no code system is embedded.

pub mod compile;
pub mod evaluate;
pub mod mapping;

use std::future::Future;

/// The `outcome` of `CodeSystem/$subsumes` for codes A and B
/// (<https://hl7.org/fhir/R4/codesystem-operation-subsumes.html>).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subsumption {
    /// A and B are equivalent.
    Equivalent,
    /// A subsumes B.
    Subsumes,
    /// A is subsumed by B.
    SubsumedBy,
    /// Neither subsumes the other.
    NotSubsumed,
}

impl Subsumption {
    /// Returns whether B is A or below it, the reading of `B is_a A`.
    #[must_use]
    pub fn is_a(self) -> bool {
        matches!(self, Self::Equivalent | Self::Subsumes)
    }
}

/// The FHIR terminology operations an `is_a` needs, answered by the
/// deployment's terminology server.
///
/// Every method answers what the server stated or fails with
/// [`TerminologyPort::Error`]; an implementation never turns a refused or
/// failed call into a negative answer.
pub trait TerminologyPort {
    /// A call that did not reach an answer the operation states.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Asks `CodeSystem/$subsumes` how `code_a` and `code_b` relate in
    /// `system`.
    fn subsumes(
        &self,
        system: &str,
        code_a: &str,
        code_b: &str,
    ) -> impl Future<Output = Result<Subsumption, Self::Error>> + Send;

    /// Asks `ValueSet/$validate-code` whether `code` of `system` is a member
    /// of the value set `value_set`, and returns its `result`.
    fn validate_code(
        &self,
        value_set: &str,
        system: &str,
        code: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    /// Asks `ValueSet/$expand` with `count` 0 whether the server knows the
    /// value set `value_set`.
    fn value_set_known(
        &self,
        value_set: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    /// Asks `ConceptMap/$translate` for the codes in `target_system` that
    /// `code` of `system` maps to, keeping only the equivalent matches.
    fn translate(
        &self,
        system: &str,
        code: &str,
        target_system: &str,
    ) -> impl Future<Output = Result<Vec<String>, Self::Error>> + Send;
}
