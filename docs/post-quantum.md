<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Post-quantum inventory

This page lists every cryptographic use FerroTASK has built, the algorithm
each uses, and whether it resists a cryptographically relevant quantum
computer. The design it follows is `docs/architecture.md` section 26 (owner
decision 17). The machine-readable copy is `conformance/post-quantum.tsv`:
after its `#` comment lines, a header and one row per use with five
tab-separated columns: `use`, `algorithm`, `safe` (`yes` or `no`),
`pq_standard` (the standard that defines the post-quantum form, `no
standard yet`, or, for a use whose algorithm another party fixes, whose
choice it is) and `location`, which names the code and, for a `yes` row,
the test that shows it. Every change that adds, removes or changes a
cryptographic use updates the file in the same pull request, and
`scripts/checks/conformance.sh --update` rewrites the table below and the
README badge from it through the family's shared badge helper. CI runs
`--check`, which fails when the table, the badge or a file a location
names disagrees with the tree.

## The sources

- **NIST IR 8547 (final):** ECDSA, EdDSA and RSA signatures (§4.1.1) and
  elliptic-curve and finite-field key establishment (§4.1.2) are deprecated
  after 2030 and disallowed after 2035. Symmetric primitives with at least
  128 bits of classical security stay (§4.1.3): AES-256 is Category 5, and
  SHA-256 is Category 2 for collisions and 5 for preimages.
- **RFC 10024:** the TLS 1.3 hybrid key agreement X25519MLKEM768 (codepoint
  0x11EC), ML-KEM-768 (FIPS 203) combined with X25519.
- **RFC 9980:** the composite ML-DSA-65+Ed25519 for OpenPGP, public-key
  algorithm ID 30. **RFC 9964:** ML-DSA for JOSE. **RFC 9881:** ML-DSA in
  X.509.

A row is `safe` when every key it depends on is established or verified by
a post-quantum or hybrid mechanism, or when it is a symmetric primitive at
128 bits or more. The badge counts the safe rows of the rows whose
post-quantum form a standard defines; none of FerroTASK's rows lacks one.

## What FerroTASK does

The listener comes from `ferrohealth-server` 0.17, which offers
X25519MLKEM768 first in the TLS 1.3 key exchange, then X25519, P-256 and
P-384 for a peer without it. The binary starts through its `run::Run`,
which installs that provider as the rustls process default before the job
runs, so the terminology
client and the object-lock sink, both over `reqwest`, take the same order,
and the OTLP export's client takes the provider directly. `sqlx` builds the
store's client from the aws-lc-rs default provider, which also offers
X25519MLKEM768 first. `deny.toml` bans `openssl`, `openssl-sys` and `native-tls`, so no
crate can bring a second TLS library with another order. `ring` stays in the
lock file: the test harness's `testcontainers` turns on rustls's ring
provider for its container client, and `quinn-proto`, reqwest's HTTP/3 path,
lists it though no build enables it; the server's normal build holds no
`ring` node. The test
`every_client_takes_the_aws_lc_rs_provider_with_x25519mlkem768_first` holds
each provider's order.

The server side of a handshake picks the group. A rustls server from
0.23.49 on picks by `NamedGroup::rank`, whatever order the client lists: a
post-quantum group first, then P-384, P-521 and X448, then X25519 and
P-256, in TLS 1.2 as in TLS 1.3. So the listener agrees on X25519MLKEM768
with every client that offers it, and FerroTASK's clients agree on
X25519MLKEM768 with every peer that supports it. With a peer that lacks
the hybrid, the classical group is the peer's choice: P-384 from a rustls
peer that supports it, which is no weaker than X25519.

The listener agrees on X25519MLKEM768 with a client that offers it and on
X25519 with a client that offers only X25519. The terminology client, the
OTLP export, the object-lock sink and the CDR client each offer
X25519MLKEM768, X25519, P-256 and P-384 in that order, recorded from their
`ClientHello`, and agree on X25519MLKEM768 with a peer that offers it and
on P-384 with a classical rustls peer that offers P-384 beside X25519. The
tests run against the family's test peer and probe,
`ferrohealth_server::test_peer` in `ferrohealth-server` 0.17.2:
`the_listener_agrees_on_x25519mlkem768_and_still_on_x25519` probes the
running binary's listener, and
`the_terminology_client_prefers_x25519mlkem768_and_falls_back_to_a_classical_group`
and `the_otlp_export_prefers_x25519mlkem768_and_falls_back_to_a_classical_group`
point each client at a peer that offers both groups and at a classical-only
one.

The execution store's
signed records, the user and client assertions, the access tokens and the
CDS client JWTs of section 26.4 join this table with the code that makes
or verifies them.

## PostgreSQL: set `ssl_groups` on your server

PostgreSQL decides the key-exchange group of the store's connection, and
its `ssl_groups` defaults to `X25519:prime256v1`, so a server left at the
default agrees on X25519 and the session is quantum-vulnerable. Set

```ini
ssl_groups = 'X25519MLKEM768:X25519:prime256v1'
```

on a server whose OpenSSL is 3.5 or later, which offers the hybrid group.
The testkit's PostgreSQL and `compose.yaml` do, on the pinned `postgres:19.0`
image with OpenSSL 3.5, and `the_store_connection_agrees_on_x25519mlkem768`
shows the store's client agreeing on X25519MLKEM768 with it and a
classical-only client on X25519.

## The uses FerroTASK does not choose

- **The PostgreSQL group,** as above: the operator's server decides it.
- **TLS certificate authentication** is post-quantum where the operator's
  certificates are ML-DSA (RFC 9881); with ECDSA, RSA or Ed25519
  certificates it authenticates with those.
- **Release attestations.** Sigstore's signer makes an ephemeral ECDSA
  P-256 key for each attestation.

## The inventory

<!-- post-quantum table -->
| Use | Algorithm | Safe | Post-quantum standard | Location |
|---|---|---|---|---|
| TLS 1.3 key exchange of the API and health listener | X25519MLKEM768 with a client that offers it; with one that does not, the classical group rustls 0.23.49 ranks highest of those both sides support: P-384, then X25519 or P-256 | yes | RFC 10024 | `ferrohealth-server tls, app/ferrotask-server/src/serve/mod.rs, app/ferrotask-server/tests/it/post_quantum.rs (the_listener_agrees_on_x25519mlkem768_and_still_on_x25519, every_client_takes_the_aws_lc_rs_provider_with_x25519mlkem768_first)` |
| TLS 1.3 key exchange of the terminology client (ferrobridge-term over reqwest) | X25519MLKEM768 offered first, then X25519, P-256 and P-384; a peer without the hybrid chooses among those, a rustls 0.23.49 server by its rank, P-384 first (ferrohealth-server tls::provider, the process default run::Run installs) | yes | RFC 10024 | `app/ferrotask-server/src/lib.rs (RUN), app/ferrotask-server/src/terminology.rs, app/ferrotask-server/tests/it/post_quantum.rs (the_terminology_client_prefers_x25519mlkem768_and_falls_back_to_a_classical_group, every_client_takes_the_aws_lc_rs_provider_with_x25519mlkem768_first)` |
| TLS 1.3 key exchange of the CDR client (openehr-its over reqwest) | X25519MLKEM768 offered first, then X25519, P-256 and P-384; a peer without the hybrid chooses among those, a rustls 0.23.49 server by its rank, P-384 first | yes | RFC 10024 | `crates/ferrotask-cdr/src/adapter/mod.rs (client_tls), crates/ferrotask-cdr/tests/it/post_quantum.rs (the_cdr_client_prefers_x25519mlkem768_and_falls_back_to_x25519)` |
| TLS 1.3 key exchange of the OTLP export | X25519MLKEM768 offered first, then X25519, P-256 and P-384; a peer without the hybrid chooses among those, a rustls 0.23.49 server by its rank, P-384 first | yes | RFC 10024 | `ferrohealth-server tls_client, ferrohealth-telemetry otlp, app/ferrotask-server/src/lib.rs, app/ferrotask-server/tests/it/post_quantum.rs (the_otlp_export_prefers_x25519mlkem768_and_falls_back_to_a_classical_group, every_client_takes_the_aws_lc_rs_provider_with_x25519mlkem768_first)` |
| TLS 1.3 key exchange of the published-head sink as an object store (reqwest) | X25519MLKEM768 offered first, then X25519, P-256 and P-384; a peer without the hybrid chooses among those, a rustls 0.23.49 server by its rank, P-384 first (ferrohealth-server tls::provider, the process default run::Run installs) | yes | RFC 10024 | `app/ferrotask-server/src/lib.rs (RUN), crates/ferrotask-store/src/sink/object_lock.rs, app/ferrotask-server/tests/it/post_quantum.rs (the_object_lock_sink_prefers_x25519mlkem768_and_falls_back_to_a_classical_group, every_client_takes_the_aws_lc_rs_provider_with_x25519mlkem768_first)` |
| TLS 1.3 key exchange of the PostgreSQL connection with a server whose ssl_groups lists X25519MLKEM768, as the testkit's and compose.yaml's do | X25519MLKEM768 (the aws-lc-rs default provider on the client, which offers it first; ssl_groups X25519MLKEM768:X25519:prime256v1 over OpenSSL 3.5 on the server) | yes | RFC 10024 | `crates/ferrotask-store/Cargo.toml (sqlx tls-rustls-aws-lc-rs), tools/ferrotask-testkit/src/containers/mod.rs (TLS_ENTRYPOINT), compose.yaml, app/ferrotask-server/tests/it/post_quantum.rs (the_store_connection_agrees_on_x25519mlkem768)` |
| TLS 1.3 key exchange of the PostgreSQL connection with a server left at its default ssl_groups | X25519 | no | the operator's: PostgreSQL's ssl_groups defaults to X25519:prime256v1, so the server agrees on X25519 until the operator lists X25519MLKEM768 and links OpenSSL 3.5 or later | `compose.yaml, docs/post-quantum.md` |
| TLS 1.3 server certificate authentication of the listener by an ML-DSA certificate | ML-DSA-44, ML-DSA-65 or ML-DSA-87 | yes | RFC 9881 | `ferrohealth-server tls (its ML-DSA listener and client tests)` |
| TLS server and client certificate authentication by any other certificate | ECDSA, RSA or Ed25519, as the operator's certificates hold | no | the operator's: the certificates it configures under [server.tls] and the peers' it reaches | `ferrohealth-server tls, ferrohealth-server tls_client` |
| TLS record protection | AES-128-GCM, AES-256-GCM, ChaCha20-Poly1305 | yes | NIST IR 8547 4.1.3 | `ferrohealth-server tls` |
| Control-plane journal entries, fork records, segment anchors and state checkpoints, signed by each role and verified on replay | ML-DSA-65+Ed25519 composite (RFC 9980 algorithm ID 30), OpenPGP v6 | yes | RFC 9980 | `crates/ferrotask-store/src/journal/mod.rs, crates/ferrotask-store/src/journal/replay.rs, app/ferrotask-server/src/config/keys.rs, crates/ferrotask-store/tests/it/journal_sink/replay.rs (a_replay_applies_the_window_refuses_another_roles_key_and_a_classical_signature)` |
| Signatures of the history anchors, head checkpoints, restore epochs and lost-instance records, and their verification | OpenPGP v6 detached signatures by ML-DSA-65+Ed25519 (RFC 9980 algorithm ID 30) over SHA-256; a classical key, certificate or signature refused | yes | RFC 9980 | `crates/ferrotask-store/src/anchor/mod.rs, crates/ferrotask-store/src/restore/mod.rs, crates/ferrotask-store/src/verify/chains.rs, crates/ferrotask-store/src/verify/heads.rs, app/ferrotask-server/src/config/keys.rs, app/ferrotask-server/tests/it/anchor_keys.rs (a_classical_anchor_key_is_refused, a_classical_signature_does_not_verify), crates/ferrotask-store/tests/it/restore/mod.rs (a_fork_at_an_epoch_whose_signature_does_not_verify_is_refused)` |
| Signatures of published work plans, task definitions and decision modules, made by ferrotask artefact sign and verified at load under [[keys.artefact_trust]] | OpenPGP v6 detached signatures by ML-DSA-65+Ed25519 (RFC 9980 algorithm ID 30), or a JWS by ML-DSA-44, ML-DSA-65 or ML-DSA-87 (RFC 9964); a classical key or certificate refused | yes | RFC 9980, RFC 9964 | `app/ferrotask-server/src/publication.rs, crates/ferrotask-cds/src/trust.rs, app/ferrotask-server/tests/it/publication/signing.rs (a_decision_module_signed_with_either_format_loads_as_published), app/ferrotask-server/tests/it/publication/keys.rs (a_classical_jws_key_is_refused)` |
| Per-EHR keys sealing every subject identifier, value snapshot and contest statement | AES-256-GCM under 256-bit keys, each key, key id and 96-bit nonce drawn from the operating system's random source | yes | NIST IR 8547 4.1.3 | `crates/ferrotask-store/src/seal/mod.rs (a_sealed_value_opens_under_its_key_and_column_only, a_value_sealed_by_the_aes_gcm_0_10_build_still_opens, every_seal_draws_a_fresh_nonce_and_every_key_a_fresh_id)` |
| Wrapping of the per-EHR keys under the key-encryption key | AES-256 key wrap with padding (RFC 5649) through ferrohealth-secret key_wrap::LocalKeyWrap, over the key id followed by the key, under a 256-bit key-encryption key | yes | NIST IR 8547 4.1.3 | `ferrohealth-secret key_wrap, crates/ferrotask-store/src/seal/mod.rs (a_wrapped_key_unwraps_under_its_key_id_only, a_wrapped_key_has_its_pinned_rfc_5649_form_and_unwraps_from_it, a_key_wrapped_under_one_key_encryption_key_does_not_unwrap_under_another)` |
| EHR index that finds an EHR's key | HMAC-SHA-256 under lookup keys of 256 bits | yes | NIST IR 8547 4.1.3 | `crates/ferrotask-store/src/seal/mod.rs (an_ehr_is_indexed_under_every_retained_lookup_key, a_key_shorter_than_256_bits_is_refused)` |
| Record uids each executor step mints | HMAC-SHA-256 in counter mode (NIST SP 800-108r1) under a 256-bit seed drawn from the operating system's random source | yes | NIST IR 8547 4.1.3 | `crates/ferrotask-store/src/seal/mod.rs (an_id_source_mints_distinct_version_4_ids_and_another_seed_others), crates/ferrotask-store/src/executor.rs` |
| Release provenance and SBOM attestations | Sigstore attestation (ECDSA P-256) | no | Sigstore's: its signer makes an ephemeral ECDSA P-256 key (sigstore-js, packages/sign/src/signer/fulcio/ephemeral.ts) | `.github/workflows/release-build.yml, .github/workflows/release-image.yml` |
<!-- end of the post-quantum table -->
