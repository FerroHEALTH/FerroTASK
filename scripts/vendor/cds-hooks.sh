#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors the CDS Hooks 2.0.1 specification page (STU2 Release, Technical
# Correction 1, package hl7.fhir.uv.cds-hooks 2.0.1) at the commit of the
# v2.0.1 tag of HL7/cds-hooks that docs/VERSIONS.md pins, into
# docs/specs/cds-hooks/ (.claude/rules/vendored-inputs.md; docs/architecture.md
# sections 3 and 11.2). Only the specification page and the publication
# request are taken.
#
# Usage: scripts/vendor/cds-hooks.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

corpus_fetch "HL7 CDS Hooks" input/pagecontent/index.md publication-request.json

corpus_expect input/pagecontent/index.md \
  "The specification is licensed under a Creative Commons Attribution 4.0 International License."
[ "$(jq -r .version "$corpus_stage/publication-request.json")" = "2.0.1" ] ||
  die "publication-request.json does not name version 2.0.1"

statements="- Document statement: the page's Intellectual Property Statements say \"The
  specification is licensed under a Creative Commons Attribution 4.0
  International License.\" (<https://creativecommons.org/licenses/by/4.0/legalcode>),
  which the script checks. The files are redistributed unmodified, with that
  statement.
- Status: STU2 Release, Technical Correction 1, which HL7 publishes as the
  package \`hl7.fhir.uv.cds-hooks\` 2.0.1 at <https://cds-hooks.hl7.org/STU2/>;
  the publication request names version 2.0.1, which the script checks."

about="The CDS Hooks specification FerroTASK's CDS Service answers
(docs/architecture.md section 11.2): Discovery, Calling a CDS Service, the
CDS Service Response with its Card, Suggestion, Link and Coding, Feedback,
and Trusting CDS Clients. Read by the citations of \`ferrotask-cds-hooks\`
and the server's \`hooks\` module."

corpus_vendor cds-hooks "HL7 CDS Hooks 2.0.1" "$statements" "$about"
