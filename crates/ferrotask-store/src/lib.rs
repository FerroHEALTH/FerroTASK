// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The FerroTASK execution store on PostgreSQL 19.
//!
//! Every connection runs over TLS 1.3 with the server's certificate and host
//! name verified: [`transport::StoreOptions`] accepts only a
//! `sslmode=verify-full` URL, and [`store::Store`] refuses each connection
//! whose session the server does not report as TLS 1.3. The schema is a
//! small set of per-purpose migration files, applied under PostgreSQL's
//! advisory lock by [`store::migrate`], that create the tables of the execution store, its
//! four database roles (application, signer, retention and privacy) with
//! their grants, and the row-level policies that hold the retention role to
//! anchored segments of the history. [`chain`] is the history's hash
//! chain, [`history`] appends to it and verifies it, and [`transition`]
//! applies a task transition and its history record in one transaction.
//! [`scope`] keeps the execution scopes and disarms what a left scope
//! holds, and [`timer`] arms and fires durable timers exactly once.
//! [`journal`] writes a control-plane change's signed outbox entry in the
//! change's own transaction, [`settings`] keeps the runtime settings rows,
//! and [`sink`] is the append-only published-head sink outside the database.
//!
//! No specification governs the store: our own design.

pub mod chain;
pub mod history;
pub mod journal;
pub mod scope;
pub mod settings;
pub mod sink;
pub mod store;
pub mod timer;
pub mod transition;
pub mod transport;
