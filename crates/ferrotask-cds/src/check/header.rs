// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The module's identity, lifecycle and authentication (CDS 3.0.0 draft,
//! master03, Identity and versions and Lifecycle; master12, Digests and
//! signatures): `L-LANG-VERSION`, `L-ID-GRAMMAR`, `L-ID-STATE`,
//! `L-LIFECYCLE-REJECTED`, `L-LIFECYCLE-TEXT`, `L-PUBLISHED`, `L-DIGEST`,
//! `L-SIGNATURE-SIGNER`, `L-SIGNATURE-FORM` and `L-SIGNATURE`.

use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind;

use crate::check::{Ctx, items};
use crate::refusal::{LoadCode, pointer};
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_tp::canonical::digest_matches;
use ferrotask_tp::id::{ModuleIdParts, module_id};
use ferrotask_tp::signature::{SignatureCheck as _, SignatureFault};

/// The `language_version` this engine implements (master03, `DECISION_MODULE`).
pub(crate) const LANGUAGE_VERSION: &str = "3.0.0-draft";

/// Runs the identity, lifecycle and authentication checks.
pub(crate) fn check(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    if module.language_version != LANGUAGE_VERSION {
        ctx.refuse(
            LoadCode::LangVersion,
            "/language_version",
            format!(
                "`{}` is not the implemented {LANGUAGE_VERSION}",
                module.language_version
            ),
        );
    }
    ids(ctx);
    if let Some(state) = ctx.state {
        lifecycle(ctx, state);
    } else {
        ctx.refuse(
            LoadCode::LifecycleText,
            "/description/lifecycle_state",
            "the lifecycle state is not one of the five states",
        );
    }
    authentication(ctx);
}

/// `L-LIFECYCLE-REJECTED`, `L-ID-STATE` and `L-PUBLISHED` for `state`.
fn lifecycle(ctx: &mut Ctx<'_>, state: LifecycleState) {
    if state == LifecycleState::Rejected {
        ctx.refuse(
            LoadCode::LifecycleRejected,
            "/description/lifecycle_state",
            "a rejected module is never loaded",
        );
    }
    if let Some(id) = ctx.id.clone() {
        id_state(ctx, &id, state);
    }
    if state == LifecycleState::Published {
        published(ctx);
    }
}

/// `L-ID-GRAMMAR` for every `MODULE_ID` the module holds.
fn ids(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let mut found = vec![("/id/value".to_owned(), module.id.value.as_str())];
    for (index, import) in items(&module.imports).iter().enumerate() {
        found.push((
            format!("/imports/{index}/module/value"),
            import.module.value.as_str(),
        ));
    }
    for (index, pin) in items(&module.dependencies.artefacts).iter().enumerate() {
        if pin.kind == ArtefactKind::Module {
            found.push((
                format!("/dependencies/artefacts/{index}/id"),
                pin.id.as_str(),
            ));
        }
    }
    for (at, value) in found {
        if module_id(value).is_err() {
            ctx.refuse(
                LoadCode::IdGrammar,
                at,
                format!("`{value}` does not match the module-id rule"),
            );
        }
    }
}

/// `L-ID-STATE`: `development` needs `alpha` or `beta`, `release_candidate`
/// needs `rc`, and `published` and `deprecated` need none.
fn id_state(ctx: &mut Ctx<'_>, id: &ModuleIdParts, state: LifecycleState) {
    let modifier = id
        .version
        .modifier
        .as_deref()
        .map(|modifier| modifier.split('.').next().unwrap_or(modifier));
    let fits = match state {
        LifecycleState::Development => matches!(modifier, Some("alpha" | "beta")),
        LifecycleState::ReleaseCandidate => modifier == Some("rc"),
        LifecycleState::Published | LifecycleState::Deprecated => modifier.is_none(),
        LifecycleState::Rejected => true,
    };
    if !fits {
        ctx.refuse(
            LoadCode::IdState,
            "/id/value",
            format!(
                "the version modifier does not fit the state `{}`",
                state.as_str()
            ),
        );
    }
}

/// `L-PUBLISHED`: a signature, an approval of the module's digest, a test
/// case and a digest on every module and operational template pin.
fn published(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let authentication = module.authentication.as_deref();
    let signed = authentication.is_some_and(|a| !items(&a.signatures).is_empty());
    if !signed {
        ctx.refuse(
            LoadCode::Published,
            "/authentication",
            "a published module carries a signature",
        );
    }
    let approved = authentication.is_some_and(|a| {
        items(&a.approvals).iter().any(|approval| {
            approval.digest.algorithm == a.digest.algorithm
                && approval.digest.value == a.digest.value
        })
    });
    if !approved {
        ctx.refuse(
            LoadCode::Published,
            "/authentication/approvals",
            "a published module carries an approval of its digest",
        );
    }
    if items(&module.test_cases).is_empty() {
        ctx.refuse(
            LoadCode::Published,
            "/test_cases",
            "a published module carries a test case",
        );
    }
    for (index, pin) in items(&module.dependencies.artefacts).iter().enumerate() {
        let needs = matches!(
            pin.kind,
            ArtefactKind::OperationalTemplate | ArtefactKind::Module
        );
        if needs && pin.digest.is_none() {
            ctx.refuse(
                LoadCode::Published,
                format!("/dependencies/artefacts/{index}"),
                "a module or operational template pin of a published module has a digest",
            );
        }
    }
}

/// `L-DIGEST` on any module that carries `authentication`, and `L-SIGNATURE`
/// on a `published` one.
fn authentication(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let Some(authentication) = &module.authentication else {
        return;
    };
    let digest = &authentication.digest;
    if !digest_matches(&digest.algorithm, &digest.value, ctx.canonical) {
        ctx.refuse(
            LoadCode::Digest,
            "/authentication/digest",
            format!(
                "the `{}` digest does not match the canonical form",
                digest.algorithm
            ),
        );
    }
    if ctx.state != Some(LifecycleState::Published) {
        return;
    }
    let signatures = items(&authentication.signatures);
    let mut faults = Vec::with_capacity(signatures.len());
    for signature in signatures {
        match ctx.context.keyring.verify(signature, ctx.canonical) {
            Ok(()) => return,
            Err(fault) => faults.push(fault),
        }
    }
    let at = pointer("/authentication", "signatures");
    for (index, fault) in faults.into_iter().enumerate() {
        let code = match fault {
            SignatureFault::Signer => LoadCode::SignatureSigner,
            SignatureFault::Form => LoadCode::SignatureForm,
            SignatureFault::Digest => LoadCode::Signature,
        };
        ctx.refuse(code, pointer(&at, index), fault.to_string());
    }
}
