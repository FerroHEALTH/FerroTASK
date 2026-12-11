// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The module's identity, lifecycle and authentication (CDS 3.0.0 draft,
//! master03, Identity and versions and Lifecycle; master12, Digests and
//! signatures): `L-LANG-VERSION`, `L-ID-GRAMMAR`, `L-ID-STATE`,
//! `L-LIFECYCLE-REJECTED`, `L-LIFECYCLE-TEXT`, `L-PUBLISHED`, `L-DIGEST` and
//! `L-SIGNATURE`.

use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind;
use openehr_cds::draft::cds_3_0::module::module_lifecycle_state::ModuleLifecycleState;

use crate::canonical::digest_matches;
use crate::check::{Ctx, items};
use crate::refusal::{LoadCode, pointer};
use ferrotask_tp::id::{ModuleIdParts, module_id};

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
    let state = &module.lifecycle_state;
    if *state == ModuleLifecycleState::Rejected {
        ctx.refuse(
            LoadCode::LifecycleRejected,
            "/lifecycle_state",
            "a rejected module is never loaded",
        );
    }
    if let Some(description) = &module.description
        && description.lifecycle_state != state.as_str()
    {
        ctx.refuse(
            LoadCode::LifecycleText,
            "/description/lifecycle_state",
            format!(
                "`{}` differs from `{}`",
                description.lifecycle_state,
                state.as_str()
            ),
        );
    }
    if let Some(id) = ctx.id.clone() {
        id_state(ctx, &id, state);
    }
    if *state == ModuleLifecycleState::Published {
        published(ctx);
    }
    authentication(ctx);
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
    for (index, pin) in items(&module.dependencies.modules).iter().enumerate() {
        found.push((
            format!("/dependencies/modules/{index}/module/value"),
            pin.module.value.as_str(),
        ));
    }
    for (suite_index, suite) in items(&module.test_suites).iter().enumerate() {
        for (case_index, case) in suite.cases.iter().enumerate() {
            if let Some(grant) = &case.grant {
                found.push((
                    format!("/test_suites/{suite_index}/cases/{case_index}/grant/module/value"),
                    grant.module.value.as_str(),
                ));
            }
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
fn id_state(ctx: &mut Ctx<'_>, id: &ModuleIdParts, state: &ModuleLifecycleState) {
    let modifier = id
        .version
        .modifier
        .as_deref()
        .map(|modifier| modifier.split('.').next().unwrap_or(modifier));
    let fits = match state {
        ModuleLifecycleState::Development => matches!(modifier, Some("alpha" | "beta")),
        ModuleLifecycleState::ReleaseCandidate => modifier == Some("rc"),
        ModuleLifecycleState::Published | ModuleLifecycleState::Deprecated => modifier.is_none(),
        ModuleLifecycleState::Rejected | ModuleLifecycleState::Other(_) => true,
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

/// `L-PUBLISHED`: a signature, a test suite, an approval date and a digest on
/// every module and operational template pin.
fn published(ctx: &mut Ctx<'_>) {
    let module = ctx.module;
    let signed = module
        .authentication
        .as_ref()
        .is_some_and(|authentication| !items(&authentication.signatures).is_empty());
    if !signed {
        ctx.refuse(
            LoadCode::Published,
            "/authentication",
            "a published module carries a signature",
        );
    }
    if items(&module.test_suites).is_empty() {
        ctx.refuse(
            LoadCode::Published,
            "/test_suites",
            "a published module carries a test suite",
        );
    }
    let approved = module
        .lifecycle
        .as_ref()
        .is_some_and(|lifecycle| lifecycle.approval_date.is_some());
    if !approved {
        ctx.refuse(
            LoadCode::Published,
            "/lifecycle/approval_date",
            "a published module has an approval date",
        );
    }
    for (index, pin) in items(&module.dependencies.modules).iter().enumerate() {
        if pin.digest.is_none() {
            ctx.refuse(
                LoadCode::Published,
                format!("/dependencies/modules/{index}"),
                "a module pin of a published module has a digest",
            );
        }
    }
    for (index, pin) in items(&module.dependencies.artefacts).iter().enumerate() {
        if pin.kind == ArtefactKind::OperationalTemplate && pin.digest.is_none() {
            ctx.refuse(
                LoadCode::Published,
                format!("/dependencies/artefacts/{index}"),
                "an operational template pin of a published module has a digest",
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
    if module.lifecycle_state != ModuleLifecycleState::Published {
        return;
    }
    let signatures = items(&authentication.signatures);
    let verified = signatures
        .iter()
        .any(|signature| ctx.context.keyring.verifies(signature, ctx.canonical));
    if !verified {
        let at = pointer("/authentication", "signatures");
        ctx.refuse(
            LoadCode::Signature,
            at,
            "no signature verifies under a trusted key of its signer",
        );
    }
}
