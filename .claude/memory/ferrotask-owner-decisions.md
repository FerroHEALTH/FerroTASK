<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

---
name: ferrotask-owner-decisions
description: FerroTASK owner decisions 1 to 17 of 2026-12-09 plus the reuse, fork and review rules: generic engine, no AI, hosting, licence, examples, console without patient data, the full automation policy, spec defects implemented properly, no consultation reply, spec patches in our own repo, errata issues as the one record, dynamic runtime settings, no fork before the TP licence outcome, architecture review per milestone, reuse family crates, post-quantum safe from the start
metadata:
  type: project
---

Owner, 2026-12-09, on the FerroTASK regulatory study:
- **Generic engine.** FerroTASK runs guidelines and task plans the customer authors. Cadasto ships no clinical content and makes no medical claim, the MDCG 2019-11 §3.1 position that keeps the engine outside the MDR. Every README, doc and talk keeps to that intended purpose.
- **No AI.** FerroTASK contains no AI; rules are authored by people and executed deterministically, so the AI Act is out of scope (Recital 12).
- **Hosting** works as for every family product: customers self-host, and Cadasto may host it.
- **Licence** is BUSL-1.1, like the rest of the family.

**How to apply:** design FerroTASK and word its docs to these points; never add shipped clinical content or a medical claim without the owner. Related: [[product-scope]].

**Examples (owner, 2026-12-09):** FerroTASK ships example task plans and guidelines for development, testing and demos only, never for production or real-world clinical use. Each example is marked that way in its file and in the docs. Prefer borrowing them, vendored verbatim with a PROVENANCE.md each, from openly licensed sources: openEHR/gdl-guideline-models (Apache-2.0), the openEHR specification examples (keep their CC licence, never modify CC BY-ND text) and the openEHR Task Planning example archetypes (use only once their licence is confirmed).

**Viewer (owner, 2026-12-09, decision 8):** the viewer is an operator console with no patient data; clinicians see results in their own EHR through CDS Hooks cards and a worklist API, with an explanation endpoint by reference. This settles the EHDS question the study left open (`docs/architecture.md` section 12).

**Automation (owner, 2026-12-09, decision 9):** build the full product from the start ("we should not lower the scope"). The complete automation policy ships in the first releases, enforced in the engine by openEHR entry type and trigger (`docs/architecture.md` section 10):
- A0 bookkeeping, A1 logistics and A2a proposals are on by default.
- A2b (exactly the two actions the decision names: an unattended commit of a derived score, and reprioritising tasks from patient values) is implemented and shipped, off by default. Cancelling tasks and branching that removes tasks are on the never-list (review fix, #86). It runs only with a per-artefact grant tied to the content hash, from a clinical approver who is not the author, plus the deployment-wide switch `[automation] unattended_clinical = true`, and every use is recorded.
- The never-allowed list is refused in the engine whatever the configuration: unattended orders, cancellations, discharges and dose changes; commits under another identity or an anonymous or shared account; completion by timeout; overwriting, amending or deleting a human-authored entry; pre-approved grants; hiding an output from the explanation or defaulting a missing input.
- Ground: GDPR Art 22(4), MDR Rules 11 and 22, and the TP text ("tasks posted to be done by the system are always advisory").

**Spec defects are implemented properly (owner, 2026-12-09, decision 10):** every upstream report and every spec gap gets a paired, milestoned implementation issue in the milestone that builds that part, stating FerroTASK's own, cited behaviour, its `errata` issue, and the tests that pin it (corpus cases included). The product never waits on an upstream fix; the `upstream-report` issue stays open, unmilestoned, until the upstream changes.

**No reply to the openEHR licensing consultation (owner, 2026-12-09, decision 11).** Never plan or draft one.

**Spec patches in our own repo (owner, 2026-12-09, decision 12):** each spec defect gets a zero-context `.patch` against the verbatim vendored text, applied at build time into an ignored tree that the tests and models read; the vendored text itself is never edited and the patched tree is never committed or published. Nothing is reported upstream for now, maybe later by the owner's call: the `upstream-report` issues stay in FerroTASK's own tracker only, and nothing is filed on an openEHR channel.

**No fork before the Task Planning licence outcome (owner and orchestrator, 2026-12-09):** the openEHR Licensing Changes Policy v1.0 (approved 2026-07-08, on the openEHR member SharePoint; cite it by name, no link, no quote) covers PAUSED specifications only, so Task Planning is in scope and GDL2 (STABLE) is not. The SEC recommends a licence to the CIC Board, members get 30 days to object or propose another, the Chair and CEO review, the Foundation Board ratifies. The outcomes: CC BY-SA (forkable, never taken back as ND), CC BY or CC0 (forkable, openEHR may take a fork back as ND), or ceasing publication with the IP transferred, possibly to one author. Copies published under ND stay ND; only an explicit republication carries the new licence and leaves openEHR's work. FerroTASK pins PROC 1.7.0 under ND, moves its pin to a republished version if one appears (issue #43), and takes no fork now. Until the outcome the issues labelled `errata` (the implementation profile, decision 15) are the answer to the text's gaps: FerroTASK's own text about the specifications, never a modified copy. OC8 is decided by the owner after the outcome (`docs/architecture.md` section 2.1).

**Architecture review gate (owner and orchestrator, 2026-12-09):** before a milestone's first implementation issue starts, an independent reviewer checks `docs/architecture.md` against the primary specifications and laws for the parts that milestone builds, and the findings are fixed in the record first. Each milestone from v0.0.2 on has one "Architecture review for vX.Y.Z" issue that blocks its other issues (`.claude/rules/issue-workflow.md` § Architecture review).

**Reuse the family crates, never duplicate them (owner, 2026-12-09):** FerroTASK takes the `openehr-*` crates of FerroEHR, the `ferrohealth-*` crates of FerroSYS, FerroSMART and FerroUI, `ehds-logging` and `ihe-atna` of FerroAUDIT, and `fhir-types` and `ferrobridge-term` of FerroBRIDGE (`docs/architecture.md` section 24). Where a family crate is close to a need but lacks a piece, the piece is an upstream change in that crate, filed in its active milestone, never a FerroTASK copy: the Expression Language comes from `openehr-lang`, with its entry point, grammar re-pin, decision tables, type checker and evaluator filed as FerroEHR #7354 to #7358.

**BMM-generated models (owner, 2026-12-09, decision 13):** the TP and GDL2 models are generated from FerroHEALTH-authored P_BMM schemas (structure only, no specification prose, errata applied, marked unofficial), kept in FerroEHR beside its vendored BMMs and emitted by its `openehr-codegen` as the published crates `openehr-proc` and `openehr-cds` (FerroEHR #7361). FerroTASK hand-writes only what the specifications do not define: the materialised runtime model, the engine and the store (`docs/architecture.md` section 4.1).

**Example licences, the industry standard (owner, 2026-12-09, decision 14; OC6 closed):**
- Third-party archetypes and templates keep their upstream licence verbatim; openEHR CKM and Foundation content is CC BY-SA 3.0.
- Content whose licence is unstated is never committed: it is fetched at build time into an ignored directory with its provenance (for example `openEHR/adl-archetypes`, which states no licence).
- FerroTASK's own example archetypes, templates, task plans and guidelines are CC BY-SA 4.0.
- Code stays BUSL-1.1, and examples are for development and tests only (decision 7).

**Issues are the record (owner, 2026-12-09, decision 15):** GitHub issues are the one record of every spec defect, silence and FerroTASK decision. `docs/profile/errata.yaml`, its schema, `docs/profile/profile.md` and their generator are deleted, because markdown and YAML records go stale fast; issue #42 closed as superseded. Every such issue carries the `errata` label, and its body holds the corpus and pin, section, kind, the defect in our words, FerroTASK's behaviour, the tests or pending implementing issue and the patch under an "Errata record" heading. The label's issue list is the implementation profile. A spec patch is named by its issue, `docs/specs/<corpus>/patches/<issue>-<slug>.patch`, with `Issue: #<issue>` in its header and no errata id; patches apply in issue-number order. Code cites the issue (`// NOTE: FerroTASK #N …`). `scripts/checks/errata.sh` holds each patch to its issue and to the pinned text.

**Dynamic settings (owner, 2026-12-09, decision 16):** FerroTASK's settings are dynamic, so it never repeats the family products' constant breaking changes to the TOML file with each release (`docs/architecture.md` section 25.11).
- The TOML file holds bootstrap only: what a process needs before it reaches its store and admits its first operator (profile, server and TLS, telemetry, store URLs, the journal sink, `[keys]`, `[credentials]`, `[auth]` with the administrator claim, the usage report). It keeps `deny_unknown_fields` and holds every secret; no secret ever enters the store.
- Every operational setting is a runtime setting in the store's `setting` table: read by every replica, changed through the REST and operator APIs and the console, validated on write against a typed, versioned schema (`422` with every field path before storing), journalled through the outbox, effective without a restart.
- A schema change is a migration of the stored settings run by `ferrotask migrate`, never a TOML key rename; no release note asks an operator to rewrite a file for an operational setting.
- Rights by class: operational by one administrator; security by a second administrator; clinical safety by a clinical approver or a second administrator (A2b on needs a clinical approver); privacy by the privacy officer; a change in the safe direction by one person at once. Every step in the access record.
- A fresh deployment starts on safe defaults: A2b off, no trusted CDS client (so no cards), no CDR or terminology server, until an operator sets them.

**How to apply:** never add an operational key to the TOML file; add a field to a settings group's schema with its migration, its validation, its rights class and its default.

**Post-quantum safe from the start (owner, 2026-12-09, decision 17):** FerroTASK is post-quantum safe from the start, the same way the family already is, reusing the family's choices and crates and duplicating nothing (`docs/architecture.md` section 26):
- Every TLS connection is TLS 1.3 and offers X25519MLKEM768 first (RFC 10024) through `ferrohealth-server` and rustls's `prefer-post-quantum` provider; a PostgreSQL server agrees on it only once its `ssl_groups` lists it.
- FerroTASK's anchors, checkpoints, restore epochs, lost-instance records, journal entries and fork records are OpenPGP v6 signatures by ML-DSA-65+Ed25519 (RFC 9980 algorithm ID 30) through `ferrohealth-openpgp-pq`; a classical key stops the start.
- Its user assertions and client assertions are ML-DSA-65 JWS (RFC 9964) through `ferrohealth-smart`, which has no composite JOSE algorithm; access tokens verify with ML-DSA alone by default; CDS client JWTs verify with ES384, RS384 or ML-DSA, since CDS Hooks 2.0.1 recommends the first two and closes no list.
- AES-256-GCM, HMAC-SHA-256 with 256-bit keys and SHA-256 stay (NIST IR 8547 §4.1.3), and every signature, digest, chain hash and sealed value names its algorithm, so a later change needs no data migration.

**How to apply:** never add an Ed25519-only, RSA or ECDSA signature of FerroTASK's own, a TLS library other than rustls over aws-lc-rs, or a FerroTASK cryptography crate; a family crate that lacks a post-quantum piece gets an issue on its repository. Related: [[no-half-solutions]].

**Spec drafts (owner, 2026-12-13):** the PROC 2.0.0 and CDS 3.0.0 drafts split into three layers: a core model openEHR could adopt, an optional service/REST binding, and a separate FerroHEALTH governance profile (grants, deployments, contests, EHDS categories, product error codes). They carry openEHR's own specification licences, as RM and AM do: CC BY-ND 3.0 for the text and CC BY-SA 3.0 for the computable artefacts (BMM, schemas), not BUSL. Normative draft edits land in their own spec PRs, never inside a feature PR.
