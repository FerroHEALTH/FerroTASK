// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal's entries as the operator console's audit of operator
//! actions (`docs/architecture.md` sections 8.5, 11.5 and 12).
//!
//! An entry is read through the time of its change in its signed frame and
//! a fixed set of member names: the person who took the step, the
//! settings step, and the artefact, deployment, settings group or halt
//! switch it touched. Every other member, a reason, a subject
//! key, a decision record, a sealed body or a settings value among them, is
//! never read. No specification governs this: our own design.

use ferrotask_operator_api::governance::{ActionPage, OperatorAction};
use ferrotask_operator_api::sort::{ActionKey, Sort};
use sqlx::PgPool;

use crate::journal::Frame;
use crate::page::{self, Window};
use crate::signed_time::SignedTime;

/// A journal entry that could not be read as an operator action.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ActionsError {
    /// The store refused the read.
    #[error("the journal entries could not be read")]
    Store(#[from] sqlx::Error),
    /// A stored frame does not read as a journal entry.
    #[error("a journal entry does not read")]
    Entry(#[source] serde_json::Error),
}

/// The members of an entry an operator action shows.
#[derive(serde::Deserialize)]
struct Named {
    #[serde(rename = "type")]
    kind: String,
    approver: Option<String>,
    refuser: Option<String>,
    withdrawer: Option<String>,
    retirer: Option<String>,
    decided_by: Option<String>,
    reviewer: Option<String>,
    lifted_by: Option<String>,
    set_by: Option<String>,
    by: Option<String>,
    uploader: Option<String>,
    proposer: Option<String>,
    step: Option<String>,
    artefact: Option<String>,
    artefact_hash: Option<String>,
    content_hash: Option<String>,
    deployment_id: Option<String>,
    group: Option<String>,
    scope: Option<String>,
}

impl Named {
    /// The action of the entry `sequence`, signed by `signing_role` with its
    /// change made at `made_at`.
    fn action(self, sequence: i64, signing_role: String, made_at: SignedTime) -> OperatorAction {
        // NOTE: no specification governs this: our own design; the deciding person is named before the proposer or the writer.
        let actor = [
            self.approver,
            self.refuser,
            self.withdrawer,
            self.retirer,
            self.decided_by,
            self.reviewer,
            self.lifted_by,
            self.set_by,
            self.by,
            self.uploader,
            self.proposer,
        ]
        .into_iter()
        .flatten()
        .next();
        OperatorAction {
            sequence,
            entry_type: self.kind,
            signing_role,
            made_at: made_at.to_string(),
            actor,
            step: self.step,
            artefact: self.artefact.or(self.artefact_hash).or(self.content_hash),
            deployment: self.deployment_id,
            group: self.group,
            scope: self.scope,
        }
    }
}

/// Returns the live journal entries `window` selects, in the order `sort`
/// names, each as an operator action.
///
/// The order walks `journal_outbox_live` by sequence, or
/// `journal_outbox_live_by_role` by signing role and then sequence.
///
/// # Errors
///
/// Returns [`ActionsError::Entry`] for a stored entry that does not read
/// and [`ActionsError::Store`] when the read fails.
pub async fn actions(
    pool: &PgPool,
    sort: Sort<ActionKey>,
    window: Window,
) -> Result<ActionPage, ActionsError> {
    let direction = page::keyword(sort.direction);
    let lead = match sort.key {
        ActionKey::Sequence => String::new(),
        ActionKey::SigningRole => format!("signing_role {direction}, "),
    };
    let rows: Vec<(i64, String, Vec<u8>)> = window
        .bind(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT seq, signing_role, entry FROM journal_outbox WHERE superseded_by IS NULL \
             ORDER BY {lead}seq {direction} OFFSET $1 LIMIT $2",
        ))))
        .fetch_all(pool)
        .await?;
    let actions = rows
        .into_iter()
        .map(|(seq, signing_role, frame)| {
            let frame: Frame<'_> = serde_json::from_slice(&frame).map_err(ActionsError::Entry)?;
            let named: Named =
                serde_json::from_str(frame.entry.get()).map_err(ActionsError::Entry)?;
            Ok(named.action(seq, signing_role, frame.made_at))
        })
        .collect::<Result<Vec<_>, ActionsError>>()?;
    Ok(ActionPage { actions })
}

#[cfg(test)]
mod tests {
    use super::{Named, SignedTime};

    fn action(entry: &str) -> ferrotask_operator_api::governance::OperatorAction {
        serde_json::from_str::<Named>(entry).unwrap().action(
            3,
            "application".to_owned(),
            SignedTime::from_microsecond(1_765_324_800_000_000).unwrap(),
        )
    }

    #[test]
    fn a_contest_shows_its_person_and_none_of_its_subject_key_record_or_body() {
        let shown = action(
            r#"{"type":"contest","contest":"5b0c7a1e-0000-4d2f-9a8b-1c2d3e4f5a6b",
            "decision_record":"6c1d8b2f-0000-4e3a-8b9c-2d3e4f5a6b7c","output":{"name":"o"},
            "key_id":"7d2e9c3a-0000-4f4b-9cad-3e4f5a6b7c8d","seal_algorithm":"aes-256-gcm",
            "data_category":"local|demo","body":"c2VhbGVk","by":"privacy-officer-1"}"#,
        );
        let written = serde_json::to_string(&shown).unwrap();
        assert_eq!(Some("privacy-officer-1"), shown.actor.as_deref());
        assert_eq!("2025-12-10T00:00:00.000000Z", shown.made_at);
        for kept_out in ["5b0c7a1e", "6c1d8b2f", "7d2e9c3a", "c2VhbGVk", "local|demo"] {
            assert!(!written.contains(kept_out), "{kept_out} stays out");
        }
    }

    #[test]
    fn a_settings_step_names_its_decider_and_never_its_value_or_reason() {
        let shown = action(
            r#"{"type":"setting","step":"approved","group":"automation","schema_version":1,
            "replaces":null,"proposal":4,"proposer":"proposer-1","approver":"approver-1",
            "refuser":null,"value":{"unattended_clinical":true}}"#,
        );
        assert_eq!(Some("approver-1"), shown.actor.as_deref());
        assert_eq!(Some("approved"), shown.step.as_deref());
        assert_eq!(Some("automation"), shown.group.as_deref());
        assert!(
            !serde_json::to_string(&shown)
                .unwrap()
                .contains("unattended_clinical")
        );
        let halt = action(
            r#"{"type":"halt","scope":"global","artefact_hash":null,"set_by":"operator-1",
            "reason":"recall of batch 7"}"#,
        );
        assert_eq!(
            (Some("operator-1"), Some("global")),
            (halt.actor.as_deref(), halt.scope.as_deref())
        );
        assert!(!serde_json::to_string(&halt).unwrap().contains("recall"));
    }

    #[test]
    fn a_user_mapping_shows_who_set_it_and_not_the_identities_it_maps() {
        let shown = action(
            r#"{"type":"user_mapping_approval","mapping_id":"8e3f0d4b-0000-4a5c-8dbe-4f5a6b7c8d9e",
            "version":1,"client_iss":"https://ehr.example","user_id":"clinician-9",
            "cdr_subject":"cdr-user-9","set_by":"admin-1"}"#,
        );
        assert_eq!(Some("admin-1"), shown.actor.as_deref());
        let written = serde_json::to_string(&shown).unwrap();
        for kept_out in ["clinician-9", "cdr-user-9", "ehr.example", "8e3f0d4b"] {
            assert!(!written.contains(kept_out), "{kept_out} stays out");
        }
    }

    #[test]
    fn an_entry_with_no_type_is_refused() {
        assert!(serde_json::from_str::<Named>(r#"{"set_by":"operator-1"}"#).is_err());
    }
}
