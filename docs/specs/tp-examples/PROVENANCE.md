<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: openEHR TP-examples

Vendored verbatim by `scripts/vendor/tp-examples.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `openEHR TP-examples` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/openEHR/TP-examples>
- Pin: commit `74a458e8573ced3301a02a7a9e939697994ddd9b`
- Fetched: 2026-12-09
- Layout: the upstream paths, unchanged
- Files: 81 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `25fb890b865b1ea9f6cbff204fbac4d9ce4edb6b0f9202c90b9f3fcce11fcfa5`

## Licence and status

- Repository licence: Creative Commons Attribution-ShareAlike 3.0 Unported
  (CC BY-SA 3.0), in the repository's `LICENSE` at the pin, which the script
  checks; the file is vendored here verbatim and the licence is kept (owner
  decision 14).
- Not conformant as published: the JSON task plans do not conform to the
  Task Planning model (upstream report 13). `patches/111-task-plans-conform.patch`
  writes the four task plans in the form the patched model gives them, in
  the ignored build copy only. They are scenario input, never test oracles,
  and FerroTASK writes its own TP cases from them.
- Not for clinical use: example scenarios for development, tests and
  demonstration only (owner decision 7); the server binary carries none of
  them.

## What it is

Seven Task Planning scenarios (nutrition, intensive care, infection,
stroke, external work tasks, outpatient and eye outpatient), each with its
narrative, diagrams and example plan, and the issue pages the TP project
wrote while modelling them. Read by the authors of FerroTASK's own TP cases.

## Files

| File | sha256 |
|---|---|
| `10-nutrition/TP_Nutrition_Screening.json` | `c99952827747f768e69f33bf29e115a28f71ba332ce6190736d68bfe90c4d714` |
| `10-nutrition/images/NutritionRiskScreening_Drawing.png` | `f9a8ed9400436786ebcbdca62b45de3f41cd400b653adb2872282b9078701769` |
| `10-nutrition/images/nutrition_mna.png` | `b60140dca8261826ff5571a41e6188b716bc5216927ab1b6a06839971f1799fa` |
| `10-nutrition/images/nutrition_must.PNG` | `b6673b1a06576b4b0d342023cdc42c515bdae2531e44a6d1dcf5d4ca5684fe90` |
| `10-nutrition/images/nutrition_nrs2002.PNG` | `9816698da496809f606ec00feb4fb607d74f7e6c5dc092fc81fedf8286e4d082` |
| `10-nutrition/images/nutrition_nrs2002_final_screening.PNG` | `e8d01afc247da1bd56f7ac6956c273a6cf5a90196a5c9d198653475b78695972` |
| `10-nutrition/images/nutrition_risk_screening_v1.png` | `c9ab473f4d9117f499fe69ebbb01e15d08bc0859d2a2c585fef0f395975ad80b` |
| `10-nutrition/master.adoc` | `86cfb8a898ec20011a3e6505dfc87224e73dc1ab3cf53c3252da929d457f178f` |
| `10-nutrition/openEHR-EHR-TASK_PLAN.screeening_nutrition.v0.adl` | `fee1d3e5b5f701646939d902138108453005af7b57783c60c88ab99f413447c0` |
| `10-nutrition/resources/nutrition_risk_screening_v1.cmmn` | `f1dd0a05d41ca37a72002e6d043a9e994cb726e1f03d99a9454c1188adbfef9d` |
| `11-intensive/images/nems.mindmap.png` | `3c34847a7331d1032002df1b91e474b09ddcb56db0a30caa27d73784fa79da11` |
| `11-intensive/images/saps.mindmap.png` | `f4c304e93b1a86d80d0d6e713ac74380400578a7ff5620294731be5f6c732256` |
| `11-intensive/master.adoc` | `2a1820bcb8c5028075074e79485fc85e1a0fca75561ac90b16b6e4b164d0853c` |
| `12-infection/images/infection_monitoring_assessment_at_discharge.png` | `71738ff70c2f9f7280c3066149ee8829f7b4fa8f833385ed47ce037347d201a8` |
| `12-infection/images/infection_monitoring_followup_after_n_days.png` | `fc6a06fe8c34d76ab081bddb137f4bbd0fd3aa65318ca6279f850b864774f3f2` |
| `12-infection/images/infection_monitoring_followup_after_n_days_cmmn.v1.0.0.png` | `696e17b8de01e4862ebe50929f9608c0d6cc8c1a4c8b5d7d701495ad07e5c863` |
| `12-infection/images/infection_monitoring_followup_after_n_days_v1.1.0.png` | `9506295a737ee69105b240fbea7bd2d142eede11a356348c51dc63b32141363d` |
| `12-infection/images/infection_monitoring_followup_after_n_days_v1.2.0.png` | `a40995aa489adbe96670b12423f86778ce6836a8f0d623844dac1e6cbeb25e7f` |
| `12-infection/images/infection_monitoring_init_process.png` | `e2ae7887bdd7c1b66ae2afd794c0f19c0fab0861afe72ced642dd5ee4657566b` |
| `12-infection/images/infection_monitoring_overview.png` | `6bdefb31f2e3eaf13a1c55ec753e3c3eb1d6d8eb09675e1f4117ef4325ab9546` |
| `12-infection/images/infection_monitoring_overview_cmmn.png` | `468232e6258e8448eed1c078b069bc7fc8ae4eec096f2fcd73bad02a4aa31526` |
| `12-infection/images/wp_infection_monitoring.drawio` | `81ea9357021c6f9b9390b7ff028a5aac0e82fe3cd273dae8760c04dbf1a726f0` |
| `12-infection/images/wp_infection_monitoring.png` | `b8edcd753517432b9a82cfe43dd2cd5493097319664345e60242338a0fbca592` |
| `12-infection/master.adoc` | `4e79652728f72cd68cbccaddba6c0b41978ffeab3e12849093bd58f2201040c6` |
| `12-infection/resources/infection_monitoring_assessment_at_discharge.bpmn` | `49950a6e8ca2aee0942899d4a616de132deb96faf2345e7d2c9623cfa6869a7e` |
| `12-infection/resources/infection_monitoring_followup_after_n_days.bpmn` | `628a38bbc081a3e7fa4e3ccb905214cd9307d8dad339f0baf7f59f54fb355f03` |
| `12-infection/resources/infection_monitoring_followup_after_n_days_cmmn.v1.0.0.cmmn` | `989af29ffc8c8ed11353624e078ce69bf4375f3159a8f8e7e6b975b667a99fb2` |
| `12-infection/resources/infection_monitoring_followup_after_n_days_v1.1.0.bpmn` | `936550cb38a6f271b9051211b11d6f4f31fa2be97a1151703ac1604d68a2cc17` |
| `12-infection/resources/infection_monitoring_followup_after_n_days_v1.2.0.bpmn` | `13e83fdebc7eef6c0cd6b2466b61c752e67eaff1373319b55b671d76af3ca509` |
| `12-infection/resources/infection_monitoring_init_process.bpmn` | `d2317e3a519b8a35f09891209b659a0dda89d8dbf18cff2809ae6f29fc751576` |
| `12-infection/resources/infection_monitoring_overview.bpmn` | `a97f759e894e19343da70ee7dfd5e3da80a3c696e57797383d69f041eb57bdf2` |
| `12-infection/resources/infection_monitoring_overview.cmmn` | `a1b4cd64798d23b584a9bf0aebe8f8ec53e3ca8c63c2578851a0b3eb353e2cc6` |
| `12-infection/tp_infection_general.json` | `0acac6f8700ab2240324a5ed762536329f35d2d92b2e797f1d765b5813a9b1d5` |
| `13-stroke/TP_Follow_Up_Stroke.json` | `23ea9a986060764e42cd3997837d07414d6d42b8d8b0a5fd8e03e08414f49308` |
| `13-stroke/images/stroke_management_naive_version.v1.0.0.png` | `6c66cb2909b0198116b6c2b918de31f6f69ec8c5bec0a46219169b1605fce342` |
| `13-stroke/images/stroke_management_naive_version.v2.0.0.png` | `3461db27be4b5ddf51c3367bccccbd9f5e77b60e5afabcea58785f16ca486940` |
| `13-stroke/images/stroke_management_repeat_version.v1.0.0.png` | `8cab4f95442e2ff82a3a4550d717caf03d79e86d49f1c369d0fe65ba1f753653` |
| `13-stroke/master.adoc` | `d41e89ec7d8a7e02b0bf1c10d2decb9d940c5e538636d21b3c0e06787ac956e1` |
| `13-stroke/openEHR-EHR-TASK_PLAN.stroke_follow_up_ward.v0.adl` | `0f89b445c2a36782978bb91921c127cd2d107fd0cac7f0ea9da824321930a0a6` |
| `13-stroke/resources/stroke_management_naive_version.v1.0.0.cmmn` | `a0ada649e3201fd162dd682cf5e9276363c58b0ab05660b38a9c485960219da7` |
| `13-stroke/resources/stroke_management_naive_version.v2.0.0.cmmn` | `8f5bf19abe3f274b7dd719e23c4146421921ea124f5528422ea29ea8859826b4` |
| `13-stroke/resources/stroke_management_repeat_version.v1.0.0.cmmn` | `ecc2d2cb12c594122bdb1e55b958a3c74b3e16188ea0bbcb1c5a654971fd35fa` |
| `14-external_task/TP_External_Worktasks.json` | `463d96ca8e73e60f285d88b4750e9f9d971b36a57724ef339902f72e4fe7ef3d` |
| `14-external_task/images/request_radiology-2_workplans.svg` | `0d10044b19d4b9dad6619d2a79445ceee8f70ce344d6b8e5d2a2a826428bf2e6` |
| `14-external_task/images/request_radiology-cf_step_system_event.svg` | `a609065e27ed53f4859620c999b159ac56beba3ac0dc07305f65eddf3e9ad9ce` |
| `14-external_task/images/request_radiology-statediagram.svg` | `d4e10a1e4903bfb28606338492f7938a3b495daf4d786e63852b69bf829f07ff` |
| `14-external_task/images/request_radiology-tp_overview.svg` | `8f8692163d81c082934df6b19848d66ffc2c235dbce153213ccbfee4f41317e5` |
| `14-external_task/images/request_radiology.xml` | `0a63b7aa7578506213e2d7cf070c8bff4bc1867e4e0dd9c038cf045f44b7d7c8` |
| `14-external_task/index.adoc` | `b3a668c1d5940f7962f7f1e353139ed7b12cd3913764170368e1d9674fa50a43` |
| `15-outpatient/.gitignore` | `50a95af13a5b2ed0b72fb0a1489904f3ac840b23e98a657495893e260450a8e8` |
| `15-outpatient/images/hip_workplan_pattern_draw-OUT-SELF-LAB-RAD-Contact.svg` | `aca2f18abcebe58a0c5d05f68bec44ab5a4c18fdee4389b7e44ba4a87eebcb98` |
| `15-outpatient/images/hip_workplan_pattern_draw-OUT-SELF-LAB-RAD-PLAN.svg` | `2c5745d3159a882e6ca23464abc260a373207eec8af9159c4cc19686b535daf3` |
| `15-outpatient/images/hip_workplan_pattern_draw-OUT_Next_01.svg` | `728b5e2edc3c9ee88d3624945075ab7ddff25b75b47f7ee8b55dc11f587abda6` |
| `15-outpatient/images/hip_workplan_pattern_draw-Stage01.svg` | `85bccc2352fdc75afe40e83e21d7816b282ee7eb070a065e0d02a4e3aeb4a717` |
| `15-outpatient/images/hip_workplan_pattern_draw-Stage02.svg` | `6f236952739c6dbcc8d0f1b974571d1dae9950d17537a1b187da4c29686c003d` |
| `15-outpatient/images/hip_workplan_pattern_draw-Stage03.svg` | `a92d2721a7c973853df2b9d5c9f0cda0bed814444b22feb6208bf7a8945c9d3f` |
| `15-outpatient/images/hip_workplan_pattern_draw-Stage04.svg` | `d6d07554b58a3f5d89ae5507944b09cb440f6288fc60ea750daac008bf55f256` |
| `15-outpatient/images/hip_workplan_pattern_draw-Stage05.svg` | `830d482b599ce95413c46cfccd4daef8edc5d20518df8ea5c09cf6fc53cd300a` |
| `15-outpatient/index.adoc` | `f5752dc4cd0772613ba4f1f4639c113cbcf0f84b55d7c9467a9caa6044a772d3` |
| `15-outpatient/resources/drawio/hip_workplan_pattern_draw.xml` | `1cd32f821595cfd506c4f238516282231d38cbc5e259db1c204ace370b1c01ae` |
| `16-eye_outpatient/adl/openEHR-EHR-COMPOSITION.taskplanning.v0.adl` | `b2f8e9caa6aeeae99e92487fa5bb26b6ec05e7d6cb98d6c437eaa724ff77adf8` |
| `16-eye_outpatient/adl/openEHR-TASK_PLANNING-TASK_PLAN.outpatient_administrative_data.v0.adl` | `054fa978ff22831a1ef80ed81ed58b0383be9de2adb43b424c7c2aa44d2539b5` |
| `16-eye_outpatient/adl/openEHR-TASK_PLANNING-TASK_PLAN.outpatient_administrative_settlement.v0.adl` | `f97ece46573f28bc07b06abc8bf3375437710472eb30615e52378323517f475f` |
| `16-eye_outpatient/adl/openEHR-TASK_PLANNING-TASK_PLAN.outpatient_attendance.v0.adl` | `e04c46ddc26ffa5603af50bf0f4c657fe4c13db0e3c43d3f328ce01d6c4e77cf` |
| `16-eye_outpatient/adl/openEHR-TASK_PLANNING-TASK_PLAN.outpatient_consultation_physician.v0.adl` | `1253feddb0ed5111153733255147049440c8ef2adf6d0db2b96854bb7918f69f` |
| `16-eye_outpatient/adl/openEHR-TASK_PLANNING-TASK_PLAN.outpatient_encounter_eye.v0.adl` | `64c4eaba130e6027de6d8bd291d0711ab6391ee3c8daa6eb04cc3c0c212e4019` |
| `16-eye_outpatient/adl/openEHR-TASK_PLANNING-TASK_PLAN.outpatient_preliminary_investigations.v0.adl` | `e3c78d713b2c9233af9a5eab3dd4bde7c358d567fb90d37c5718322b954fc21f` |
| `16-eye_outpatient/adl/openEHR-TASK_PLANNING-WORK_PLAN.generic_work_plan.v0.adl` | `8ed975fcb7166fdab33aa7753230bb282c3c11c35e07132723118efca2243959` |
| `16-eye_outpatient/adl/outpatient eye.t.json` | `24a3817188223bfc5c201b35ca00547b74ea1d3ed0a66b3d0735099be925bef0` |
| `16-eye_outpatient/images/WorkplanEyeOutPatient-FlowOverview.svg` | `417b7b43640dbb8344574c38c47f23312f5878413f4950265556d2139957314d` |
| `16-eye_outpatient/images/WorkplanEyeOutPatient-TP_Overview.svg` | `53b840f4602b454dfcfc76d69cbc94d810381a071a4422a8f7249607e36db69e` |
| `16-eye_outpatient/index.adoc` | `3e381772a4fb0babd95e2099e3889f2ac94015bf12b7c7c586b9f35fbc47caf5` |
| `16-eye_outpatient/resources/draw.io/WorkplanEyeOutPatient.xml` | `ccc0b29473bf756656f73cddfc776be52348236c198f41eb46fe6c4a7b396fb7` |
| `LICENSE` | `3f941b3b89cf7b8370ceb83cc76d2120d471b58735d8ca60238a751a48d7f72f` |
| `README.adoc` | `86220c68ceefdd36bd049002c5cf99cd99d422eb611b033a6bed34fc16e2f6fe` |
| `images/tp_system_request_callback_pattern.svg` | `eec40c9ea89c4f3bad8cb268e2f26f690d285cd8c493945f07bed94f9880a9e6` |
| `index.html` | `350629181a1b84b966c48b7d128ed317a9e5937bbe64fe5efb9364f7a3be18ad` |
| `issues.adoc` | `06cd3667601385012b7d78a98686e38e7caec8f108a80cb6e095bf6346e0c435` |
| `issues_callback.adoc` | `eaa21a4ebe2b17a6e523284ef8876d8230ef94504ceb169540a621545b360df9` |
| `issues_datatypes.adoc` | `35303235b2c2c7aff8799113016351b7961787a365e53fb4500cc8d6f2fef987` |
| `issues_tp_references.adoc` | `bc8e6176a43f2b269518adea41ce27847fea7353ae7a889d7be55ebedc4b0825` |
