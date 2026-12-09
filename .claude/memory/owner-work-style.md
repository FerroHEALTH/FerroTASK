---
name: owner-work-style
description: How the owner wants FerroHEALTH product work done (research-first, evidence-based, from first principles, confirm foundational decisions before scaffolding)
metadata:
  type: feedback
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

On every FerroHEALTH product, the owner decides foundational architecture from **cited
research (academic papers included), not convention**, and is explicitly
skeptical of the legacy way others build this kind of software.

**Why:** the foundation is treated as the most important thing to get right
from the start. **How to apply:**

- For any foundational choice, do proper research and put the evidence in front
  of the owner BEFORE building. Present options with a recommendation; do not
  default to the conventional answer.
- Do NOT scaffold code or a workspace while the design is still open. On
  FerroTERM the owner stopped an early scaffold with "still in the discover
  phase". Build only after the direction is confirmed. FerroBRIDGE's design
  phase closed with `docs/architecture.md`, the design of record, and its
  workspace landed after it. FerroTASK is in that phase now: its workspace
  waits for the architecture study, and a new foundational question goes
  back to research before any code.
- Take the owner's design intuitions seriously and test them against evidence.
  On FerroTERM the owner's graph-model call was correct and the research
  refined how to implement it. Reconcile rather than dismiss.
- Pure Rust, memory-safe, lightweight, single binary are standing constraints
  across the Ferro family.

Same defer-nothing, proper-rewrites-welcome spirit as on FerroEHR and
FerroTERM.

Reaffirmed 2026-09-05 at the start of the second architecture pass. Asked
which design intuitions to test, the owner answered: do your own proper
research, find the best way forward, then fact-check whether it really is the
best way, using white papers and industry best practice. The bar is a design
a reader can check against published sources and disagree with on the merits.

**Pause when asked.** On 2026-09-15 the owner asked to pause after two named
pull requests merge before the next work unit starts. A pause instruction
names a boundary; the work up to it finishes (merges, cleanup, the report),
and nothing new is launched past it until the owner writes again.
