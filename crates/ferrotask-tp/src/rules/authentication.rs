// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Rule D9: a published definition carries its authentication, and no
//! definition loads in `rejected` (PROC 2.0.0 draft, "Approval and
//! publication", `PROC_DEFINITION.Inv_published_authenticated`).
//!
//! A `published` definition carries in `authentication` the digest of its
//! canonical form, at least one signature and at least one approval; the
//! digest is checked against the canonical form here, at least one
//! signature verifies under the deployment's trusted keys, and an approval
//! of another digest is refused when an execution is created ([`approved`]).

use ferrotask_operator_api::lifecycle::LifecycleState;
use openehr_cds::draft::cds_3_0::module::artefact_authentication::ArtefactAuthentication;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use super::Checker;
use crate::canonical::{self, DigestAlgorithm};
use crate::refusal::{AuthenticationFault, Fault};

impl Checker<'_> {
    /// Checks rule D9 for `definition`, whose lifecycle state is `state`.
    pub(super) fn authentication(
        &mut self,
        definition: &ProcDefinition,
        state: Option<LifecycleState>,
    ) {
        if state == Some(LifecycleState::Rejected) {
            self.at("description", |checker| {
                checker.refuse_at(
                    "lifecycle_state",
                    Fault::Authentication(AuthenticationFault::Rejected),
                );
            });
            return;
        }
        let Some(authentication) = authentication(definition) else {
            if state == Some(LifecycleState::Published) {
                self.refuse(Fault::Authentication(AuthenticationFault::Missing));
            }
            return;
        };
        self.at("authentication", |checker| {
            let signed = authentication
                .signatures
                .as_ref()
                .is_some_and(|all| !all.is_empty());
            let approved = authentication
                .approvals
                .as_ref()
                .is_some_and(|all| !all.is_empty());
            if state == Some(LifecycleState::Published) && !(signed && approved) {
                checker.refuse(Fault::Authentication(AuthenticationFault::Missing));
            }
            if digest(definition).as_deref() != Some(authentication.digest.value.as_str())
                || DigestAlgorithm::from_name(&authentication.digest.algorithm).is_none()
            {
                checker.refuse_at("digest", Fault::Authentication(AuthenticationFault::Digest));
            }
            if state == Some(LifecycleState::Published) && signed {
                checker.signatures(definition, authentication);
            }
        });
    }

    /// Refuses each signature of a published definition when none verifies
    /// over its canonical form under a trusted key (PROC 2.0.0 draft,
    /// "Approval and publication"; CDS 3.0.0 draft, master12).
    fn signatures(&mut self, definition: &ProcDefinition, authentication: &ArtefactAuthentication) {
        let Some(canonical) = canonical_bytes(definition) else {
            return;
        };
        let signatures = authentication.signatures.as_deref().unwrap_or_default();
        let mut faults = Vec::with_capacity(signatures.len());
        for signature in signatures {
            match self.ports.signatures.verify(signature, &canonical) {
                Ok(()) => return,
                Err(fault) => faults.push(fault),
            }
        }
        self.at("signatures", |checker| {
            for (index, fault) in faults.into_iter().enumerate() {
                checker.refuse_at(
                    index,
                    Fault::Authentication(AuthenticationFault::Signature(fault)),
                );
            }
        });
    }
}

/// The digest of `definition`'s canonical form under the algorithm its
/// `authentication` names; `None` with no authentication, an algorithm the
/// CDS draft does not admit, or a form that does not canonicalise.
#[must_use]
pub fn digest(definition: &ProcDefinition) -> Option<String> {
    let authentication = authentication(definition)?;
    let algorithm = DigestAlgorithm::from_name(&authentication.digest.algorithm)?;
    Some(algorithm.hex(&canonical_bytes(definition)?))
}

/// The canonical form of `definition`; `None` for a form that does not
/// canonicalise, which the digest check refuses.
fn canonical_bytes(definition: &ProcDefinition) -> Option<Vec<u8>> {
    let form = serde_json::to_value(definition).ok()?;
    canonical::artefact_bytes(&form).ok()
}

/// Whether an execution may be created of a definition in `state`.
///
/// `canonical` is its canonical bytes and `authentication` its
/// `authentication` member as RFC 8785 JSON. A definition not `published`
/// may be executed, and a published one only with an approval of its digest
/// (PROC 2.0.0 draft, "Approval and publication"; `P-NOT-APPROVED`). A
/// state outside the five of "Definition identifiers" is not approved.
#[must_use]
pub fn approved(state: Option<&str>, canonical: &[u8], authentication: Option<&[u8]>) -> bool {
    match state.map(LifecycleState::named) {
        None
        | Some(Some(
            LifecycleState::Development
            | LifecycleState::ReleaseCandidate
            | LifecycleState::Deprecated
            | LifecycleState::Rejected,
        )) => return true,
        // NOTE: PROC 2.0.0 draft, "Definition identifiers": a spelling outside the
        // five lifecycle states names no state, so it fails closed.
        Some(None) => return false,
        Some(Some(LifecycleState::Published)) => {}
    }
    let Some(authentication) = authentication
        .and_then(|bytes| serde_json::from_slice::<ArtefactAuthentication>(bytes).ok())
    else {
        return false;
    };
    authentication.approvals.iter().flatten().any(|approval| {
        DigestAlgorithm::from_name(&approval.digest.algorithm)
            .is_some_and(|algorithm| algorithm.hex(canonical) == approval.digest.value)
    })
}

fn authentication(definition: &ProcDefinition) -> Option<&ArtefactAuthentication> {
    match definition {
        ProcDefinition::WorkPlan(plan) => plan.authentication.as_deref(),
        ProcDefinition::TaskDefinition(task) => task.authentication.as_deref(),
    }
}
