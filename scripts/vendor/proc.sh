#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors the openEHR Process (PROC) specifications, Release-1.7.0, the Task
# Planning text oracle, into docs/specs/proc/ (.claude/rules/vendored-inputs.md;
# docs/architecture.md sections 2.1, 3 and 14). The whole repository is taken:
# the five documents in their rendered and AsciiDoc forms, the class tables
# under docs/UML/ the model diff test reads, the process examples and the
# MagicDraw model. All five documents say RETIRED, which the script checks.
#
# Usage: scripts/vendor/proc.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

corpus_fetch "openEHR PROC" LICENSE README.adoc manifest.json computable docs

corpus_expect LICENSE "Attribution-ShareAlike 3.0 Unported"
for doc in overview task_planning decision_language tp_vml process_examples; do
  corpus_expect "docs/$doc.html" "Creative Commons Attribution-NoDerivs 3.0 Unported."
  corpus_expect "docs/$doc.html" "Status</strong>: RETIRED"
done

statements="$(corpus_openehr_licence \
  "Creative Commons Attribution-ShareAlike 3.0 Unported (CC BY-SA 3.0)" \
  "each of the five rendered documents says \"Creative Commons Attribution-NoDerivs 3.0 Unported\" in its front matter")
- Status: RETIRED on all five documents of Release-1.7.0 (2024-08-06), which
  the script checks. The development line of the component is PAUSED: \"the
  specification will not undergo further changes unless exceptional
  circumstances arise; specifications with this state are not recommended
  for new implementations, but may still be in use\"
  (<https://specifications.openehr.org/governance/change_process>, lifecycle
  states; SPECPROC-56). The normative text is unchanged since Release-1.6.0.
- Not for modification: FerroTASK implements this text and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  text is wrong, a patch under \`patches/\` applied to an ignored build copy
  that is never committed or published."

about="The Task Planning (TP) text FerroTASK implements, marked RETIRED
wherever FerroTASK names it, with the Decision Language, the TP Visual
Modelling Language, the overview and the process examples beside it. The
class tables under \`docs/UML/classes/\` are the source the model diff test
compares the generated \`openehr-proc\` model with (docs/architecture.md
section 4.1). Read by the TP engine's citations and the model diff test."

corpus_vendor proc "openEHR PROC (Task Planning), Release-1.7.0" "$statements" "$about"
