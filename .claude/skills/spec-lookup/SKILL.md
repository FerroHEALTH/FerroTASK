---
name: spec-lookup
description: Look up the authoritative openEHR Task Planning, Decision Language, GDL2 or ITS-REST requirement for any spec-facing behaviour, in the correct oracle order. Use before implementing or reviewing plan, rule, guideline or CDR behaviour, or to settle a "what does the spec say" question.
allowed-tools: Read, Grep, Glob, WebFetch
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Spec lookup

Answer a "what does the specification say" question about FerroTASK
behaviour, and cite the source (document plus section). Never resolve a
spec-facing question from memory or from another implementation's behaviour
alone (`.claude/rules/spec-adherence.md`).

## Route by surface, then cite

| The question is about | The authority |
|---|---|
| a work plan, a task, its lifecycle, its performer or a plan event | openEHR PROC: Task Planning |
| the graphical notation of a plan | openEHR PROC: Task Planning Visual Modelling Language |
| a condition, decision or rule inside a plan | openEHR PROC: Decision Language |
| a guideline, its rules, bindings or terminology | openEHR CDS: GDL2 |
| reading the patient's data or committing a result | openEHR ITS-REST 1.1.0 and AQL |
| the shape of the data a plan or guideline reads | the openEHR RM, AM and BASE specifications |

Within a surface, the machine-readable artifact (the specification's UML or
BMM, a published OpenAPI document) outranks a remembered summary, and the
normative prose gives it meaning. Read both where both exist.

The PROC documents are RETIRED at Release-1.7.0 and PAUSED on the
development line, and the normative text has not changed since
Release-1.6.0. Name the release you read; the architecture of record says
which one FerroTASK implements.

Other implementations (existing GDL2 engines and Task Planning tools) are
behavioural evidence for spec-silent edge cases only. Cite them as such and
record the decision; never treat one as authority.

## Where to look

- **Vendored specifications:** `docs/specs/`, each tree with a
  `PROVENANCE.md`, at the versions `docs/VERSIONS.md` pins. Grep there first
  once a corpus lands; none is vendored yet, so the lookup goes to the
  published source below.
- **Published sources (fetch to confirm):**
  - Task Planning: <https://specifications.openehr.org/releases/PROC/development/task_planning.html>
  - Task Planning VML: <https://specifications.openehr.org/releases/PROC/development/tp_vml.html>
  - Decision Language: <https://specifications.openehr.org/releases/PROC/development/decision_language.html>
  - GDL2: <https://specifications.openehr.org/releases/CDS/development/GDL2.html>
  - ITS-REST 1.1.0: <https://specifications.openehr.org/releases/ITS-REST/Release-1.1.0/>

## How to answer

State the requirement, quote the decisive sentence, and cite the document plus
section (and the class or attribute name where the machine-readable form
carries it). If the sources are silent, say so and name the behaviour you
would match; flag it as a spec-silent decision to record on the tracker, never
as a spec fact. If the question needs a version pin that is not made yet, say
that too: an answer that assumes a version is worse than no answer.
