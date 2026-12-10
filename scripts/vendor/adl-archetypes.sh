#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Vendors the Task Planning archetypes and templates of openEHR/adl-archetypes
# into docs/specs/adl-archetypes/ (.claude/rules/vendored-inputs.md;
# docs/architecture.md sections 4.3 and 14, owner decisions 7 and 14). The
# repository states no licence, and each artefact states CC BY 4.0 in its own
# description.licence item, so only the 25 ADL2 artefacts are taken, each
# checked for that statement, and nothing that lacks it. The conformance
# runner of the ADL2 Task Planning definition library reads them (#375); the
# server binary carries none of them (scripts/checks/corpus-isolation.sh).
#
# Usage: scripts/vendor/adl-archetypes.sh   (VENDOR_DIGEST_ONLY=1 prints the digest)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# shellcheck source=scripts/vendor/lib/corpus.sh
. "$root/scripts/vendor/lib/corpus.sh"
corpus_require curl tar jq

examples="Example/openEHR/task_planning"
templates="ADL2-reference/validity/templates"
artefacts=(
  "$examples/openEHR-TASK_PLANNING-COMPOSITION.breast_cancer_work_plan.v0.0.1.adls"
  "$examples/openEHR-TASK_PLANNING-COMPOSITION.t_breast_cancer_work_plan.v0.0.1.adls"
  "$examples/openEHR-TASK_PLANNING-COMPOSITION.t_therapy_recommendation.v0.0.1.adls"
  "$examples/openEHR-TASK_PLANNING-COMPOSITION.therapy_recommendation.v0.0.1.adls"
  "$examples/openehr-task_planning-DECISION_GROUP.check_brca_mutation.v0.0.1.adls"
  "$examples/openehr-task_planning-DECISION_GROUP.determine_anthracyclines_chemo_regime.v0.0.1.adls"
  "$examples/openehr-task_planning-DECISION_GROUP.determine_er_positive_hormone_regime.v0.0.1.adls"
  "$examples/openehr-task_planning-DECISION_GROUP.determine_her2_chemo_regime.v0.0.1.adls"
  "$examples/openehr-task_planning-DECISION_GROUP.determine_tamoxifen_regime.v0.0.1.adls"
  "$examples/openehr-task_planning-DECISION_GROUP.determine_taxanes_chemo_regime.v0.0.1.adls"
  "$examples/openehr-task_planning-PERFORMABLE_TASK.ac_chemo.v0.0.1.adls"
  "$examples/openehr-task_planning-PERFORMABLE_TASK.prescribe_trastuzumab.v0.0.1.adls"
  "$examples/openehr-task_planning-PERFORMABLE_TASK.recommend_no_chemo.v0.0.1.adls"
  "$examples/openehr-task_planning-TASK_GROUP.choose_ac_chemo_regime.v0.0.1.adls"
  "$examples/openehr-task_planning-TASK_PLAN.breast_cancer_decision_pathway.v0.0.1.adls"
  "$examples/openehr-task_planning-TASK_PLAN.t_breast_cancer_decision_pathway.v0.0.1.adls"
  "$examples/openehr-task_planning-TASK_PLAN.test_plan1.v0.0.1.adls"
  "$examples/openehr-task_planning-TASK_PLAN.test_tp.v0.0.1.adls"
  "$examples/openehr-task_planning-WORK_PLAN.breast_cancer_treatment.v0.0.1.adls"
  "$templates/openehr-TASK_PLANNING-DECISION_GROUP.de_en_lang_arch.v0.0.1.adls"
  "$templates/openehr-TASK_PLANNING-DECISION_GROUP.de_lang_arch.v0.0.1.adls"
  "$templates/openehr-TASK_PLANNING-TASK_PLAN.bad_include.v0.0.1.adls"
  "$templates/openehr-TASK_PLANNING-TASK_PLAN.good_include.v0.0.1.adls"
  "$templates/openehr-TASK_PLANNING-TASK_PLAN.template_fail_VTPL.v0.0.1.adls"
  "$templates/openehr-TASK_PLANNING-TASK_PLAN.template_pass_VTPL.v0.0.1.adls"
)

corpus_fetch "openEHR adl-archetypes" "${artefacts[@]}"

licence='licence = <"Creative Commons CC-BY 4.0 unported <http://creativecommons.org/>">'
rows=""
for path in "${artefacts[@]}"; do
  corpus_expect "$path" "$licence"
  copyright="$(sed -n 's/^[[:space:]]*copyright = <"\(.*\)">[[:space:]]*$/\1/p' "$corpus_upstream/$path" | head -n1)"
  [ -n "$copyright" ] || die "$path states no copyright item"
  author="$(awk '/original_author = </ { a = 1; next } a && /\["name"\] = <"/ { sub(/.*\["name"\] = <"/, ""); sub(/">.*/, ""); sub(/ <[^>]*>$/, ""); print; exit }' "$corpus_upstream/$path")"
  [ -n "$author" ] || die "$path names no original author"
  rows+="| \`$path\` | $copyright | $author |"$'\n'
done

statements="- Repository licence: none stated. The repository at the pin carries no
  \`LICENSE\` file and its \`README.md\` states no licence.
- Artefact licence: each of the 25 files states, in its own
  \`description.licence\` item, \"Creative Commons CC-BY 4.0 unported\"
  (CC BY 4.0, <https://creativecommons.org/licenses/by/4.0/>), which the
  script checks file by file. Third-party archetypes keep their upstream
  licence (owner decision 14), so the files are vendored verbatim under CC
  BY 4.0, and only files that carry the statement are taken.
- Attribution: the copyright and original author each artefact states,
  listed below; the files are unchanged.
- Not for clinical use: example and validity-test artefacts for development,
  tests and demonstration only (owner decision 7); the server binary carries
  none of them.

| Artefact | Copyright | Original author |
|---|---|---|
${rows%$'\n'}"

about="The ADL2 Task Planning archetypes and templates openEHR publishes: the
19 breast cancer, nutrition and test plan examples of
\`$examples/\` and the six Task Planning validity artefacts of
\`$templates/\`, four of which carry a \`regression\` marker. They
predate the PROC Release-1.7.0 class tables in places (upstream report
#376). Read by the conformance runner of the ADL2 Task Planning definition
library (docs/architecture.md section 4.3, #375)."

corpus_vendor adl-archetypes "openEHR adl-archetypes, Task Planning artefacts" "$statements" "$about"
