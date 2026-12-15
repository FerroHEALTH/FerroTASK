<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

---
name: lean-comments-no-history
description: comments are rare, short and describe only the code as it is; never history, old figures or the former design; a changed comment is rewritten whole (owner hard rule 2026-11-23, every family repo)
metadata:
  type: feedback
---

A comment, `//` or `///`, exists only when the code cannot say it: a spec
citation, a non-obvious why, a constraint. The code speaks for itself, and
most items need one summary line or nothing. A comment never describes the
old way: no "where it sent 41", "once X moved", "fell by its drop", no
measurement history, no issue-by-issue narrative. When code changes, the
comment is rewritten whole to describe the new code alone, never extended
with another "then ... now ..." sentence. History lives in the PR and git.

Owner, 2026-11-23, on a 13-line `statement_budget` ceiling doc that narrated
every past measurement: "anywhere and everywhere this is not allowed ... we
need lean and small comments ... only a comment if it really needs it
because the code should speak for itself ... never describe the old things
only the new, so always fully rewrite the comment". Applies to every
FerroHEALTH repository and to every worker.

**Why:** comments go stale faster than code, and then the two disagree;
narrated history is an AI tell and adds lines nobody needs.

A sweep of existing comments runs in FerroEHR only until v6.0.0 ships: sweep
PRs fill the shared CI runners and delay the work that matters (owner
2026-11-23: "do not create these docs reductions in the other repos, only in
FerroEHR"). Other repos apply the rule to the code they change.

**Docs too (owner, 2026-12-12):** READMEs, CLAUDE.md, architecture and
every other doc describe only the current state. Superseded or old
information is deleted, never recorded: no "replaces", "no longer",
"previously", "superseded by", reversed-decision notes or migration history.
A decision states what holds and its ground. "That will only add to more
clutter and confusion."

**How to apply:** every worker brief carries the rule; review every diff's
comments for history and length; a ceiling or budget constant gets at most
its reason in one line (the issue number), never its measurement trail. A
sweep deletes the existing narration, and a guard in `comment-style.sh`
refuses it where a pattern can catch it. Related: [[owner-work-style]],
[[no-compat-shims]].
