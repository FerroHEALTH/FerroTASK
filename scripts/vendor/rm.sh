#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors the computable RM 1.2.0 schema of the openEHR RM component, at the
# development commit both drafts pin in their "Base versions", into
# docs/specs/rm/ (.claude/rules/vendored-inputs.md; docs/architecture.md
# sections 3 and 14). Only the P_BMM schema `openehr_rm_1.2.0` and the
# repository's licence are taken: the drafts' schemas include it, and the
# console's authoring coverage test reads the RM classes a definition holds
# from it.
#
# Usage: scripts/vendor/rm.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

schema="computable/BMM/openehr_rm_1.2.0.bmm.json"
corpus_fetch "openEHR RM (BMM)" LICENSE "$schema"

corpus_expect LICENSE "Attribution-ShareAlike 3.0 Unported"
[ "$(jq -r '.schema_name + " " + .rm_release' "$corpus_upstream/$schema")" = "rm 1.2.0" ] ||
  die "$schema is not the schema rm 1.2.0"

statements="$(corpus_openehr_licence \
  "Creative Commons Attribution-ShareAlike 3.0 Unported (CC BY-SA 3.0)" \
  "the P_BMM schema states no licence of its own, so the repository LICENSE and the governance page govern it")
- Status: the schema says \`schema_lifecycle_state\` \"stable\"; the drafts pin
  RM at a development commit, so the commit above and the sha256 of each file
  below are what identify these bytes.
- Not for modification: FerroTASK reads this schema and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  schema is wrong, a patch under \`patches/\` applied to an ignored build copy
  that is never committed or published."

about="The P_BMM schema \`openehr_rm_1.2.0\` that the PROC 2.0.0 and CDS
3.0.0 drafts' schemas include (PROC 2.0.0 draft, \"Base versions\"; CDS
3.0.0 draft master01, \"Base versions\"). It defines \`LOCATABLE\`, which
\`TASK_PLAN\` and \`PLAN_ITEM\` inherit, the data types, \`PARTY_PROXY\`,
\`ENTRY\` and \`COMPOSITION\`. Read only by the console's authoring coverage
test, which holds the forms to every RM member a definition can hold."

corpus_vendor rm "openEHR RM, the computable schema rm 1.2.0 (development)" "$statements" "$about"
