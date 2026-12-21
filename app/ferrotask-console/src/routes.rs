// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's routes. A path holds no patient identifier, so no request
//! line, span or log line carries one (`docs/architecture.md` section 12).

use ferrohealth_session::paths::{CALLBACK, LAUNCH, LOGIN, LOGOUT, SESSION};
use ferrohealth_session::routes::{callback, launch, login, logout, watch};
use http::Method;
use laravel::routing::Router;

use crate::http::handlers::{
    auth, definitions, errors, executions, help, overview, preferences, queues,
};
use crate::http::middleware::signed_in::signed_in;
use crate::sign_in::{ConsolePages, EXPIRED, SIGN_IN, SIGNED_OUT};

/// The `web` routes: the sign-in, the pages behind a live session, and the
/// fallback that answers every other path with the not-found page.
pub fn web(route: &mut Router) {
    route.get(LOGIN, login::<ConsolePages>);
    route.get(LAUNCH, launch::<ConsolePages>);
    route.get(CALLBACK, callback::<ConsolePages>);
    route.post(LOGOUT, logout::<ConsolePages>);
    route.on(&[Method::GET, Method::POST], SESSION, watch::<ConsolePages>);
    route.get(SIGN_IN, auth::sign_in);
    route.get(SIGNED_OUT, auth::ended);
    route.get(EXPIRED, auth::ended);
    route.put("/language", preferences::language);
    route.middleware(signed_in).group(|route| {
        route.get("/", overview::show);
        route.get("/preferences", preferences::show);
        route.put("/preferences", preferences::update);
        route.get("/help", help::show);
        route.get("/definitions/{tab?}", definitions::index);
        route.get("/definition/{id}/{tab?}", definitions::show);
        route.get("/executions", executions::index);
        route.get("/executions/{uid}", executions::show);
        route.get("/executions/{uid}/history", executions::history);
        route.get("/executions/{uid}/records/{tab?}", executions::records);
        route.get("/queues/{tab?}", queues::index);
        route.post("/queues/retry", queues::retry);
        route.post("/queues/held", queues::decide);
    });
    route.fallback(errors::not_found);
}
