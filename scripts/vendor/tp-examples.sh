#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors openEHR/TP-examples, the Task Planning example scenarios, into
# docs/specs/tp-examples/ (.claude/rules/vendored-inputs.md;
# docs/architecture.md section 14, owner decisions 7 and 14). The whole
# repository is taken. Its JSON does not conform to the TP model (upstream
# report 13), so it is scenario input only: FerroTASK writes its own TP cases
# from these scenarios and never edits the vendored files. The server binary
# carries none of it (scripts/checks/corpus-isolation.sh).
#
# Usage: scripts/vendor/tp-examples.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

corpus_fetch "openEHR TP-examples" LICENSE README.adoc index.html images \
  issues.adoc issues_callback.adoc issues_datatypes.adoc issues_tp_references.adoc \
  10-nutrition 11-intensive 12-infection 13-stroke 14-external_task 15-outpatient 16-eye_outpatient

corpus_expect LICENSE "Attribution-ShareAlike 3.0 Unported"

statements="- Repository licence: Creative Commons Attribution-ShareAlike 3.0 Unported
  (CC BY-SA 3.0), in the repository's \`LICENSE\` at the pin, which the script
  checks; the file is vendored here verbatim and the licence is kept (owner
  decision 14).
- Not conformant: the JSON task plans do not conform to the Task Planning
  model (upstream report 13). They are scenario input, never test oracles,
  and FerroTASK writes its own TP cases from them.
- Not for clinical use: example scenarios for development, tests and
  demonstration only (owner decision 7); the server binary carries none of
  them."

about="Seven Task Planning scenarios (nutrition, intensive care, infection,
stroke, external work tasks, outpatient and eye outpatient), each with its
narrative, diagrams and example plan, and the issue pages the TP project
wrote while modelling them. Read by the authors of FerroTASK's own TP cases."

corpus_vendor tp-examples "openEHR TP-examples" "$statements" "$about"
