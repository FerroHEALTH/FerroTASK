#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors the test resources of bjornna/gdl2, the preserved Cambio GDL2
# interpreter, into docs/specs/gdl2-test-resources/
# (.claude/rules/vendored-inputs.md; docs/architecture.md section 14, owner
# decisions 7 and 14): src/test/resources/ with the licence and the README.
# The interpreter's own source, build and deploy files are not taken. Test
# material only: the server binary carries none of it
# (scripts/checks/corpus-isolation.sh).
#
# Usage: scripts/vendor/gdl2-test-resources.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

corpus_fetch "bjornna/gdl2 test resources" LICENSE README.md src/test/resources

corpus_expect LICENSE "Apache License"
corpus_expect LICENSE "Version 2.0, January 2004"

cases="$(find "$corpus_stage/src/test/resources" -type f | wc -l | tr -d '[:space:]')"

statements="- Repository licence: the Apache License, Version 2.0, in the repository's
  \`LICENSE\`, vendored here verbatim.
- Not for clinical use: language-feature test cases of an interpreter, never
  clinical content. FerroTASK uses them for development and tests only (owner
  decision 7), and the server binary carries none of them."

about="The $cases files of \`src/test/resources/\`, the language-feature cases
of the Cambio GDL2 interpreter (the preserved \`gdl-lang/gdl2\`): guidelines
in the GDL2 JSON form with their inputs and expected outputs. Their expected
outputs come from that interpreter and are judged against the GDL2 text,
never trusted (docs/architecture.md section 14). Read by the GDL2 corpus
runner of the testkit."

corpus_vendor gdl2-test-resources "bjornna/gdl2 test resources" "$statements" "$about"
