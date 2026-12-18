// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Next step card of an artefact's page: the one move its version's
//! state allows and what that move needs, over the drafts' lifecycle
//! (`docs/architecture.md` section 12).

use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::action_button;
use ferrohealth_ui::view::action_menu::{Act, Action};
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::copy::copy_button;
use ferrohealth_ui::view::lifecycle::{PendingCard, pending_card};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::surface::{definitions, disclosure};
use ferrotask_operator_api::artefact::{ApprovalState, Artefact};
use ferrotask_operator_api::lifecycle::LifecycleState;

use super::{Read, Refusal};
use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::lifecycle::{publication, steps, tagged_state, version_form};
use crate::paths::{ArtefactTab, artefact_tab};

/// The one move an artefact's version waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextStep {
    /// A `development` version is loaded again as a release candidate.
    ReleaseCandidate,
    /// A trusted signer publishes the `release_candidate` outside
    /// FerroTASK, and its signed version is uploaded.
    Publish,
    /// A clinical approver approves the published version.
    Approve,
    /// The published and approved version waits for no move here: a
    /// deployment puts it to use.
    Deploy,
    /// The version is retired: it stays readable and nothing starts from it.
    Retired,
    /// The version is `deprecated` or `rejected`, from which no move is made.
    Ended,
}

/// Whether `artefact` is retired.
#[must_use]
pub fn is_retired(artefact: &Artefact) -> bool {
    artefact.approval_state == ApprovalState::Retired
}

/// The move a version in `state` whose approval state is `approval` waits
/// for.
#[must_use]
pub const fn next(state: LifecycleState, approval: ApprovalState) -> NextStep {
    // NOTE: docs/architecture.md section 12: a signer publishes a release candidate,
    // and section 25.10: nothing new starts from a retired artefact.
    match (state, approval) {
        (_, ApprovalState::Retired) => NextStep::Retired,
        (LifecycleState::Development, _) => NextStep::ReleaseCandidate,
        (LifecycleState::ReleaseCandidate, _) => NextStep::Publish,
        (LifecycleState::Published, ApprovalState::Draft) => NextStep::Approve,
        (LifecycleState::Published, ApprovalState::Approved) => NextStep::Deploy,
        (LifecycleState::Deprecated | LifecycleState::Rejected, _) => NextStep::Ended,
    }
}

/// The headline, the line on what the move needs and the glyph of `step`.
const fn words(step: NextStep) -> (Msg, Msg, Glyph) {
    match step {
        NextStep::ReleaseCandidate => (
            Msg::NextReleaseCandidate,
            Msg::NextReleaseCandidateLine,
            Glyph::GIT_BRANCH,
        ),
        NextStep::Publish => (Msg::NextPublish, Msg::NextPublishLine, Glyph::KEY_ROUND),
        NextStep::Approve => (Msg::NextApprove, Msg::NextApproveLine, Glyph::SHIELD_CHECK),
        NextStep::Deploy => (Msg::NextDeploy, Msg::NextDeployLine, Glyph::CIRCLE_CHECK),
        NextStep::Retired => (Msg::NextRetired, Msg::RetiredNoMove, Glyph::BAN),
        NextStep::Ended => (Msg::NextEnded, Msg::NoMove, Glyph::BAN),
    }
}

/// Returns the Next step card of the artefact `read` holds, the fields a
/// refused move posted drawn again from `kept`.
///
/// With no artefact or no state read, the card says so and offers no move.
pub(super) fn card(locale: &Locale, read: &Read<'_>, kept: Option<&Refusal>) -> Html {
    let state = read.tag.and_then(tagged_state);
    let (Some(artefact), Some(state)) = (read.artefact, state) else {
        return ferrohealth_ui::view::surface::card(
            tr(locale, Msg::NextStepTitle),
            notice_text(
                Tone::Warn,
                Announce::Status,
                tr(locale, Msg::LifecycleUnread),
            ),
        );
    };
    let step = next(state, artefact.approval_state);
    let (title, line, glyph) = words(step);
    let id = read.id;
    let (actions, body) = match step {
        NextStep::ReleaseCandidate => (
            None,
            Some(version_form(
                locale,
                id,
                (artefact, LifecycleState::ReleaseCandidate),
                kept,
            )),
        ),
        NextStep::Publish => (
            None,
            Some(
                digest(locale, artefact)
                    .then(publication(locale, id, kept))
                    .then(disclosure(
                        tr(locale, Msg::NextOtherMove),
                        version_form(locale, id, (artefact, LifecycleState::Development), kept),
                    )),
            ),
        ),
        NextStep::Approve => (
            Some(action_button(
                locale,
                Action::new(
                    Some(Glyph::SHIELD_CHECK),
                    tr(locale, Msg::OpenApprovals),
                    Act::Link(artefact_tab(id, ArtefactTab::Approvals)),
                ),
                Variant::Primary,
            )),
            None,
        ),
        NextStep::Deploy | NextStep::Retired | NextStep::Ended => (None, None),
    };
    pending_card(
        locale,
        PendingCard {
            title: tr(locale, title),
            line: tr(locale, line),
            glyph,
            tone: None,
            lifecycle: steps(locale, state),
        },
        actions,
        body,
    )
}

/// Returns the release candidate's digest, the value a signer passes to
/// `ferrotask artefact sign --digest`, with a button that copies it.
fn digest(locale: &Locale, artefact: &Artefact) -> Html {
    definitions(vec![(
        tr(locale, Msg::Digest),
        Html::text(&artefact.content_hash).then(copy_button(
            locale,
            "copy-digest",
            tr(locale, Msg::CopyDigest),
            artefact.content_hash.clone(),
        )),
    )])
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::artefact::ApprovalState;
    use ferrotask_operator_api::lifecycle::LifecycleState;

    use super::{NextStep, next};

    #[test]
    fn each_state_waits_for_the_one_move_the_drafts_allow() {
        for approval in [ApprovalState::Draft, ApprovalState::Approved] {
            assert_eq!(
                NextStep::ReleaseCandidate,
                next(LifecycleState::Development, approval)
            );
            assert_eq!(
                NextStep::Publish,
                next(LifecycleState::ReleaseCandidate, approval)
            );
            assert_eq!(NextStep::Ended, next(LifecycleState::Deprecated, approval));
            assert_eq!(NextStep::Ended, next(LifecycleState::Rejected, approval));
        }
        assert_eq!(
            NextStep::Approve,
            next(LifecycleState::Published, ApprovalState::Draft)
        );
        assert_eq!(
            NextStep::Deploy,
            next(LifecycleState::Published, ApprovalState::Approved)
        );
    }

    #[test]
    fn a_retired_version_waits_for_no_move_in_any_state() {
        for state in [
            LifecycleState::Development,
            LifecycleState::ReleaseCandidate,
            LifecycleState::Published,
            LifecycleState::Deprecated,
            LifecycleState::Rejected,
        ] {
            assert_eq!(NextStep::Retired, next(state, ApprovalState::Retired));
        }
    }
}
