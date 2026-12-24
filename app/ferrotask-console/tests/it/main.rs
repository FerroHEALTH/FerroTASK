// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's integration tests: the app driven in-process against a
//! `wiremock` OpenID Provider and FerroTASK server.

#[cfg(test)]
mod boundary;
#[cfg(test)]
mod definition;
mod definitions;
#[cfg(test)]
mod executions;
#[cfg(test)]
mod log;
#[cfg(test)]
mod overview;
#[cfg(test)]
mod preferences;
#[cfg(test)]
mod privacy;
#[cfg(test)]
mod queues;
#[cfg(test)]
mod served;
#[cfg(test)]
mod sign_in;
#[cfg(test)]
mod stub;
#[cfg(test)]
mod support;
