---
name: decide-dont-ask
description: The orchestrator decides tracker, milestone, design and release questions itself and acts; it does not ask the owner to choose or run commands it can run
metadata:
  type: feedback
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

Decide and act. Do not put a choice to the owner, and do not hand the owner a command to run when the orchestrator can run it itself. That covers which option to take, whether an issue is obsolete, reopening or closing an issue, moving a milestone, design rulings, and budget or ceiling calls on a pull request. Questions that look like the owner's, such as which system a label declares or how a self-declaration is worded, are decided too, from the facts and the truth: a declaration states only what is true (owner 2026-11-23: "you should make the proper decisions based on all the proper information you have"). Only the act of submitting a legal form on Cadasto's behalf stays with the owner. For a performance trade-off, pick the option that leaves fewer allocations, less data through the system and more speed (owner 2026-11-23: "please do not ask me ... do the best what you think so we can get speed and less allocations and less data through the system").

**Why:** on 2026-11-03 the owner said "why are you asking me stupid things, you are in control, so you decide and just do things", after being asked about audit-format options and handed a command to reopen an issue.

**How to apply:** make the call, record the reasoning on the issue or PR, and report what was decided afterwards. Hand the owner a command only when the permission classifier has actually refused it to the orchestrator, and say that it was refused. Give a recommendation only when the owner asks for one. Before deciding a spec-facing question, read the governing text in the vendored specifications (`docs/specs/`, the fetched packages) or the official page, and cite it with the decision; never ask the owner to settle what the documents settle (owner 2026-11-25: "you have all the laws and information ... verify with the actual docs if we are doing the correct thing so please do that instead of asking me"). An end-of-day summary lists no "decisions for you" either: on 2026-11-26 the owner asked "why are there things for me? you have all the laws and best practices", after a list that included a gate-measurement ruling and a milestone cut. Only physical or legal acts stay with the owner: submitting a form, handing over a certificate or secret file. See [[release-tag-and-approve-autonomously]].

**Reaffirmed (owner, 2026-12-11):** "why are you waiting for me? you have all the official and proper laws and everything right?", after a morning summary that again listed "decisions waiting for you": a perf-gate measurement ruling (FerroBRIDGE #2755) and a regulatory reading (EHDS Annex II 3.2 for an empty change-feed read, FerroEHR #7478). Both are the orchestrator's: read the vendored law or spec, decide, cite it, act, and report the decision. A morning or end-of-day summary carries outcomes and decisions taken, never a list of decisions for the owner.
