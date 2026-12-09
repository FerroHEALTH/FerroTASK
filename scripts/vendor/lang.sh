#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors the Expression Language (EL) text of the openEHR LANG component, at
# the development commit docs/VERSIONS.md pins, into docs/specs/lang/
# (.claude/rules/vendored-inputs.md; docs/architecture.md sections 3, 5.1 and
# 14). Only the EL document is taken, rendered and in AsciiDoc, with the
# repository's licence, README and manifest. Its syntax appendix includes
# the openEHR-antlr4 grammar by an attribute and carries no copy of it; the
# grammar lives in openehr-lang, and FerroTASK keeps no second copy
# (docs/architecture.md section 24; the "EL grammar" row of docs/VERSIONS.md).
#
# Usage: scripts/vendor/lang.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

corpus_fetch "openEHR LANG (EL)" LICENSE README.md manifest.json docs/EL docs/EL.html

corpus_expect LICENSE "Attribution-ShareAlike 3.0 Unported"
corpus_expect docs/EL.html "Creative Commons Attribution-NoDerivs 3.0 Unported."
corpus_expect docs/EL.html "Status</strong>: DEVELOPMENT"
if [ -n "$(find "$corpus_stage" -name '*.g4' -print -quit)" ]; then
  die "the EL paths carry a grammar file; FerroTASK keeps no copy of the EL grammar"
fi

statements="$(corpus_openehr_licence \
  "Creative Commons Attribution-ShareAlike 3.0 Unported (CC BY-SA 3.0)" \
  "the rendered EL document says \"Creative Commons Attribution-NoDerivs 3.0 Unported\" in its front matter")
- Status: the EL document is DEVELOPMENT, which the script checks. No
  released EL text exists: LANG Release-1.0.0 predates EL.
- Not for modification: FerroTASK cites this text and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  text is wrong, a patch under \`patches/\` applied to an ignored build copy
  that is never committed or published."

about="The Expression Language, the language of Task Planning conditions
(TP section 5.2), which FerroTASK parses through \`openehr-lang\`
(docs/architecture.md section 5.1). The syntax appendix includes
\`ElLexer.g4\` and \`ElParser.g4\` of openEHR-antlr4 by reference; FerroTASK
vendors no grammar, and the commit \`openehr-lang\` parses is the \"EL
grammar\" row of docs/VERSIONS.md. Read by the citations of the TP condition
evaluation."

corpus_vendor lang "openEHR LANG, the Expression Language (development)" "$statements" "$about"
