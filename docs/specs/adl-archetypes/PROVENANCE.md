<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: openEHR adl-archetypes, Task Planning artefacts

Vendored verbatim by `scripts/vendor/adl-archetypes.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `openEHR adl-archetypes` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/openEHR/adl-archetypes>
- Pin: commit `093c77ea003742b9540e3dd377d615e2b26f2996`
- Fetched: 2026-12-10
- Layout: the upstream paths, unchanged
- Files: 25 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `5fee9c71105599f4a4d1c26e15dafd6c44d92dcde9cddcdf575e0c6ba0574a65`

## Licence and status

- Repository licence: none stated. The repository at the pin carries no
  `LICENSE` file and its `README.md` states no licence.
- Artefact licence: each of the 25 files states, in its own
  `description.licence` item, "Creative Commons CC-BY 4.0 unported"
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
| `Example/openEHR/task_planning/openEHR-TASK_PLANNING-COMPOSITION.breast_cancer_work_plan.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openEHR-TASK_PLANNING-COMPOSITION.t_breast_cancer_work_plan.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openEHR-TASK_PLANNING-COMPOSITION.t_therapy_recommendation.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openEHR-TASK_PLANNING-COMPOSITION.therapy_recommendation.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.check_brca_mutation.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_anthracyclines_chemo_regime.v0.0.1.adls` | Copyright (c) 2018 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_er_positive_hormone_regime.v0.0.1.adls` | Copyright (c) 2018 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_her2_chemo_regime.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_tamoxifen_regime.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_taxanes_chemo_regime.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-PERFORMABLE_TASK.ac_chemo.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-PERFORMABLE_TASK.prescribe_trastuzumab.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-PERFORMABLE_TASK.recommend_no_chemo.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_GROUP.choose_ac_chemo_regime.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_PLAN.breast_cancer_decision_pathway.v0.0.1.adls` | Copyright (c) 2017 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_PLAN.t_breast_cancer_decision_pathway.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_PLAN.test_plan1.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_PLAN.test_tp.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `Example/openEHR/task_planning/openehr-task_planning-WORK_PLAN.breast_cancer_treatment.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-DECISION_GROUP.de_en_lang_arch.v0.0.1.adls` | Copyright (c) 2018 openEHR Foundation | Thomas Beale |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-DECISION_GROUP.de_lang_arch.v0.0.1.adls` | Copyright (c) 2016 openEHR Foundation | Thomas Beale |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-TASK_PLAN.bad_include.v0.0.1.adls` | Copyright (c) 2018 openEHR Foundation | Thomas Beale |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-TASK_PLAN.good_include.v0.0.1.adls` | Copyright (c) 2018 openEHR Foundation | Thomas Beale |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-TASK_PLAN.template_fail_VTPL.v0.0.1.adls` | Copyright (c) 2018 openEHR Foundation | Thomas Beale |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-TASK_PLAN.template_pass_VTPL.v0.0.1.adls` | Copyright (c) 2018 openEHR Foundation | Thomas Beale |

## What it is

The ADL2 Task Planning archetypes and templates openEHR publishes: the
19 breast cancer, nutrition and test plan examples of
`Example/openEHR/task_planning/` and the six Task Planning validity artefacts of
`ADL2-reference/validity/templates/`, four of which carry a `regression` marker. They
predate the PROC Release-1.7.0 class tables in places (upstream report
#376). Read by the conformance runner of the ADL2 Task Planning definition
library (docs/architecture.md section 4.3, #375).

## Files

| File | sha256 |
|---|---|
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-DECISION_GROUP.de_en_lang_arch.v0.0.1.adls` | `4d32e01bde5a0d43d6e0a832a0ddb5318263e99713c0ad5a25e1323be80efbd4` |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-DECISION_GROUP.de_lang_arch.v0.0.1.adls` | `c3a3bd6d594b9907174d434c35bfbfb752e64285c288672f7956e601998064c4` |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-TASK_PLAN.bad_include.v0.0.1.adls` | `aaedda13142e3c04256f7a7dc09c178e7b6fba96672b5a10871552269b73090c` |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-TASK_PLAN.good_include.v0.0.1.adls` | `09acdcf41141cf2202f68d526c6d31a1e585a70e309100e747abb44d0570d0d9` |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-TASK_PLAN.template_fail_VTPL.v0.0.1.adls` | `27609832796a00ed4d2be1b28a78cd07eb1ed07fe9ae437c7e55be5a3c12332d` |
| `ADL2-reference/validity/templates/openehr-TASK_PLANNING-TASK_PLAN.template_pass_VTPL.v0.0.1.adls` | `08c60cb22325900b8048b649c0e2d0ee60786e5c5bf806488e598fdee39d1fb6` |
| `Example/openEHR/task_planning/openEHR-TASK_PLANNING-COMPOSITION.breast_cancer_work_plan.v0.0.1.adls` | `1c80a370e47f074d5cd2729cbf38ac9cc4f42018242ab959fbe7d08c2689a533` |
| `Example/openEHR/task_planning/openEHR-TASK_PLANNING-COMPOSITION.t_breast_cancer_work_plan.v0.0.1.adls` | `4dd9d6057b08cdc05492f005d380008ce16682d637a5027fed16ac636fcfe870` |
| `Example/openEHR/task_planning/openEHR-TASK_PLANNING-COMPOSITION.t_therapy_recommendation.v0.0.1.adls` | `97f52bbc4ea08ba45cc5e4cfcc92aec02809a073c01e76aa080b9b447361c7ad` |
| `Example/openEHR/task_planning/openEHR-TASK_PLANNING-COMPOSITION.therapy_recommendation.v0.0.1.adls` | `29f0aee50f957bdbdd6b4a35743ffaa1378b9aa771bed6dcae4e64c71ed20326` |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.check_brca_mutation.v0.0.1.adls` | `0ac1e32912b966b924e4b03658c3f53095575fbd02c07f24d46e170e1c5da7a5` |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_anthracyclines_chemo_regime.v0.0.1.adls` | `1d656ff440a97f0d054980ff84afd4ecc5a53665c28bf8210cf644871b414718` |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_er_positive_hormone_regime.v0.0.1.adls` | `150b50ddac2fb81b85f241a7efda6289950993a7d0afd2df2e127ee33b508809` |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_her2_chemo_regime.v0.0.1.adls` | `c4d804c6ea9b324fb60067521d1b872bff9e432240ce68a3894f1941d3d3e645` |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_tamoxifen_regime.v0.0.1.adls` | `de32c9d16df0b623e0e1e087d74d6875c48927842eb961c35563118c4c938d28` |
| `Example/openEHR/task_planning/openehr-task_planning-DECISION_GROUP.determine_taxanes_chemo_regime.v0.0.1.adls` | `b4b643e8d1e4f32d7b39d7c24c2b66d5481f153035de18465447320d0e467f1c` |
| `Example/openEHR/task_planning/openehr-task_planning-PERFORMABLE_TASK.ac_chemo.v0.0.1.adls` | `81a6cd19e22528410d54dc9b14490726348958608e36090ac0f84934829ec1d7` |
| `Example/openEHR/task_planning/openehr-task_planning-PERFORMABLE_TASK.prescribe_trastuzumab.v0.0.1.adls` | `fbb3808815eff6a803cd5366dfd3811da947a31f9415a8cd1a3cf7a470fbff94` |
| `Example/openEHR/task_planning/openehr-task_planning-PERFORMABLE_TASK.recommend_no_chemo.v0.0.1.adls` | `fb5a7b7e67db1dfd3779aaf0a351b6a78c302e656692111bc06e9a8e02a6211c` |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_GROUP.choose_ac_chemo_regime.v0.0.1.adls` | `b0ac6a1b7231e26b2d43413efc7b36defbd4cfacf99b9d028e9a8020f89532c7` |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_PLAN.breast_cancer_decision_pathway.v0.0.1.adls` | `86eea758f0bceeea4728b55f42f9f9f2ab5825f709d0d3dfe6e6ec8cebada66a` |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_PLAN.t_breast_cancer_decision_pathway.v0.0.1.adls` | `8911482314296b867af6ddfccc1f6252a8ce3dd78e4443a577a926460bb90da7` |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_PLAN.test_plan1.v0.0.1.adls` | `446cba7cdddff6b1e58ba9724240b632297257f5f16fdb08d421cda065d15728` |
| `Example/openEHR/task_planning/openehr-task_planning-TASK_PLAN.test_tp.v0.0.1.adls` | `c121d1cf9e9b43e0f737f741426e1eb7f67732d8a5c824bfb8fbd1d258cd8dcf` |
| `Example/openEHR/task_planning/openehr-task_planning-WORK_PLAN.breast_cancer_treatment.v0.0.1.adls` | `233f96d888f048c47d293466d24d5f16d3366ae2fe2c2e43a2e95a1d67cb01db` |
