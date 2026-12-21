// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The FerroTASK execution store on PostgreSQL 18 or newer.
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
//! chain, [`history`] appends to it and verifies it, [`clock`] reads the database clock, and [`transition`]
//! applies a task transition and its history record in one transaction.
//! [`moves`] keeps the proposals and holds of engine moves that wait for a
//! person, each step with its history records in the caller's transaction.
//! [`commit`] keeps the engine's commit points from intent to outcome.
//! [`dispatch`] records each dispatch with the sender its callbacks must
//! come from, and applies a callback to the open dispatch its correlation
//! id names, and [`dispatch_due`] marks each task due to be dispatched.
//! [`scope`] keeps the execution scopes and disarms what a left scope
//! holds, and [`timer`] arms and fires durable timers exactly once.
//! [`artefact`] admits a new use of an artefact by its approval state,
//! retires it and finds the A2b grant that may act on it, and [`execution`]
//! keeps the execution records of a work plan execution and moves a
//! patient to a new definition version, [`executor`] runs the phases
//! of an execution over them, [`populate`] reads an external variable
//! through its populating call and stores it, and [`reread`] reads a
//! watched variable again when a change or its currency makes it due. [`deployment`] reads whether an artefact may be deployed and
//! writes each deployment version. [`feed`] keeps FerroTASK's own position
//! on the CDR's change feed and applies the events up to it, and [`poll`]
//! its position on the AQL poll with the templates the poll reads. [`retention`] purges the history rows past the periods of the
//! `retention` runtime setting, [`reevaluation`] the marks of the subjects
//! whose deployed modules are due to be evaluated again for their A2b outputs, and [`hook`] keeps the cards and
//! suggestions each CDS Hooks call issued beside its decision record. [`journal`] writes a control-plane change's
//! signed outbox entry in the change's own transaction, [`settings`] keeps
//! the runtime settings rows, [`halt`] the halt switches of a recall,
//! [`privacy`] the privacy role's journal entries, [`sink`] is the
//! append-only published-head sink outside the database, [`anchor`] is the
//! signer role's anchors and head checkpoints over the [`merkle`] tree
//! hash, [`restore`] its restore epochs and their lost-instance records
//! after a restore, and [`verify`] checks the chains, the anchors and the published
//! heads against each other. [`allocation`] writes a claim, release,
//! assignment or lapse with the timer that lapses an inactive claim, and
//! [`worklist`] reads the open tasks the worklist offers. [`queue`]
//! counts the work queues the operator console shows, and [`audit`] reads
//! the journal's entries as its audit of operator actions.
//!
//! No specification governs the store: our own design.

pub mod acknowledge;
pub mod advance;
pub mod allocation;
pub mod anchor;
pub mod appointment;
pub mod approval;
pub mod arming;
pub mod artefact;
pub mod audit;
pub mod chain;
pub mod change_set;
pub mod choice;
pub mod clock;
pub mod codes;
pub mod commit;
pub mod contest;
pub mod control;
pub mod daily;
pub mod decision;
pub mod deployment;
pub mod dispatch;
pub mod dispatch_due;
pub mod done;
pub mod erasure;
pub mod erasure_replay;
pub mod event_subscription;
pub mod execution;
pub mod executor;
pub mod feed;
pub mod halt;
pub mod history;
pub mod hook;
pub mod journal;
pub mod keys;
pub mod library;
pub mod lifecycle;
pub mod merkle;
pub mod moves;
pub mod page;
pub mod poll;
pub mod populate;
pub mod privacy;
pub mod queue;
pub mod rearm;
pub mod rebuild;
pub mod reconcile;
pub mod recovery;
mod recreate;
pub mod reevaluation;
pub mod replay;
pub mod reread;
pub mod restore;
pub mod retention;
pub mod scope;
pub mod seal;
pub mod settings;
pub mod signed_time;
pub mod sink;
pub mod store;
pub mod subject;
pub mod timer;
pub mod timing;
pub mod transition;
pub mod transport;
pub mod unit;
pub mod upload;
pub mod user_mapping;
pub mod verify;
pub mod wake;
pub mod watch;
pub mod worklist;
