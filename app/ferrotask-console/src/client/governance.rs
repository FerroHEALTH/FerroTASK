// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The calls of the settings and halt pages: the runtime settings, their
//! change requests, the halts and the held commit points.

use ferrotask_operator_api::halt::{Halts, PointDecided, PointDecision, SetHalt};
use ferrotask_operator_api::paths::REST;
use ferrotask_operator_api::settings::change::{
    ChangeKind, Current, Decided, Decision, Kinded, Outcome, Proposal, SettingChange,
};
use http::{Method, StatusCode};
use serde_json::value::RawValue;

use super::{AUDIT_DETAILS, AccessToken, CallError, Ferrotask, MAX_FETCH, Proposed, document, tag};

impl Ferrotask {
    /// `GET /setting`: every settings group's current value.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no groups.
    pub async fn settings(&self, token: &AccessToken) -> Result<Vec<Current>, CallError> {
        self.read(token, &format!("{REST}/setting")).await
    }

    /// `GET /change_request`: the open change requests of the settings
    /// groups, oldest first; a user mapping's request is left out, since no
    /// page of the console decides one.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no list, or
    /// one whose entry does not read.
    pub async fn change_requests(
        &self,
        token: &AccessToken,
    ) -> Result<Vec<SettingChange>, CallError> {
        let entries: Vec<Box<RawValue>> = self
            .read(token, &format!("{REST}/change_request?fetch={MAX_FETCH}"))
            .await?;
        let mut changes = Vec::with_capacity(entries.len());
        for entry in entries {
            let kinded: Kinded =
                serde_json::from_str(entry.get()).map_err(|_unread| CallError::Unreadable)?;
            if kinded.kind == ChangeKind::Setting {
                changes.push(
                    serde_json::from_str(entry.get()).map_err(|_unread| CallError::Unreadable)?,
                );
            }
        }
        Ok(changes)
    }

    /// `POST /change_request`: proposes `value` for `group`, replacing the
    /// settings version `version`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused proposal, a settings refusal
    /// with every failing field.
    pub async fn propose(
        &self,
        token: &AccessToken,
        group: &str,
        version: i64,
        value: Box<RawValue>,
    ) -> Result<Proposed, CallError> {
        let body = Proposal {
            group: group.to_owned(),
            value,
        };
        let status = self
            .send(
                token,
                Method::POST,
                &format!("{REST}/change_request"),
                Some(&body),
                &[(http::header::IF_MATCH.as_str(), tag(group, version))],
            )
            .await?
            .status;
        Ok(if status == StatusCode::CREATED {
            Proposed::Waiting
        } else {
            Proposed::Applied
        })
    }

    /// `POST /change_request/{uid}/decision`: approves or refuses the
    /// change request `uid`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused decision.
    pub async fn decide(
        &self,
        token: &AccessToken,
        uid: i64,
        state: Decided,
    ) -> Result<Outcome, CallError> {
        let answer = self
            .send(
                token,
                Method::POST,
                &format!("{REST}/change_request/{uid}/decision"),
                Some(&Decision { state }),
                &[(
                    http::header::IF_MATCH.as_str(),
                    tag(&uid.to_string(), "proposed"),
                )],
            )
            .await?;
        document(&answer.text)
    }

    /// `DELETE /change_request/{uid}`: withdraws the change request `uid`,
    /// which only its proposer may.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused withdrawal.
    pub async fn withdraw(&self, token: &AccessToken, uid: i64) -> Result<(), CallError> {
        self.send::<()>(
            token,
            Method::DELETE,
            &format!("{REST}/change_request/{uid}"),
            None,
            &[(
                http::header::IF_MATCH.as_str(),
                tag(&uid.to_string(), "proposed"),
            )],
        )
        .await
        .map(drop)
    }

    /// `GET /halt`: the halts in force and the commit points they hold.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no halts.
    pub async fn halts(&self, token: &AccessToken) -> Result<Halts, CallError> {
        self.read(token, &format!("{REST}/halt?fetch={MAX_FETCH}"))
            .await
    }

    /// `POST /halt`: sets the halt `halt` names.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused halt.
    pub async fn halt(&self, token: &AccessToken, halt: &SetHalt) -> Result<(), CallError> {
        self.send(
            token,
            Method::POST,
            &format!("{REST}/halt"),
            Some(halt),
            &[],
        )
        .await
        .map(drop)
    }

    /// `DELETE /halt/{id}`: lifts the halt `id` (`global`, `safe_mode` or an
    /// artefact's declared id) for `reason`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused lift.
    pub async fn lift(&self, token: &AccessToken, id: &str, reason: &str) -> Result<(), CallError> {
        self.send::<()>(
            token,
            Method::DELETE,
            &format!("{REST}/halt/{}", crate::paths::segment(id)),
            None,
            &[
                (http::header::IF_MATCH.as_str(), tag(id, "on")),
                (AUDIT_DETAILS, format!("description.value=\"{reason}\"")),
            ],
        )
        .await
        .map(drop)
    }

    /// `POST /held_commit/{commit_id}/decision`: releases or discards a held
    /// commit point.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused decision.
    pub async fn decide_point(
        &self,
        token: &AccessToken,
        commit_id: &str,
        decision: &PointDecision,
    ) -> Result<PointDecided, CallError> {
        let answer = self
            .send(
                token,
                Method::POST,
                &format!(
                    "{REST}/held_commit/{}/decision",
                    crate::paths::segment(commit_id)
                ),
                Some(decision),
                &[],
            )
            .await?;
        document(&answer.text)
    }

    /// `POST /pending_commit/{commit_id}/retry`: makes a commit point in
    /// `commit pending` due now.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused retry.
    pub async fn retry_pending(
        &self,
        token: &AccessToken,
        commit_id: &str,
    ) -> Result<(), CallError> {
        self.send::<()>(
            token,
            Method::POST,
            &format!(
                "{REST}/pending_commit/{}/retry",
                crate::paths::segment(commit_id)
            ),
            None,
            &[],
        )
        .await
        .map(drop)
    }
}
