// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Test support for the FerroTASK suites, taken as a path-only
//! dev-dependency so it never ships.
//!
//! [`containers`] starts PostgreSQL (19, or 18 when chosen) and the reference CDR behind the
//! `FERROTASK_E2E` gate, each image pinned by digest and every database
//! reached over TLS with the server verified; [`object_store`] starts an
//! S3 object store with an object-lock bucket for the published-head sink;
//! [`tls`] makes the throwaway
//! certificate authority they serve under; [`pins`] reads the container
//! image rows of `docs/VERSIONS.md`; [`clock`] reads the clock sidecar that
//! fixes the instant and zone of a corpus case; [`seed`] uploads FerroTASK's
//! own template to a started reference CDR and fills it with EHRs and
//! compositions over ITS-REST, the seeded CDR every end-to-end and scale
//! suite shares; [`standby`] starts a store primary with a streaming
//! standby behind one address and promotes the standby; [`cdr`] is the fixture CDR adapter, the CDR port answered from
//! files (`docs/architecture.md` section 9.1), [`systems`] the fixture
//! system caller a `SYSTEM_CALL` is made through, and [`issuer`] the issuer an
//! authenticated reference CDR trusts. [`pass_list`] holds a conformance
//! corpus (section 14) to its committed pass list, for the TP and CDS
//! corpora alike. [`statements`] counts a role's SQL statements and holds
//! them to the committed ceilings of the perf gate's count gates, and
//! [`timed`] admits the timed gates of the perf lane and reads their p99.
//! [`signer`] publishes a test artefact under a key generated for the case,
//! and [`module`] is the decision module over the seed's notes it signs.
//!
//! No specification governs the test topology: our own design, after
//! FerroPIX's and FerroBRIDGE's testkits.
#![doc(test(attr(deny(warnings))))]

pub mod cdr;
pub mod clock;
pub mod containers;
pub mod issuer;
pub mod module;
pub mod object_store;
pub mod pass_list;
pub mod pins;
pub mod seed;
pub mod signer;
pub mod standby;
pub mod statements;
pub mod systems;
pub mod timed;
pub mod tls;
