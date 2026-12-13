// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The unattended act and contest routes on the CDS binding (CDS 3.0.0
//! draft master14, "Resources" and rule C11; `docs/architecture.md`
//! sections 10.2 and 11.1; GDPR Art 22(3)).
//!
//! Every `UNATTENDED_ACT_RECORD` of an EHR is readable at
//! `/unattended_act/{uid}` by a caller who reads that EHR, and listed by
//! `GET /unattended_act?ehr_id=`.
//! An act's `uid` is `<decision record uid>::<output>`, one act per output
//! of a decision record: our own design, since master10 gives an act no
//! identifier. A privacy officer records the data subject's point of view
//! with `POST …/contest`, and a reviewer gives the outcome with `POST
//! …/contest/{cid}/review` under `If-Match` with the contest's tag.

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::response::Response;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_store::contest::{ContestError, Outcome, Output};
use ferrotask_store::decision;
use ferrotask_store::subject;
use http::HeaderMap;
use openehr_cds::draft::cds_3_0::result::unattended_act_kind::UnattendedActKind;
use openehr_cds::draft::cds_3_0::result::unattended_act_record::UnattendedActRecord;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, cds, proc};
use crate::api::{Api, Principal, Shared};
use crate::contest::Refusal;

/// The separator of an act's `uid`.
const SEPARATOR: &str = "::";

/// One unattended act, with its `uid`.
#[derive(Debug, Serialize)]
struct Act {
    uid: String,
    #[serde(flatten)]
    record: UnattendedActRecord,
}

/// The `CONTEST` body (master14).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Contest {
    #[serde(rename = "_type", default)]
    _type: Option<String>,
    point_of_view: String,
}

/// The `CONTEST_REVIEW` body (master14).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    #[serde(rename = "_type", default)]
    _type: Option<String>,
    outcome: DvCodedText,
    #[serde(default)]
    comment: Option<String>,
}

/// A contest, as the route answers it.
#[derive(Debug, Serialize)]
struct Contested {
    #[serde(rename = "_type")]
    kind: &'static str,
    uid: String,
    point_of_view: String,
    recorded_by: String,
}

/// The identifier body of a created contest or review.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// `GET /unattended_act?ehr_id=`: every unattended act of the EHR the
/// caller reads, in the order they were recorded.
///
/// # Errors
///
/// `B-REQUEST` for a query that names no `ehr_id` or another parameter,
/// `B-NOT-FOUND` for an EHR the caller does not read, `B-CDR` when the CDR
/// does not answer the access check, and `B-UNAVAILABLE`.
pub async fn list(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let mut ehr_id = None;
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        if name != "ehr_id" {
            return Err(ApiError::new(
                cds::REQUEST,
                format!("the list takes no parameter {name}"),
            ));
        }
        ehr_id = Some(value.into_owned());
    }
    let ehr_id =
        ehr_id.ok_or_else(|| ApiError::new(cds::REQUEST, "the list names its EHR in ehr_id"))?;
    let acts = acts(&api, &principal, &ehr_id).await?;
    Ok(binding::read(&acts, None))
}

/// `GET /unattended_act/{uid}`: one unattended act.
///
/// # Errors
///
/// `B-NOT-FOUND` for an act the caller does not read or that does not
/// exist, `B-CDR` and `B-UNAVAILABLE`.
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(uid): Path<String>,
) -> Result<Response, ApiError> {
    let act = one(&api, &principal, &uid).await?;
    Ok(binding::read(&act, None))
}

/// `POST /unattended_act/{uid}/contest`: records the data
/// subject's point of view on the act (section 10.2).
///
/// # Errors
///
/// `B-REQUEST` for a body that does not read, `B-FORBIDDEN` for a caller
/// who is no privacy officer, `B-NOT-FOUND` for an act the caller does not
/// read, `B-STATE` for an act contested already, and `B-UNAVAILABLE`.
pub async fn contest(
    api: Shared,
    principal: Principal,
    Path(uid): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers).map_err(ApiError::in_cds)?;
    let body: Contest = binding::json(&body).map_err(ApiError::in_cds)?;
    let act = one(&api, &principal, &uid).await?;
    let (decision, output) = owner(&act)?;
    let now = crate::api::proposal_ops::now(&api).await?;
    let contested = api
        .operations()
        .map_err(ApiError::in_cds)?
        .contests
        .contest(
            &principal.person,
            decision,
            output,
            &body.point_of_view,
            &now,
        )
        .await
        .map_err(|refused| refusal(&refused))?;
    let cid = contested.contest.to_string();
    Ok(Created {
        location: format!("/unattended_act/{uid}/contest/{cid}"),
        tag: Some(Tag::new(&cid, OPEN)),
        identifier: Identifier { uid: cid.clone() },
        representation: Contested {
            kind: "CONTEST",
            uid: cid,
            point_of_view: body.point_of_view,
            recorded_by: principal.person.subject().to_owned(),
        },
    }
    .answer(Prefer::of(&headers)))
}

/// `POST /unattended_act/{uid}/contest/{cid}/review`: the
/// reviewer's outcome on the contest `cid`, under `If-Match` with the
/// contest's tag.
///
/// # Errors
///
/// `B-IF-MATCH` without `If-Match`, `B-STALE` for another tag, `B-REQUEST`
/// for a body that does not read or an outcome of no known code,
/// `B-FORBIDDEN` for a caller who does not hold the reviewing role,
/// `B-NOT-FOUND`, `B-STATE` for a contest reviewed already or an outcome
/// its output does not admit, and `B-UNAVAILABLE`.
pub async fn review(
    api: Shared,
    principal: Principal,
    Path((uid, cid)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers).map_err(ApiError::in_cds)?;
    Tag::new(&cid, OPEN)
        .check(&headers)
        .map_err(ApiError::in_cds)?;
    let body: Review = binding::json(&body).map_err(ApiError::in_cds)?;
    one(&api, &principal, &uid).await?;
    let contest = Uuid::try_parse(&cid)
        .map_err(|_unread| ApiError::new(cds::NOT_FOUND, "no such contest is readable"))?;
    let outcome = match body.outcome.defining_code.code_string.as_str() {
        "upheld" => Outcome::Upheld,
        "rejected" => Outcome::Rejected,
        "superseded" => Outcome::Superseded(body.comment.clone().unwrap_or_default()),
        _ => {
            return Err(ApiError::new(
                cds::REQUEST,
                "the outcome is upheld, rejected or superseded",
            ));
        }
    };
    let reason = body.comment.unwrap_or_default();
    let sequence = api
        .operations()
        .map_err(ApiError::in_cds)?
        .contests
        .review(&principal.person, contest, &outcome, &reason)
        .await
        .map_err(|refused| refusal(&refused))?;
    Ok(Created {
        location: format!("/unattended_act/{uid}/contest/{cid}/review"),
        tag: None,
        identifier: Identifier {
            uid: sequence.to_string(),
        },
        representation: Identifier {
            uid: sequence.to_string(),
        },
    }
    .answer(Prefer::of(&headers)))
}

/// The version part of an open contest's entity tag, which a review
/// names in `If-Match`.
const OPEN: &str = "open";

/// Every act of the EHR `ehr_id` `principal` reads.
async fn acts(api: &Api, principal: &Principal, ehr_id: &str) -> Result<Vec<Act>, ApiError> {
    let ehr = ferrotask_engine::cdr::EhrId::new(ehr_id);
    if !principal
        .cdr
        .reads_ehr(&ehr)
        .await
        .map_err(|error| ApiError::cdr(&error).in_cds())?
    {
        return Err(ApiError::new(cds::NOT_FOUND, NOT_FOUND));
    }
    let Some(key) = subject::existing(api.store.pool(), ehr_id, &api.lookup, &api.kek)
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?
    else {
        return Ok(Vec::new());
    };
    let opened = decision::acts(api.store.pool(), &key)
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let mut acts = Vec::with_capacity(opened.len());
    let mut modules = std::collections::BTreeMap::new();
    for act in opened {
        let record: UnattendedActRecord =
            serde_json::from_slice(&act.body).map_err(|error| ApiError::store(&error).in_cds())?;
        if let std::collections::btree_map::Entry::Vacant(slot) = modules.entry(act.decision) {
            slot.insert(module_of(api, &key, act.decision).await?);
        }
        let covered = modules
            .get(&act.decision)
            .is_some_and(|module| principal.authorise(module, Some(ehr_id)).is_ok());
        if !covered {
            continue;
        }
        acts.push(Act {
            uid: format!("{}{SEPARATOR}{}", act.decision, record.output),
            record,
        });
    }
    Ok(acts)
}

/// The act `uid` `principal` reads, of the EHR its decision record's
/// result names.
async fn one(api: &Api, principal: &Principal, uid: &str) -> Result<Act, ApiError> {
    let unknown = || ApiError::new(cds::NOT_FOUND, NOT_FOUND);
    let decision = uid
        .split_once(SEPARATOR)
        .and_then(|(decision, _)| Uuid::try_parse(decision).ok())
        .ok_or_else(unknown)?;
    let body = decision::open(api.store.pool(), decision, &api.kek)
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?
        .ok_or_else(unknown)?;
    let result: openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult =
        serde_json::from_slice(&body).map_err(|error| ApiError::store(&error).in_cds())?;
    acts(api, principal, result.subject.value())
        .await?
        .into_iter()
        .find(|act| act.uid == uid)
        .ok_or_else(|| ApiError::new(cds::NOT_FOUND, NOT_FOUND))
}

/// The complete identifier of the module the decision record `decision`
/// evaluated, which an `evaluation-` scope names (master14,
/// "Authorisation").
async fn module_of(
    api: &Api,
    key: &ferrotask_store::seal::SubjectKey,
    decision: Uuid,
) -> Result<String, ApiError> {
    let body = decision::read(api.store.pool(), key, decision)
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let result: openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult =
        serde_json::from_slice(&body).map_err(|error| ApiError::store(&error).in_cds())?;
    Ok(result.module.value)
}

/// The decision record and the output kind an act contests.
fn owner(act: &Act) -> Result<(Uuid, Output), ApiError> {
    let decision = act
        .uid
        .split_once(SEPARATOR)
        .and_then(|(decision, _)| Uuid::try_parse(decision).ok())
        .ok_or_else(|| ApiError::new(cds::NOT_FOUND, NOT_FOUND))?;
    let output = match act.record.kind {
        UnattendedActKind::Apply => Output::WorklistPriority,
        UnattendedActKind::Commit => Output::Score,
        UnattendedActKind::Other(_) => {
            return Err(
                ApiError::new(proc::STATE, "the act is of no kind a contest names").in_cds(),
            );
        }
    };
    Ok((decision, output))
}

/// The text of the refusal of an unknown or unreadable act.
const NOT_FOUND: &str = "no such unattended act is readable";

/// The refusal that answers a contest step's refusal.
fn refusal(refused: &Refusal) -> ApiError {
    let message = refused.to_string();
    match refused {
        Refusal::Forbidden => ApiError::new(proc::FORBIDDEN, message).in_cds(),
        Refusal::NoStatement | Refusal::NoReason => ApiError::new(cds::REQUEST, message),
        Refusal::Store(
            ContestError::UnknownDecision | ContestError::UnknownContest | ContestError::Erased,
        ) => ApiError::new(cds::NOT_FOUND, NOT_FOUND),
        Refusal::Store(
            ContestError::NoPriority
            | ContestError::Contested
            | ContestError::Reviewed
            | ContestError::Unfitting { .. },
        ) => ApiError::new(proc::STATE, message).in_cds(),
        Refusal::SafeMode
        | Refusal::SinkUnavailable
        | Refusal::Unrecorded(_)
        | Refusal::Store(_) => ApiError::new(cds::UNAVAILABLE, message),
    }
}
