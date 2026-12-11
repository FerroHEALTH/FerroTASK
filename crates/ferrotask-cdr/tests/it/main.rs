// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR adapter's suite: one `wiremock` contract test per port operation
//! against the ITS-REST 1.1.0 shapes, the commit points, the typed failures,
//! the base URL read per call, the service identity's token, a person's
//! exchanged token, the CDR's declaration and the post-quantum handshake.

#[cfg(test)]
mod capability;
#[cfg(test)]
mod commit;
#[cfg(test)]
mod contract;
#[cfg(test)]
mod credentials;
#[cfg(test)]
mod errors;
#[cfg(test)]
mod existence;
#[cfg(test)]
mod feed;
#[cfg(test)]
mod location;
#[cfg(test)]
mod onward;
#[cfg(test)]
mod post_quantum;
#[cfg(test)]
mod support;
