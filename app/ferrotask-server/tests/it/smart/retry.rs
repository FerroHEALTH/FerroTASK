// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The guard of the retry now of a commit pending point: `admin-operator.u`
//! and the operator role (`docs/architecture.md` sections 11.5 and 25.8).

use ferrotask_operator_api::settings::schema::Roles;
use http::StatusCode;

use super::{ml_dsa, serve, token};

/// The retry of a commit pending point, by an id invented for the case.
const RETRY: &str =
    "/ferrotask/rest/openehr/v1/pending_commit/0b5a6f1e-7c2d-4e8a-9f10-3c4d5e6f7a8b/retry";

#[tokio::test]
async fn a_retry_now_needs_admin_operator_update_and_the_operator_role() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    api.claims.set(Roles {
        operator: Some(String::from("ward-operator")),
        clinical_approver: Some(String::from("ward-approver")),
        ..Roles::default()
    });
    let operator = token(
        &key,
        "operator-1",
        "user/admin-operator.u",
        &["ward-operator"],
    );
    let response = api.post(RETRY, Some(&operator)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "operator-1 operator");
    for (scope, roles, why) in [
        (
            "user/admin-operator.u",
            &[][..],
            "the scope without the operator role",
        ),
        (
            "user/admin-operator.u",
            &["ferrotask-admin"][..],
            "an administrator is no operator",
        ),
        (
            "user/admin-operator.u",
            &["ward-approver"][..],
            "a clinical approver is no operator",
        ),
        (
            "user/admin-operator.rs",
            &["ward-operator"][..],
            "the operator's reads retry nothing",
        ),
        (
            "user/admin-halt.cruds",
            &["ward-operator"][..],
            "another area grants nothing",
        ),
    ] {
        let refused = token(&key, "operator-1", scope, roles);
        assert_eq!(
            api.post(RETRY, Some(&refused)).await.status(),
            StatusCode::FORBIDDEN,
            "{why}"
        );
    }
    assert_eq!(
        api.post(RETRY, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
}
