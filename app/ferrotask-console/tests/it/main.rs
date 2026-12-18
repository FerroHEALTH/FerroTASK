// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's integration tests: its crate boundary and its pages, each
//! drawn through the router against a `wiremock` FerroTASK server with an
//! operator signed in through a `wiremock` OpenID Provider.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod approvals;
#[cfg(test)]
mod authoring;
#[cfg(test)]
mod authoring_constructs;
#[cfg(test)]
mod authoring_coverage;
#[cfg(test)]
mod authoring_kinds;
#[cfg(test)]
mod boundary;
#[cfg(test)]
mod browser;
#[cfg(test)]
mod client_authentication;
#[cfg(test)]
mod compare;
#[cfg(test)]
mod definition_page;
#[cfg(test)]
mod definitions;
#[cfg(test)]
mod deployments;
#[cfg(test)]
mod executions;
#[cfg(test)]
mod governance;
#[cfg(test)]
mod halts;
#[cfg(test)]
mod instances;
#[cfg(test)]
mod journeys;
#[cfg(test)]
mod launch;
#[cfg(test)]
mod leakage;
#[cfg(test)]
mod lifecycle;
#[cfg(test)]
mod malformed;
#[cfg(test)]
mod plan_graph;
mod queues;
#[cfg(test)]
mod retirement;
#[cfg(test)]
mod roles;
#[cfg(test)]
mod screens;
#[cfg(test)]
mod screenshots;
#[cfg(test)]
mod seed;
#[cfg(test)]
mod settings;
#[cfg(test)]
mod sorting;
#[cfg(test)]
mod support;
#[cfg(test)]
mod task_definitions;
#[cfg(test)]
mod theme;
