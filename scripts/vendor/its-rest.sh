#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors the openEHR ITS-REST Release-1.1.0 text, the oracle of every CDR
# call (docs/architecture.md sections 3, 9 and 14), into docs/specs/its-rest/
# (.claude/rules/vendored-inputs.md), as FerroBRIDGE vendors it: the five
# STABLE code-generation OpenAPI documents (Overview, System, EHR, Query,
# Definition) with their rendered pages, the Simplified Formats and Simplified
# Data Template sub-specifications, and the repository's licence and README.
# The client itself is the generated rest-client of openehr-its.
#
# Usage: scripts/vendor/its-rest.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

oas="computable/OAS"
modules="overview system ehr query definition"
paths="LICENSE README.adoc docs/simplified_formats docs/simplified_formats.html docs/simplified_data_template docs/simplified_data_template.html"
for module in $modules; do
  paths="$paths $oas/$module-codegen.openapi.yaml docs/$module.html"
done
# shellcheck disable=SC2086 # the paths hold no space, split on purpose
corpus_fetch "openEHR ITS-REST" $paths

corpus_expect LICENSE "Apache License"
corpus_expect LICENSE "Version 2.0, January 2004"
for module in $modules; do
  corpus_expect "$oas/$module-codegen.openapi.yaml" "name: Creative Commons Attribution-NoDerivs 3.0 Unported"
  grep -qE '^[[:space:]]+x-status:[[:space:]]*STABLE$' "$corpus_upstream/$oas/$module-codegen.openapi.yaml" ||
    die "$oas/$module-codegen.openapi.yaml is not x-status: STABLE"
done

statements="$(corpus_openehr_licence \
  "the Apache License, Version 2.0" \
  "each OpenAPI document declares \`info.license\` \"Creative Commons Attribution-NoDerivs 3.0 Unported\", which the script checks")
- Status: the five OpenAPI documents (Overview, System, EHR, Query and
  Definition) are \`x-status: STABLE\`, which the script checks. Each says
  \`info.version: latest\`, so the commit above and the sha256 of each file
  below are what identify these bytes.
- Not for modification: FerroTASK implements this text and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  text is wrong, a patch under \`patches/\` applied to an ignored build copy
  that is never committed or published."

about="The openEHR REST API FerroTASK reads the patient's data over and
commits its results through, as a client of the CDR (docs/architecture.md
section 9.1), through the generated ITS-REST 1.1.0 client of \`openehr-its\`.
The Simplified Formats and Simplified Data Template sub-specifications define
the FLAT and Web Template forms of the composition seam (section 9.4). Read
by the citations of the CDR port."

corpus_vendor its-rest "openEHR ITS-REST, Release-1.1.0" "$statements" "$about"
