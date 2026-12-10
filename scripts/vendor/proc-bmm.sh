#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors FerroHEALTH's P_BMM schema of PROC Release-1.7.0 Task Planning, the
# schema FerroEHR generates openehr-proc from, into docs/specs/proc-bmm/
# (.claude/rules/vendored-inputs.md; docs/architecture.md section 4.1): the
# schema, its PROVENANCE.md and FerroEHR's LICENSE, at the FerroEHR commit
# the pinned openehr-proc release was published from. The TP diff test
# compares the patched class tables with it and with the generated model.
#
# Usage: scripts/vendor/proc-bmm.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

bmm="tools/openehr-codegen/authored/bmm"
corpus_fetch "FerroEHR PROC BMM" LICENSE "$bmm/openehr_proc_1.7.0.bmm.json" "$bmm/PROVENANCE.md"

corpus_expect LICENSE "Business Source License 1.1"
corpus_expect "$bmm/openehr_proc_1.7.0.bmm.json" '"schema_lifecycle_state": "unofficial"'
corpus_expect "$bmm/PROVENANCE.md" "FerroHEALTH-authored BMM schemas (unofficial)"

statements="- Licence: the Business Source License 1.1 of FerroHEALTH/FerroEHR, in the
  repository's \`LICENSE\`, vendored here verbatim; Cadasto B.V. is the
  Licensor of FerroEHR and of this repository.
- Unofficial: FerroHEALTH wrote the schema from the class tables of PROC
  Release-1.7.0 with FerroTASK's spec-text patches applied; openEHR publishes
  no BMM for PROC and reviewed none of it. It carries the model's structure
  and section references, and no specification prose."

about="The P_BMM 2.4 schema of PROC Release-1.7.0 Task Planning that FerroEHR's
\`openehr-codegen\` generates the \`openehr-proc\` crate from, with the
schema's own \`PROVENANCE.md\` and its list of modelling choices. The commit
is the one the pinned \`openehr-proc\` release names in its
\`.cargo_vcs_info.json\`. Read by the TP diff test of \`crates/ferrotask-tp\`
(docs/architecture.md section 4.1)."

corpus_vendor proc-bmm "FerroEHR PROC BMM (FerroHEALTH-authored, unofficial)" "$statements" "$about"
