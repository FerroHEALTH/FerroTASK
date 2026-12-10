// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Test support for the FerroTASK suites, taken as a path-only
//! dev-dependency so it never ships.
//!
//! [`containers`] starts PostgreSQL 19 and the reference CDR behind the
//! `FERROTASK_E2E` gate, each image pinned by digest and every database
//! reached over TLS with the server verified; [`object_store`] starts an
//! S3 object store with an object-lock bucket for the published-head sink;
//! [`tls`] makes the throwaway
//! certificate authority they serve under; [`pins`] reads the container
//! image rows of `docs/VERSIONS.md`; [`clock`] reads the clock sidecar that
//! fixes the instant and zone of a corpus case; [`terminology`] is the
//! fixture terminology adapter an evaluation test runs against with no
//! server; [`gdl2_corpus`] is the GDL2 corpus runner, and [`conformance`] the
//! pass lists it measures against (`docs/architecture.md` section 14). The
//! fixture CDR adapter (section 9.1) and the TP case runner join this crate
//! as modules of their own with the issues that build them.
//!
//! No specification governs the test topology: our own design, after
//! FerroPIX's and FerroBRIDGE's testkits.
#![doc(test(attr(deny(warnings))))]

pub mod clock;
pub mod conformance;
pub mod containers;
pub mod gdl2_corpus;
pub mod object_store;
pub mod pins;
pub mod terminology;
pub mod tls;
