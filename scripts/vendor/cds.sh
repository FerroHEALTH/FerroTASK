#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors the openEHR Clinical Decision Support (CDS) specifications,
# Release-2.0.1, the GDL2 text oracle, into docs/specs/cds/
# (.claude/rules/vendored-inputs.md; docs/architecture.md sections 3 and 14).
# The whole repository is taken: the GDL2 document (STABLE, which the script
# checks) with its examples under docs/GDL2/examples/, the class tables of the
# GDL2 diff test under docs/UML/, the retired GDL document and the MagicDraw
# model.
#
# Usage: scripts/vendor/cds.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

corpus_fetch "openEHR CDS" LICENSE README.adoc manifest.json computable docs

corpus_expect LICENSE "Attribution-ShareAlike 3.0 Unported"
corpus_expect docs/GDL2.html "Creative Commons Attribution-NoDerivs 3.0 Unported."
corpus_expect docs/GDL2.html "Status</strong>: STABLE"
corpus_expect docs/GDL2.html "Release-2.0.1"

statements="$(corpus_openehr_licence \
  "Creative Commons Attribution-ShareAlike 3.0 Unported (CC BY-SA 3.0)" \
  "the rendered GDL2 document says \"Creative Commons Attribution-NoDerivs 3.0 Unported\" in its front matter")
- Status: the GDL2 document of Release-2.0.1 is STABLE, which the script
  checks. The GDL document beside it is RETIRED and is not implemented.
- Not for modification: FerroTASK implements this text and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  text is wrong, a patch under \`patches/\` applied to an ignored build copy
  that is never committed or published."

about="The GDL2 text FerroTASK implements in full (docs/architecture.md
section 6), with its examples under \`docs/GDL2/examples/\` and the class
tables under \`docs/UML/classes/\` that the GDL2 model diff test compares the
generated \`openehr-cds\` model with (section 4.1). The examples are
demonstration material, never for clinical use. Read by the GDL2 engine's
citations and the model diff test."

corpus_vendor cds "openEHR CDS (GDL2), Release-2.0.1" "$statements" "$about"
