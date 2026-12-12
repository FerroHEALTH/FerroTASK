<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Spec adherence (the published specifications are the oracle)

FerroTASK answers to these sources, never to memory and never to how another
implementation behaves. FerroHEALTH's PROC 2.0.0 and CDS 3.0.0 drafts are
vendored under `docs/drafts/`, and the LANG (EL) and ITS-REST texts under
`docs/specs/`, at the versions `docs/VERSIONS.md` pins, and every
spec-facing decision cites them section by section. For a source with no
vendored tree (BASE, RM, AQL, CDS Hooks, SMART App Launch), read and cite
the published page, naming its release:

1. **Task Planning**: FerroHEALTH's PROC 2.0.0 draft
   (`docs/drafts/proc/`), the plan, its tasks, their lifecycle, the work
   plan that runs them and the service model. It replaces PROC
   Release-1.7.0 by the owner decision of 2026-12-10, so FerroTASK
   implements no PROC 1.7.0 text.
2. **Decision support**: FerroHEALTH's CDS 3.0.0 draft (`docs/drafts/cds/`),
   decision modules, their evaluation, outputs, cards and automation rules.
   It replaces GDL2 2.0.1 by the same decision.
3. **openEHR ITS-REST 1.1.0** and **AQL** (the QUERY component): the wire
   FerroTASK reads the patient's data over and commits its results through,
   as a client of the CDR.
4. **The openEHR Reference Model and Archetype Model** (RM, AM, BASE), for the
   data a plan or a decision module reads by archetype and template path,
   through the published `openehr-*` crates.
5. **HL7 CDS Hooks 2.0.1** and **SMART App Launch 2.2.0**: the decision-time
   service an EPD calls and the resource server every API call meets
   (`docs/architecture.md` sections 11.2 and 11.5).
6. **The EU texts of `docs/architecture.md` section 13**: the EHDS
   Regulation (EU) 2025/327, the GDPR, the MDR and the CRA. Where the EHDS
   Regulation conflicts with a standard, the Regulation wins.
7. **The docs.rs pages of the pinned crates**, the Rust book and reference,
   for every question about the tools.

## The Task Planning licence

The Task Planning specifications are published under CC BY-ND 3.0, like
every openEHR specification. The Process component's Release-1.7.0
documents are RETIRED, its development line is PAUSED ("not recommended for
new implementations"), and the normative text is unchanged since
Release-1.6.0; the architecture of record says which text FerroTASK
implements and why. Implementing the text is permitted, publishing a
modified copy is not: a vendored copy is verbatim (`vendored-inputs.md`),
and a correction FerroTASK needs is an `upstream-report` issue, never an
edited copy. The Specifications Editorial Committee asked the Foundation
Board to move Task Planning to CC0; the README's Specification status
section records the decision once it is published.

## Hard rules

- **Read the governing section before implementing or reviewing** a plan
  element, a task state, a rule, a guideline construct or a CDR exchange,
  and cite it (document and section) in the `// NOTE:` or the pull request.
- **NEVER LAX. Strictness is a hard rule.** FerroTASK accepts exactly what the
  governing specification admits. Everything a specification refuses, we
  refuse, and every refusal is an asserted negative test, so a silently
  loosened check is a failing build rather than quiet drift. A tolerance
  outside the specification is recorded on the tracker with the owner's
  decision, flagged "no specification governs this: our own design", and
  never widened without a new decision.
- **Cite only durable references**: the sources above or official external
  documentation. Never cite an internal markdown file as a design authority.
  Where no specification governs a decision (the store, the process model,
  the scheduling, the configuration), flag it: "no specification governs
  this: our own design".
- **Other implementations are prior art**, never the oracle. Where an
  existing GDL2 or Task Planning tool and a specification disagree, the
  specification wins, and the difference is settled on the tracker, never by
  editing a test.
- **Never claim a property no test or citation shows.**
- **A defect in a published specification is recorded as an
  `upstream-report` issue**, with what the specification says, what this
  implementation does and the resolution an upstream would need. The issue
  is the record and stays here.
- **Every defect, contradiction and silence has an issue labelled
  `errata`**: the one record, with no errata or profile file beside it
  (owner decision 2026-12-09). Under an "Errata record" heading the issue
  holds, in FerroTASK's own words, the corpus and pin, the section, the
  kind, the defect, FerroTASK's behaviour, the tests that pin it (or the
  open issue they land with) and the patch, if any (`docs/architecture.md`
  section 14.1). A defect in the text is an `upstream-report` issue; a
  decision on a silence lives on the issue that implements it.
- **A patch is named by its issue**:
  `docs/specs/<corpus>/patches/<issue>-<slug>.patch`, zero-context, with a
  header naming `Issue: #<issue>` and the attribution, applied in
  issue-number order only to the ignored `target/specs-patched/` by
  `scripts/vendor/apply-patches.sh`. A silence stays an issue with no
  patch. `scripts/checks/errata.sh` holds every patch to its issue and to
  the pinned text.
- **Code that applies a correction cites its issue** in its `// NOTE:`
  (`// NOTE: FerroTASK #100, TP §7.1.3: ...`), and the issue's errata record
  names the test that pins it once that test lands.
