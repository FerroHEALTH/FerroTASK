<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: bjornna/gdl2 test resources

Vendored verbatim by `scripts/vendor/gdl2-test-resources.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `bjornna/gdl2 test resources` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/bjornna/gdl2>
- Pin: commit `139ce841b15cd9547737dc203ded3d2cf50cea2f`
- Fetched: 2026-12-09
- Layout: the upstream paths, unchanged
- Files: 31 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `d1063cb6e1ee45a19d5e90753d0ce0316511baebb47407bf0ce32096116f5ef4`

## Licence and status

- Repository licence: the Apache License, Version 2.0, in the repository's
  `LICENSE`, vendored here verbatim.
- Not for clinical use: language-feature test cases of an interpreter, never
  clinical content. FerroTASK uses them for development and tests only (owner
  decision 7), and the server binary carries none of them.

## What it is

The 29 files of `src/test/resources/`, the language-feature cases
of the Cambio GDL2 interpreter (the preserved `gdl-lang/gdl2`): guidelines
in the GDL2 JSON form with their inputs and expected outputs. Their expected
outputs come from that interpreter and are judged against the GDL2 text,
never trusted (docs/architecture.md section 14). Read by the GDL2 corpus
runner of the testkit.

## Files

| File | sha256 |
|---|---|
| `LICENSE` | `b40930bbcf80744c86c46a12bc9da056641d722716c378f5659b9e555ef833e1` |
| `README.md` | `8643c72f37c206d7965694287f3b5c2dba8d763bbb381a6c968ac4379eb7de08` |
| `src/test/resources/BSA_Calculation.v1.gdl2.json` | `7d6cce4bf06ea019bbe6b831a26c79d23bccaca701b20a1e53b65a0e17ef7ef0` |
| `src/test/resources/BSA_Calculation_fired_rule.v1.gdl2.json` | `8d31bbc7916e81897cab92d5e29ab674c05f002831d2a5ea455d80344406c74d` |
| `src/test/resources/BSA_Calculation_test.v1.gdl2.json` | `d3a2afac8a833398071249502cad0b2a23ed8c4f7aa52016fcde36c2e2991b53` |
| `src/test/resources/BSA_Calculation_using_create2_test.v1.gdl2.json` | `418e71996ef760100cd91c8d7915f211f37cedd5fa046b55579dbf7375f7594c` |
| `src/test/resources/BSA_Calculation_using_create_test.v1.gdl2.json` | `65d34e3bcf68862dfcc3215c7ec2752cf098614cf1418e85fd524cf9045980e5` |
| `src/test/resources/BSA_Calculation_without_when_test.v1.gdl2.json` | `e122b1a6256289b47d73c414829ad7a40d136be9225f36f506b4fed35e2319fb` |
| `src/test/resources/CHA2DS2VASc_diagnosis_review.v1.0.1.gdl2.json` | `5aef9de9330d910ab0a8a8475a33909d79401b0f4b0169c54f54bb0704521c09` |
| `src/test/resources/DAS28-ESR_Calculation.v1.gdl2.json` | `e1fd6e9158f16157b7aadb00c838257719afe29af616e416ecaae6f07e8c916c` |
| `src/test/resources/Default_action_test.json` | `aebfe296dbc0fa48aa1cd6613ff64084351d0906bb69cebcfde3699352fcad54` |
| `src/test/resources/Set_dv_quantity_value_test.v1.gdl2.json` | `c44a3fab3a750e5700bd17b713d60eb9d4b3d95d7a95603b0e7d6120ce55a5b6` |
| `src/test/resources/Stroke_prevention_dashboard_case.v1.gdl2.json` | `960dd1d9a4d3177b9758cdd289fef2eef253333d2f92e3968e946ae79cefb396` |
| `src/test/resources/Sum_in_assignment_count_test.v1.gdl2.json` | `2244216b65d86235d27030c9dea755f1104ae297693246ef5e716f592531dc87` |
| `src/test/resources/Sum_in_assignment_test.v1.gdl2.json` | `38192d7273c4373f3c3fd023b6e8ef96ca7c53e46155f653c69ebcffd7dbd0c8` |
| `src/test/resources/Sum_in_condition_test.v1.gdl2.json` | `2a498503ba1b1b8afe1d19e19c2aa771043f12924de0d38c117b268e2fa18325` |
| `src/test/resources/appointment_test.json` | `60ba31e865fa739f6da1a4ebff5dd1493ae92a640319a042664632f89a3a97e2` |
| `src/test/resources/appointment_test_expected.json` | `896f740c175847218824b1539d982b4065cb1fc969affc8bbdf4c6f1a5a667da` |
| `src/test/resources/continuous_assignments_test.v1.gdl2.json` | `99524db7389a80001728833ef2af9a56db447bc5c5cba22dbd8bff7c276902d6` |
| `src/test/resources/math_functions_test.gdl2.json` | `ed305ab52abf052d1042dc35c3b30949de2d6bf746169d722a726e04c8a9c109` |
| `src/test/resources/medication_request_test.json` | `e243234e36f60081e6c94830eaff661eb730c5196ee7b33c22deb86b7b9f86a9` |
| `src/test/resources/medication_request_test_expected.json` | `026a9085ea15adafd7c3783b7b87882d00775f1846a0d7615c33166e6bbfc6c8` |
| `src/test/resources/use_template_fhir_appointment_set_datetime_test.v0.1.gdl2.json` | `20762aa30b01920f6c04c1824ad42b13046b9798dc25512ce8a7995812beeb50` |
| `src/test/resources/use_template_fhir_appointment_set_with_calculated_datetime.v0.1.gdl2.json` | `48dfed54398b7d1ca05c84ff2db5688ad45c95d9c18d259ea2d5be07174f3336` |
| `src/test/resources/use_template_fhir_appointment_set_with_current_datetime.v0.1.gdl2.json` | `2fca2e716489f56407022b6898a60bb863f8948894cff736d42dfcfc8a7d4cce` |
| `src/test/resources/use_template_with_fhir_resources_test.v0.1.gdl2.json` | `b48265481913c097c17f8e859491057b9b2a68b3da64d1c3c0d63e245a9d4220` |
| `src/test/resources/use_template_with_ordinal_test.v0.1.gdl2.json` | `e81a47ff442bdaf314e8a12edced6ed0fb09173734ffb61c08d72d07e3c39710` |
| `src/test/resources/use_template_with_quantity_set_calculated_value_test.v0.1.gdl2.json` | `aa73489b0c860bd9daaf9f101c7d3acb3d28643543e8663fa41feb4c0da741e0` |
| `src/test/resources/use_template_with_quantity_set_value_test.v0.1.gdl2.json` | `4071760678a5b26531ab8499a53c78f47a650e6fce0e11dbfcff7c4ff5b6687b` |
| `src/test/resources/use_template_with_quantity_test.v0.1.gdl2.json` | `2d2f82cee0d5ac295bc5419088d123ab451d7f746f263c8ef1f8fd193466b80f` |
| `src/test/resources/use_template_with_quantity_twice_set_value_test.v0.1.gdl2.json` | `7bb0ad7a6a49e5a17fb63599338939f874476cd3abb1008711de7d3c593c17f7` |
