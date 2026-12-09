#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors openEHR/gdl-guideline-models, the main GDL2 corpus, into
# docs/specs/gdl-guideline-models/ (.claude/rules/vendored-inputs.md;
# docs/architecture.md section 14, owner decisions 7 and 14): the guidelines
# with their *.test.yml cases, the fixtures, archetypes, templates, queries,
# questionnaires and forms, with the licence and the README. The logos under
# img/, the Maven pom.xml and the .gitignore are not taken. Test and
# demonstration material only: the server binary carries none of it
# (scripts/checks/corpus-isolation.sh).
#
# Usage: scripts/vendor/gdl-guideline-models.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

corpus_fetch "openEHR gdl-guideline-models" LICENSE README.md archetypes fixtures forms guidelines queries questionnaires templates

corpus_expect LICENSE "Apache License"
corpus_expect LICENSE "Version 2.0, January 2004"
corpus_expect README.md "should **NOT** be used to make medical decisions"

# A guideline file is a JSON file under guidelines/ other than a `*.test.json`
# case (docs/architecture.md sections 6.2.1 and 14). The git tree's count
# reads the archive's member list; the checkout's reads the staged tree, which
# keeps one name of each case pair.
guideline_files() { grep -E '^guidelines/.*\.json$' | grep -vE '\.test\.json$'; }
in_tree="$(guideline_files <<< "$corpus_members" | wc -l | tr -d '[:space:]')"
named_gdl2="$(guideline_files <<< "$corpus_members" | grep -cE '\.gdl2\.json$')"
in_checkout="$( (cd "$corpus_stage" && find guidelines -type f) | guideline_files | wc -l | tr -d '[:space:]')"
cases="$(find "$corpus_stage/guidelines" -type f -name '*.test.yml' | wc -l | tr -d '[:space:]')"

statements="- Repository licence: the Apache License, Version 2.0, in the repository's
  \`LICENSE\`, vendored here verbatim.
- Archetypes and templates keep the licence statement each carries in its own
  description, kept verbatim with the file (owner decision 14). Most state
  Creative Commons Attribution-ShareAlike 3.0 or 4.0. A file whose licence
  field says only \"Cambio CDS\" or \"@CambioCDS\" names its author: that
  is an attribution line and no licence, so the repository's Apache-2.0
  \`LICENSE\` governs it (orchestrator ruling of 2026-12-09).
- Not for clinical use: the README says the apps \"have been published for
  **demonstration purposes** only and should **NOT** be used to make medical
  decisions in their current state\", which the script checks. FerroTASK uses
  them for development, tests and demonstration only (owner decision 7), and
  the server binary carries none of them."

about="The GDL2 conformance corpus, with the fixtures, archetypes and
templates its guidelines read. A guideline file is a JSON file under
\`guidelines/\` other than a \`*.test.json\` case. The git tree at the pin
holds $in_tree guideline files: $named_gdl2 named \`*.gdl2.json\` and
$((in_tree - named_gdl2)) other guideline JSON files. This tree holds $in_checkout, as a
case-insensitive checkout of the repository does, because names that differ
only by case keep one name each (below). Beside them are $cases
\`*.test.yml\` cases. The \`*.test.yml\` format is a Cambio tooling
convention defined in no openEHR specification, so its expected outputs are
judged against the GDL2 text, never trusted (docs/architecture.md section
14). Read by the GDL2 corpus runner of the testkit."

corpus_vendor gdl-guideline-models "openEHR gdl-guideline-models" "$statements" "$about"
