// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What each [`EntryType`] is: its name in a frame, the role whose key may
//! write it, and how a frame is read back as one.

use super::{EntryType, JournalError, SigningRole};

impl EntryType {
    /// Every entry type.
    pub const ALL: [Self; 33] = [
        Self::ArtefactUpload,
        Self::Approval,
        Self::Retirement,
        Self::GrantEnabled,
        Self::GrantWithdrawn,
        Self::LifecycleState,
        Self::Halt,
        Self::HaltRelease,
        Self::CommitPointDecision,
        Self::CommitPointRetry,
        Self::CommitAfterErasure,
        Self::SafeModeEntered,
        Self::SafeModeLifted,
        Self::Deployment,
        Self::UserMappingProposal,
        Self::UserMappingApproval,
        Self::UserMappingRetirement,
        Self::Setting,
        Self::SettingsSeed,
        Self::SettingsMigration,
        Self::ErasureRequestFromEvent,
        Self::Contest,
        Self::ContestedScoreReview,
        Self::ErasureRequest,
        Self::CandidateConfirmed,
        Self::CandidateDismissed,
        Self::ErasureReplayComplete,
        Self::RestoreEpoch,
        Self::LostInstances,
        Self::ForkRecord,
        Self::GapAccepted,
        Self::SegmentAnchor,
        Self::StateCheckpoint,
    ];

    /// Returns the type as an entry names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ArtefactUpload => "artefact_upload",
            Self::Approval => "approval",
            Self::Retirement => "artefact_retired",
            Self::GrantEnabled => "grant_enabled",
            Self::GrantWithdrawn => "grant_withdrawn",
            Self::LifecycleState => "lifecycle_state",
            Self::Halt => "halt",
            Self::HaltRelease => "halt_release",
            Self::CommitPointDecision => "commit_point_decision",
            Self::CommitPointRetry => "commit_point_retry",
            Self::CommitAfterErasure => "commit_after_erasure",
            Self::SafeModeEntered => "safe_mode_entered",
            Self::SafeModeLifted => "safe_mode_lifted",
            Self::Deployment => "deployment",
            Self::UserMappingProposal => "user_mapping_proposal",
            Self::UserMappingApproval => "user_mapping_approval",
            Self::UserMappingRetirement => "user_mapping_retirement",
            Self::Setting => "setting",
            Self::SettingsSeed => "settings_seed",
            Self::SettingsMigration => "settings_migration",
            Self::ErasureRequestFromEvent => "erasure_request_event",
            Self::Contest => "contest",
            Self::ContestedScoreReview => "contested_score_review",
            Self::ErasureRequest => "erasure_request",
            Self::CandidateConfirmed => "candidate_confirmed",
            Self::CandidateDismissed => "candidate_dismissed",
            Self::ErasureReplayComplete => "erasure_replay_complete",
            Self::RestoreEpoch => "restore_epoch",
            Self::LostInstances => "lost_instances",
            Self::ForkRecord => "fork_record",
            Self::GapAccepted => "gap_accepted",
            Self::SegmentAnchor => "segment_anchor",
            Self::StateCheckpoint => "state_checkpoint",
        }
    }

    /// Returns the type `name` names.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// Returns the one role whose journal key may sign the type (the table
    /// of section 8.5).
    #[must_use]
    pub const fn role(self) -> SigningRole {
        match self {
            Self::ErasureRequest
            | Self::CandidateConfirmed
            | Self::CandidateDismissed
            | Self::ErasureReplayComplete => SigningRole::Privacy,
            Self::RestoreEpoch
            | Self::LostInstances
            | Self::ForkRecord
            | Self::GapAccepted
            | Self::SegmentAnchor
            | Self::StateCheckpoint => SigningRole::Signer,
            _ => SigningRole::Application,
        }
    }

    /// Returns whether the type is taken in safe mode before the journal
    /// replay: a halt, the recovery steps (section 25.1) and the statement of a
    /// commit that ended after its subject's erasure, which changes nothing.
    #[must_use]
    pub const fn before_replay(self) -> bool {
        matches!(
            self,
            Self::Halt
                | Self::CommitAfterErasure
                | Self::SafeModeEntered
                | Self::RestoreEpoch
                | Self::LostInstances
                | Self::ForkRecord
                | Self::GapAccepted
        )
    }

    /// Returns whether the type is taken in safe mode once the journal
    /// replay is complete: the erasure steps of the recovery, the feed's
    /// `erase` events among them, and the lift (section 25.1, step 3).
    #[must_use]
    pub const fn after_replay(self) -> bool {
        matches!(
            self,
            Self::ErasureRequest
                | Self::ErasureRequestFromEvent
                | Self::CandidateConfirmed
                | Self::CandidateDismissed
                | Self::ErasureReplayComplete
                | Self::SafeModeLifted
        )
    }

    /// Returns whether the type is taken while the sink cannot be written:
    /// a halt, a safe mode entry (section 8.5) and the statement of a commit
    /// that ended after its subject's erasure.
    #[must_use]
    pub const fn during_outage(self) -> bool {
        matches!(
            self,
            Self::Halt | Self::SafeModeEntered | Self::CommitAfterErasure
        )
    }

    /// Reads the type of the entry object `entry`.
    ///
    /// # Errors
    ///
    /// Returns [`JournalError::Frame`] for an entry that is no JSON object
    /// and [`JournalError::UnknownType`] for a `type` this build does not
    /// know.
    pub fn of(entry: &serde_json::value::RawValue) -> Result<Self, JournalError> {
        #[derive(serde::Deserialize)]
        struct Typed {
            #[serde(rename = "type")]
            kind: String,
        }
        let typed: Typed = serde_json::from_str(entry.get()).map_err(JournalError::Frame)?;
        Self::named(&typed.kind).ok_or(JournalError::UnknownType)
    }
}
