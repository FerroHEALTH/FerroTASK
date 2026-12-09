<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: openEHR PROC (Task Planning), Release-1.7.0

Vendored verbatim by `scripts/vendor/proc.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `openEHR PROC` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/openEHR/specifications-PROC>
- Pin: tag `Release-1.7.0`, verified to resolve to commit `4b367a8f305169b4477beb2d037c6b63c75f19ab`
- Fetched: 2026-12-09
- Layout: the upstream paths, unchanged
- Files: 473 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `20382b9e2636e55495e308c169079234cbca6e63d2502059d7af8dceb68306d3`

## Licence and status

- Repository LICENSE statement: Creative Commons Attribution-ShareAlike 3.0 Unported (CC BY-SA 3.0). The file is vendored here as `LICENSE`.
- Document statement: each of the five rendered documents says "Creative Commons Attribution-NoDerivs 3.0 Unported" in its front matter.
- Governance page statement: <https://openehr.org/governance/> ("What's
  covered") puts the specifications under the Creative Commons
  Attribution-NoDerivs 3.0 Unported licence (CC BY-ND 3.0) and the
  computable artefacts (UML, XSD, JSON, BMM) under CC BY-SA 3.0.
- Governing statement: CC BY-ND 3.0, the stricter of the statements, governs
  the text (docs/architecture.md section 2.2; upstream report 12, issue #110). Using
  the text to implement it is permitted; publishing a modified copy is not,
  so these files stay verbatim and a correction is a patch applied only to
  an unpublished build copy.
- Status: RETIRED on all five documents of Release-1.7.0 (2024-08-06), which
  the script checks. The development line of the component is PAUSED: "the
  specification will not undergo further changes unless exceptional
  circumstances arise; specifications with this state are not recommended
  for new implementations, but may still be in use"
  (<https://specifications.openehr.org/governance/change_process>, lifecycle
  states; SPECPROC-56). The normative text is unchanged since Release-1.6.0.
- Not for modification: FerroTASK implements this text and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  text is wrong, a patch under `patches/` applied to an ignored build copy
  that is never committed or published.

## What it is

The Task Planning (TP) text FerroTASK implements, marked RETIRED
wherever FerroTASK names it, with the Decision Language, the TP Visual
Modelling Language, the overview and the process examples beside it. The
class tables under `docs/UML/classes/` are the source the model diff test
compares the generated `openehr-proc` model with (docs/architecture.md
section 4.1). Read by the TP engine's citations and the model diff test.

## Files

| File | sha256 |
|---|---|
| `LICENSE` | `3f941b3b89cf7b8370ceb83cc76d2120d471b58735d8ca60238a751a48d7f72f` |
| `README.adoc` | `027295905d98202981e3828570f4d17367c8ceb77f455c53994e8231063ca922` |
| `computable/UML/openEHR_UML-PROC.mdzip` | `ac92d76388afde12343d63cc63ada9165cfe549029d9d2dbe12ee49654543505` |
| `docs/UML/class_index.adoc` | `f0f917e6e460c6d4a486f899c43b67daca021d3e86b28072990393a29d318e23` |
| `docs/UML/classes/adhoc_branch.adoc` | `377b62bc6ced95cbef5ed22d9a639b493cd39c34993329af287096e4793897a0` |
| `docs/UML/classes/adhoc_group.adoc` | `f0c05da2274c8dc98c4b84979d363cb234615e6a10879fd95ca805fb924abc86` |
| `docs/UML/classes/allocation_status.adoc` | `d50445fe88ecb641def88547d2d9d43bca896ddc6bc5bdc7ab11b7febfb149ad` |
| `docs/UML/classes/api_call.adoc` | `518c3c392d5df0e02eba02893ec30c0f77ef112d1ee42a7962d4f98fc2cbf81a` |
| `docs/UML/classes/archetype_hrid.adoc` | `53464f68452e52e22f38606fbb998990ea3ef0f62e92ed6fe4c6c9df95e7377d` |
| `docs/UML/classes/boolean_context_expression.adoc` | `a937cf8bd1bf0d8a0b02a8c4431e3b20fb944a43046aef02343894fe36bb25c7` |
| `docs/UML/classes/calendar_entry.adoc` | `c45cd2379dedafae8cf5fcdae5bdfde2984298559e8aa5f1028edcc64bf11949` |
| `docs/UML/classes/calendar_event.adoc` | `eae9c95dc8099c619255ae6fa1ed8a5526e9f7045b3f3173967f25c2fc696c00` |
| `docs/UML/classes/callback_notification.adoc` | `86fb796934673ceda04e51bec68e7099518e9fce8a81004f43b7d3aef386dcf3` |
| `docs/UML/classes/callback_wait.adoc` | `a5406a3a4ea8c149f2869f506f59bbf28f4c3037582889831d1d9219cc61a4bb` |
| `docs/UML/classes/capture_dataset_spec.adoc` | `0b1897cd6b82babf902f9ce57f0781219eaa9bb973be1c1421778a3e488ee90a` |
| `docs/UML/classes/choice_branch.adoc` | `309cff257f327396f0f1701b88574255009f067219ea9d9c3546736aee4d26d6` |
| `docs/UML/classes/choice_group.adoc` | `91261ccb340dc5e0f640c75c2725504a1a95a560ade0d498026e901b961bc91d` |
| `docs/UML/classes/clock_time.adoc` | `239ea7b6faaf8a9bee2b1235580d1fc4257abfa3eef4e78b1a0d910faa010145` |
| `docs/UML/classes/concurrency_mode.adoc` | `95e32b7765d6b61ca7fdbfd55469ad5a6ce800d3cb7a624d7486091dcbf4e0a5` |
| `docs/UML/classes/condition_branch.adoc` | `6db809d1007d0d7a9900a267b999e2d3cf81607559f18557599a2d87a8bdecd4` |
| `docs/UML/classes/condition_group.adoc` | `7e3d5f54c8344fa102fcc2e43d52d8bda8655884a10ba31c0dcb6f4c3b0474db` |
| `docs/UML/classes/context_constant.adoc` | `918375b5d7c1abb3723ba923cd4f1b3f895d53b7c6ba75f54d18122f443d185e` |
| `docs/UML/classes/context_expression.adoc` | `49a32cc891d359d4e8a929c75ab87cbfa7964c0cc3ee3fef23e243f7d2c081bb` |
| `docs/UML/classes/context_value.adoc` | `d42d7808552a2b6d68a7756ed1a41804c3d7072c5d1112af9472ba5efb35fda4` |
| `docs/UML/classes/context_variable.adoc` | `73225c598af380f8918dc48d1ec1a2609a83f6c0f0c2c143296cb16ce98c9721` |
| `docs/UML/classes/continuous_event_variable.adoc` | `8650eadc8acc5692b9b30a086db4821fb3890757aea0f17f3bd487206f8df3a1` |
| `docs/UML/classes/customary_time.adoc` | `3c3a46c941331be87f9fb298a6be8aeed6d29a4be7433a3f2de7ad2a41221d15` |
| `docs/UML/classes/dataset_commit_group.adoc` | `880963f68975abf567b1cf5892e1987c0d7af4ace2a9358c50a23ee88dce4c18` |
| `docs/UML/classes/dataset_spec.adoc` | `e1971a3431ed42559eafd72bd918fe10052415adc42d7f0dcd6a2705887462ee` |
| `docs/UML/classes/decision_branch.adoc` | `75a2529ce03b778b3c6365516735159b0d532f925f203e1a2ebc99b2a69c660f` |
| `docs/UML/classes/decision_group.adoc` | `74b6cb36fbdf926292999263e569e23737718269200481f57a043562295d72bf` |
| `docs/UML/classes/decision_logic_module.adoc` | `17646bb6e25b5d7c3429362d5ef5da5cdd652461ad5251bdfa21cc6ff997ab6e` |
| `docs/UML/classes/defined_action.adoc` | `8c3d7ce71188c8425a2ff73f065579291c6f5bfefd3c2703687cefdedbf6f2de` |
| `docs/UML/classes/dispatchable_action.adoc` | `abf94383b72c51aeae379a8d58f4b0f9972527578f2f63b88acca698aa4dda47` |
| `docs/UML/classes/dispatchable_task.adoc` | `558172044e2182df8fc7db6980f1e9cf8878c09e64e46f561884d770eb919f85` |
| `docs/UML/classes/dl_data_binding.adoc` | `74e9ab090ba52173fa85821bf5dfcbe5079dcde6d2d8de4f5fcf0274ea2b449c` |
| `docs/UML/classes/dlm_input_section.adoc` | `9443c3a852b94c7febd2bbafafc8cd8f80295744012038536d43844be550217f` |
| `docs/UML/classes/dlm_preconditions_section.adoc` | `fa9478c73dfcbeb864c88b2ecb24541e63d74de7a56bb8ca3346e3e252658472` |
| `docs/UML/classes/dlm_reference_section.adoc` | `2deb734078011a393b59e475316c54c5469aee712d6efe9b9ca880a79150ffe5` |
| `docs/UML/classes/dlm_rule.adoc` | `3a43b6cd4ce32c082199596ad27c990b93ca6a65d89b0be480d9d6ed8a4df089` |
| `docs/UML/classes/dlm_rules_section.adoc` | `d9a2ac4eb4463513c877ff54f04a378b690f5935efa827def60fa38df50965b5` |
| `docs/UML/classes/event.adoc` | `cf6ede18a47fe7405fac254b91e6b303a21d5f805da185576a21949179cb70b6` |
| `docs/UML/classes/event_action.adoc` | `fc657f43e0a3abdb9bc48d74a44bea953f230d5c45a42265f1a811e1b91ec9f0` |
| `docs/UML/classes/event_branch.adoc` | `8d06a40aae2dc9c5f2a3bdb2c2362403683fc2ffe14c5326074c6ca26a764df4` |
| `docs/UML/classes/event_group.adoc` | `cff1108ca2cf40598ff45eccf64508006e20817ab11e9c9aab455293df466487` |
| `docs/UML/classes/event_record.adoc` | `410ed3ec97aae944e2eff236e08e3485861d50e0246f928d71fc092b501d8107` |
| `docs/UML/classes/event_variable.adoc` | `d5c8451ee936a959682d21d2ae233e7d1e2afc0c0e7ef909b2ee67c2ff6d2a87` |
| `docs/UML/classes/event_wait.adoc` | `946d01059ff54d5b1d600fb88a8ec3f40c78a3b665df6804f1d7b7670b72154b` |
| `docs/UML/classes/execution_rule.adoc` | `3d2bbb25de7a2a925977902b831d9258138a215d1c36153267b6996b06a4bb6e` |
| `docs/UML/classes/execution_type.adoc` | `d040de7720a69dd9302a8c0f983e60ef250132011e4f25cd12c86de72ab4dd51` |
| `docs/UML/classes/external_request.adoc` | `52cb546bfd8a91632d677921f4f371d37c99e0b09ea5be3d15751f14a39bdb49` |
| `docs/UML/classes/external_variable.adoc` | `e399b7ac6db2f5caed9b767fd3ff4220342b2238cdaf97b6c58540cdae404bfe` |
| `docs/UML/classes/hand_off.adoc` | `f7b46c7923b2a04e06d93aa7954799f316bc3183e7b61d92ab18d7af7038467d` |
| `docs/UML/classes/i_task_plan_definition.adoc` | `19b015a7bd082deb7937130bd4ebcc384b669a23cecc8a6ca78fdbef702a8f25` |
| `docs/UML/classes/i_task_plan_materialised.adoc` | `079d27ffab9f71542fd8e9d47d33764b073b42baf51b7ad7b016186bbdf1266e` |
| `docs/UML/classes/i_work_plan_definition.adoc` | `5e8aeb95f663d65275139545f38be9fa1ac8a6312affaeaae269f7b05a58ebec` |
| `docs/UML/classes/i_work_plan_materialised.adoc` | `53b29434aabe14ef503c6d2e6310f3ab0cd39df8cb0ba29945f1a53da845696d` |
| `docs/UML/classes/linked_plan.adoc` | `3bbe98e552a5b9140fb40acaf837a575907c2a49f0539a14d4fdac7f38829686` |
| `docs/UML/classes/local_variable.adoc` | `f9807506350801113b119449e4718ed5937ddbfe5473ebccd7b8ff0b6413ef18` |
| `docs/UML/classes/m_allocation.adoc` | `90cf1618bef7021a755ce1b6f1a1cd2094562cc7c7f273ff463acd416d8532d6` |
| `docs/UML/classes/m_calendar.adoc` | `5a7e5b67ff016ff21cd30f81bb707c869408c193f20522727e1ebae4d7dfa227` |
| `docs/UML/classes/m_callback.adoc` | `a5b2713acef620854848633aa9401c607244ab26d2e2ca89680e1936273d3133` |
| `docs/UML/classes/m_capture_dataset_spec.adoc` | `d1c001294457ce88585dce64a904c9bfdfe8cfaa34acd2ba95c042ce17e19b3e` |
| `docs/UML/classes/m_condition_group.adoc` | `efa65f95c6bf3b2c666e08c327cdf1e41b8c99da25652440986285a58ce870bb` |
| `docs/UML/classes/m_context_variable.adoc` | `7440dcc92750902063e7348c7edad6c4eb455834fc55e61afb6b980a4f57ad8d` |
| `docs/UML/classes/m_dispatchable_action.adoc` | `3b5340199861db525f77f882f911a65de5455a8b41b818c442aa9b46a25bd502` |
| `docs/UML/classes/m_event_group.adoc` | `6a637d96676339a93243c5ae58c0de48166c00318895139c8f6231b6ffae2fc0` |
| `docs/UML/classes/m_performable_action.adoc` | `1078325c8a6a4247dd201eba709c7a70b67ef16699c4842e0f5466f5f16ec8ef` |
| `docs/UML/classes/m_performer_allocation.adoc` | `2b0b16b82df387d1ab4ff8800a345ce348fb57616e7f71e57503c26344a662c2` |
| `docs/UML/classes/m_plan_data_context.adoc` | `64618d3e3bf7709e5c9e424400086484d2696ed012210b5d99dc5899af44e80f` |
| `docs/UML/classes/m_plan_item.adoc` | `fdbfb9a956647cd0082e4b6334461098dbd62f93ee54d81e9d6a9f2dabf6a768` |
| `docs/UML/classes/m_resource_allocation.adoc` | `6c2c417cc2432bf90442cb7f23c6ef35d03cd64c817565357fa68706d0b6a511` |
| `docs/UML/classes/m_review_dataset_spec.adoc` | `ee064ede5726c415aa31024f8fc3bddac913faafce79201d30806e82e04184b8` |
| `docs/UML/classes/m_task.adoc` | `b8c4f2eafd7207634b615cd8322ce412c69dc819b596b1c389e3f7bbbd1a72b4` |
| `docs/UML/classes/m_task_action.adoc` | `2485f7030b2404e8e519032d09229708013db1a652c2c7b79c70f6138a283b3a` |
| `docs/UML/classes/m_task_costing.adoc` | `4008b9e7b0a116607eb751ef2e3a6cff4423bfcc1af07a97e15c5361ed628271` |
| `docs/UML/classes/m_task_group.adoc` | `7497c5944792fd3297ae88869e963a380ac6f1016e925286311784457b812b7b` |
| `docs/UML/classes/m_task_plan.adoc` | `664553bf3ae1a51144b8932fade1fabe55c3f2b7f36a8668640a18b888f03b8a` |
| `docs/UML/classes/m_timeline.adoc` | `b3e98b97412e353faadf0e878d094cffd1266198299fada3621c6d541827d31b` |
| `docs/UML/classes/m_work_plan.adoc` | `468d7bee5975f4774c8f4b695a948bd8cb733b9a61634c539e611a3437b214a8` |
| `docs/UML/classes/manual_notification.adoc` | `f2fab09e86867618ae6adaf3195d54a9e6b0a0e33d6543437c65b5ca1adbdc26` |
| `docs/UML/classes/order_ref.adoc` | `4e42696697821da849dab24d3029b9d22ca5e45e8c9280da07a55057728d5db6` |
| `docs/UML/classes/override_type.adoc` | `d8d88013c5d4585ece6328e23ea1dc69dfc26e74d8c4af3c6cd2705cd6831b7b` |
| `docs/UML/classes/p.adoc` | `53d2d4217eb885724162a633f895d2b689f2930675869531006dee60f7c69121` |
| `docs/UML/classes/parameter_def.adoc` | `2e1cd3093cd0b66d673c6a2bc6debf43dda9e19fda0029d3fcb34fa9879a7a83` |
| `docs/UML/classes/parameter_mapping.adoc` | `b45c8e7e8d666a615a147e585abaf378f63ea3d2e542d903583ec0ccb3049911` |
| `docs/UML/classes/performable_action.adoc` | `82cd347c5f9e7aeb40d4297ed72b5753ceded83fe5d01818ef0751866622a91f` |
| `docs/UML/classes/performable_task.adoc` | `a693a7bd187add27be5af16596f95ab01324dfcb4b0f37b597b2b9e873d06cc1` |
| `docs/UML/classes/plan_calendar.adoc` | `1b934ef11c3a68f6e359acc910cd3b03744c42f7eaaf271d0d453d402e2c2335` |
| `docs/UML/classes/plan_data_context.adoc` | `c87283149cb87c5ddb0ef545a11f52ec04a26e4f9667ef21fb66c4c08e777f63` |
| `docs/UML/classes/plan_event.adoc` | `9a3e9fb55032ef2b7bd86fbb970ede707a792f917bb65dd2a467d8f2d2fbd398` |
| `docs/UML/classes/plan_item.adoc` | `4d27874787d67624c0d5046cde229b5b4992448d9c13417c09846e82bd9d1de7` |
| `docs/UML/classes/plan_time_origin.adoc` | `57665a78bdfc4daa0132d2414d1b030869366b5d75f4997b3d61ed6e7c7f2a9d` |
| `docs/UML/classes/plan_timeline.adoc` | `2c7c5d58dd0fd0299b8723716402a948516324a47b0250472cc7aa68355b5211` |
| `docs/UML/classes/publication_reference.adoc` | `29a9b0f605e3d87a859c2300e26dce060914e51d0859bb109921fbb9f881df55` |
| `docs/UML/classes/query_call.adoc` | `90c57c53965b63fe9e77289eb2e54321dff55af99dd016c89f09e9dcf124e0c9` |
| `docs/UML/classes/reminder.adoc` | `7bb3651b01c81840eb6536d02e951fa7e5bf9a08a5b21e3a8bc258cc553c1fad` |
| `docs/UML/classes/resource_participation.adoc` | `6a94c07054a1e1e7a67360f6675cba04334abccf29018c9adf613bbbbf0d9c78` |
| `docs/UML/classes/resume_action.adoc` | `f6f1d224b2095e7e00a33fa1caf10b42b9ded4a606d930e1f68e30085a1aef8f` |
| `docs/UML/classes/resume_type.adoc` | `fbe92db9972ee9420c06b0ad8f302c9ca5cc56ece07b70678cfe44a641d5d946` |
| `docs/UML/classes/review_dataset_spec.adoc` | `cff370a63d40b90c2c268ccf9d4280a309f1a99556f0f81d6d65c0b3714f2a74` |
| `docs/UML/classes/state_trigger.adoc` | `785ba03bd0a765673bb98dc0ed42841129d5d34aa7bc4a4c8e42abfe6d69e624` |
| `docs/UML/classes/state_variable.adoc` | `2e4d6d0a8ac9b6a9f203bbace4996c4d129f86ce19bbe1542583bf557519e48b` |
| `docs/UML/classes/sub_plan.adoc` | `d5f3c94da7d98b88e728caa2b6be0ea1d0242fc3515791f93656f895da300668` |
| `docs/UML/classes/subject_precondition.adoc` | `28d8e875f0b4933134a9b0683ca8fbd9b6523f600d3bf20c645883092de6749f` |
| `docs/UML/classes/system_call.adoc` | `5884f908e491939608f6efd6c77ce30fc2868f44ca1d7c5a6d3ed46e2b42d80a` |
| `docs/UML/classes/system_notification.adoc` | `79768b62d858433802e37f088fbdfbc215fa788b53cee1119bdbeeb84def2ae9` |
| `docs/UML/classes/system_request.adoc` | `80eb2f674d01bf8e1a0edba1ecfce5d5f57be5407bcfd44b442ec900ebeaed08` |
| `docs/UML/classes/t.adoc` | `bd4c494f92fec1da97b5eb93d52e8c756366ae3bd7c80df81eb6965581d5c686` |
| `docs/UML/classes/ta.adoc` | `147a5fe4e4eef7a9062cf1dcac69ebf3c7d5d620cc09ac36d36fb3c98b4984d7` |
| `docs/UML/classes/task.adoc` | `7136d243d9c27232410c42b002a5e63317c54ff08ddb0eb1be97e1fefda3ce56` |
| `docs/UML/classes/task_action.adoc` | `800100efb42725b437dfd3dc36344b88a4444abb237cedc134d2da5491f6b29b` |
| `docs/UML/classes/task_costing.adoc` | `c3883730c77a683a15d2478bd83b2f7a5467143e37a715587337163746c8382d` |
| `docs/UML/classes/task_event_record.adoc` | `a772211d09e54cf9e5f325f8eef2942524abe888558a7c39e354626c51b2f223` |
| `docs/UML/classes/task_group.adoc` | `a120a6979b85ab62960e50d017165c967200025d8ea42df167da4320d23d7e18` |
| `docs/UML/classes/task_lifecycle.adoc` | `dd394573cbd7faf3eca08d8a098d22e2679089c3f7b934cb7545bb59f1ca2915` |
| `docs/UML/classes/task_notification_record.adoc` | `2d58efc73f65e5feaf276275680034c1c4897bcd9a1fc05af002cb4fb9bc2e0e` |
| `docs/UML/classes/task_participation.adoc` | `89bbb65a798abdaaf883edbeddd1e527ca97460c55b085b951a19e27982aebc7` |
| `docs/UML/classes/task_plan.adoc` | `4db7d904c382d986988c6b1a8af06048c8c7d7abc38cea3c505de052593cb54e` |
| `docs/UML/classes/task_plan_event_record.adoc` | `55793320ecd44de3ff90d60389a6e3acc728c71782c864f5d184eef31a56fe3c` |
| `docs/UML/classes/task_plan_execution_history.adoc` | `66725388fce16ef52d39daede060e8dc00d13cc1499dcaa393b6947e9a82741e` |
| `docs/UML/classes/task_repeat.adoc` | `608f37ae64997c72c3047d62ed02fbf970bfcd64b86653bbb64f405b15fefd3f` |
| `docs/UML/classes/task_transition.adoc` | `6271d4d78bdfc677d4e296a19d2b50bc369a5ea4516a7627d61181e03b3afa77` |
| `docs/UML/classes/task_wait.adoc` | `52e2474314c1bf2517bc6c08674aa0b780ceb5cbb1c4145cf3523e6ed3b43e49` |
| `docs/UML/classes/temporal_relation.adoc` | `9f48f61836440ad60d9df470a1132ba3560ae9335064ec7ca807949b1dcb4de4` |
| `docs/UML/classes/time_specifier.adoc` | `2864d51d1eb8c3df1df5e4e6e951eb97e4dffb7eaea35742f04839cb8dda2e3f` |
| `docs/UML/classes/timeline_moment.adoc` | `10fdd091d14b568ad1b21c5f3ade27c5a1f7ab88340456a37c36e746d1c751e1` |
| `docs/UML/classes/timer_event.adoc` | `d3bcebe5a2a53af02dd85124bea5cd9faf4526cc91fd58f7feb514681df8f866` |
| `docs/UML/classes/timer_wait.adoc` | `d5aceb08212b1698e39cd9e4b9b7930d540c9edb503b45d251db66ef4727b117` |
| `docs/UML/classes/tracked_quantitative_variable.adoc` | `77ad072931f31e962504df1080e86325985fac430bd5d3da259b6526ff53b045` |
| `docs/UML/classes/tracked_state_variable.adoc` | `37fed2894fd0c6220f5929838f5063a27fb5678f2b11234a542f5c4dfefee063` |
| `docs/UML/classes/tt.adoc` | `b7af7596646fff049b7862309bc3ee42e9b101e74aa1a1a1b13eb7cb20789a05` |
| `docs/UML/classes/value_snapshot.adoc` | `710400a714624f31d40eb64d8dc3c8cd0ab9a93be79122126cec5aae9a848229` |
| `docs/UML/classes/work_plan.adoc` | `bc512276641a67a1431d5bd7c47f91abd4abb91686d3119ab1057b0d4b339f4e` |
| `docs/UML/diagrams/PROC-TaskStateMachine.svg` | `8e0f59916f41e5a63b49ccb4a3eefe3331ae9202e0e1c6525c2a4a97ba2faf85` |
| `docs/UML/diagrams/PROC-decision_language-packages.svg` | `18f71f5fb6415ef473b2710e332d2acde58cec1b358b7332239f56128a0a3963` |
| `docs/UML/diagrams/PROC-decision_language.concrete.svg` | `8dfeac4caebc7b423bf808e4582e510230ea69305496b2ad0373cdcae78e6cd5` |
| `docs/UML/diagrams/PROC-decision_language.dlm.svg` | `ba07e813bc6a835c9fac109f9e1619ddef2c685c059344ebcf948662fdc59c50` |
| `docs/UML/diagrams/PROC-task_planning-overview.svg` | `ca4071e65de710f0924f8a465adc8ce69b49c045f14840f06f26d8d72643552c` |
| `docs/UML/diagrams/PROC-task_planning.definition-actions.svg` | `72e43b0e998456d986d23d0018b80330628a392966b64cb2bf082866c37405b5` |
| `docs/UML/diagrams/PROC-task_planning.definition-callback_wait.svg` | `495b5ade3bf717eef9fb82d412ff0281bc7dd9b0f56c8b7d4f4b10591908cdb9` |
| `docs/UML/diagrams/PROC-task_planning.definition-context.svg` | `b4f49996ec2e5112396ac27c3ce12cb12526b4a9a60a67ac51b12e889b47736e` |
| `docs/UML/diagrams/PROC-task_planning.definition-dataset.svg` | `45792fe14405785a9659cdf12b04df8f0e484c240087654c4d63f01bf67ced50` |
| `docs/UML/diagrams/PROC-task_planning.definition-decision.svg` | `8bbeaf31a1429fd264cf9a6f207a87a4b9df16ce17b461b7257392f7184a469e` |
| `docs/UML/diagrams/PROC-task_planning.definition-defined_task.svg` | `23aab98561164de868c314e5303abac8212ddea72d397b2c2ecd080412808362` |
| `docs/UML/diagrams/PROC-task_planning.definition-event.svg` | `5772bcac74ba0ee3ef77b96871d2ee31fd35b094620afe1cc0895b7bbcc347af` |
| `docs/UML/diagrams/PROC-task_planning.definition-order_tracking.svg` | `dd3624649fb57bb7f4546a98388ef80825c602f48fa29873556a8acb1825a782` |
| `docs/UML/diagrams/PROC-task_planning.definition-structure.svg` | `2ef22ee65596c4a86ca3f2056d39ce3be5878cf484e431e6e73abd8f8fc8d06d` |
| `docs/UML/diagrams/PROC-task_planning.definition-time.svg` | `8988a4ca6febcb1556ea46f5f9f31c395e867a2cc45295ce49a09edfed778326` |
| `docs/UML/diagrams/PROC-task_planning.history.svg` | `edded27461c078bc0dea37281d3a03e22b8add2c33b9d4df96fd776cd4111b2d` |
| `docs/UML/diagrams/PROC-task_planning.materialised.svg` | `d1674193536f3f8f4751b2b31c76f95ec76758ecb7ea65dab4d897143809a7cf` |
| `docs/UML/diagrams/PROC-task_planning.service.svg` | `b211a2b4c3cdd5fc8202436a2e50503d38e2a821aef882505fca91a0fdf3e26e` |
| `docs/decision_language.html` | `edb429234f62b12895a64b7d4f551ec7d85a34c81bdbda4afaf758b5a7bd7aae` |
| `docs/decision_language/diagrams/EL_design_structure-explicit.svg` | `749579612451c421f0c090d3b17638b946e4d090f89f45d178cb92e2bff87dd6` |
| `docs/decision_language/diagrams/EL_design_structure-explicit.xml` | `d8bf423fbafb9733c3dceb55e5ab13a650193dc520573574cdad64a95195a54b` |
| `docs/decision_language/diagrams/EL_design_structure-implicit.svg` | `b6de40edc2693c3a9bdaca94d5ecd6b00e20b4b2bf63ecc0ab1ed6c4e4d2e454` |
| `docs/decision_language/diagrams/EL_design_structure-implicit.xml` | `6cfb41d1c016afa124b56634cbfcc14cc9421f9b4a4d7ba89ec73f01bf6ceeda` |
| `docs/decision_language/diagrams/EL_language_structure.svg` | `40c026cf0efe4c49c241a9c69e14c8dd25edc62635db8821a74bb46afbb6207e` |
| `docs/decision_language/diagrams/EL_language_structure.xml` | `a213c84566c4d0ec1f98809bae2110b7b5d1d00aba2cc9fef71c2900e9f2c3a2` |
| `docs/decision_language/diagrams/artefact_scheme.drawio` | `09e4771c6ff5d67c6df04f48295eaf1345e1b1491673e6c61512477ee76842e0` |
| `docs/decision_language/diagrams/artefact_scheme.svg` | `0e4814eb4a3815858ab3b3ef61a0202f623e36926e3492ba25676f0a69f258a8` |
| `docs/decision_language/diagrams/conceptual_artefact_framework_detailed.drawio` | `053c1fd1cffcdb7adbe06c7c20f6d37174cb577a2ef9240ec43fcb570c81ad76` |
| `docs/decision_language/diagrams/conceptual_artefact_framework_detailed.svg` | `fb7f0e895bad86d3614cb9eba3de755c59cd00e005045e264149dea036ed915a` |
| `docs/decision_language/diagrams/conceptual_proxy.drawio` | `f813ac70e8bc702e494a114bac38820fac4c5a277a84c14797c5626317043ecb` |
| `docs/decision_language/diagrams/conceptual_proxy.svg` | `827fb200f0fbcca0b9ff4a17366d7e1bce026752efe7b4deaf433516206ddd10` |
| `docs/decision_language/diagrams/conceptual_service_model.drawio` | `83da4f3b927c0d790e1a9101b7a9d3563aea45757c42f46b311b8a4776b1334f` |
| `docs/decision_language/diagrams/conceptual_service_model.svg` | `54fbf43721a5e175f7b01f6ff7b49c76d51a79f8eb3c832cfc049c46b36211b3` |
| `docs/decision_language/diagrams/data_binding_taxonomy.svg` | `311a5ecb3cfc18707a888b2ed6955dc4a614a02e9ed59404833f03223ff4f09d` |
| `docs/decision_language/diagrams/data_binding_taxonomy.xml` | `c4aa4bf98bd666915470648b1d7fe172443f6cec491466f94f2047dc2401009a` |
| `docs/decision_language/diagrams/dlm_execution_model.drawio` | `ce70395730dde90811aa023cd111609caa63e12ccdc564ddaeb67c799b3d11b2` |
| `docs/decision_language/diagrams/plan-architecture.svg` | `8a495b79ed909a6e7ca0012796692f88d6af5e5b7ccc84688ee447f0a0ee21bb` |
| `docs/decision_language/diagrams/representation_basic.drawio` | `467da47b400cfe175b5c732c3a74a01f9c5a35ec424e744d3df241e1a450521b` |
| `docs/decision_language/diagrams/representation_basic.svg` | `e8c65b1ab08e3029a7b35df25c978163b184627b7a4444b4cf9e823a60e176e4` |
| `docs/decision_language/diagrams/representation_naive.drawio` | `5cac527b316a057ec7a227e3e08113f77eb3798a7fab8d2151333e032bbfe9c2` |
| `docs/decision_language/diagrams/representation_naive.svg` | `da6852210f00ec7ee4cc7b108724f165a36fcdedf6f699e83fa4f0878d8254cb` |
| `docs/decision_language/manifest_vars.adoc` | `a630114f1f13beb0d7eb9aaff14d9c79112bccaa297c694c377afc6ab7c94660` |
| `docs/decision_language/master.adoc` | `6b203bfa6bfb7aaa2aaf974f25a76c1d4eabbde56c16b3ac5cd86f820d927811` |
| `docs/decision_language/master00-amendment_record.adoc` | `fee6fd78dba6ac2dd7dace78d0356e8aa49054e93a2354bdf0b7b06e35a9eea2` |
| `docs/decision_language/master01-preface.adoc` | `6c08ea7348a389b4d446122b851189bd0fec231124871cc1f83bf92ae8872be7` |
| `docs/decision_language/master02-overview.adoc` | `9104362b6689593530c124b90994d2b05c8b0d7a5d5929f1e29f2c1c26d53608` |
| `docs/decision_language/master04-dlm_syntax.adoc` | `829048dc8ace2458ed2bebebdb98cd0b6646c4e09f2b88e358c1ea521d26a320` |
| `docs/decision_language/master05-dlm_model.adoc` | `1b68b860a350f030f7b04187766bc3dd53f5a03ff533015c4a3f2c089e79be02` |
| `docs/decision_language/master15a-dl_statements.adoc` | `a32ad52388b0b0ba125d49e4cfabe77121d1f732ec9bbfc5e74d4d5678edf30d` |
| `docs/decision_language/master16-dl_module.adoc` | `bb2012fbd5ec760f6b6016ae2343d6640d3c72ecb32b0011191a785674e95b11` |
| `docs/decision_language/master17-terminology.adoc` | `6f240446f93c10d01793bc38e05479966a3f3cf8f2616e347f6a898874741485` |
| `docs/decision_language/master18-data_context.adoc` | `b0234c7495cada9ae4574d1e2c0c07feb09fae03726fe517b59bfa6c3788aa59` |
| `docs/decision_language/master19-computing_context.adoc` | `3e11b1535fe2175cae2dc2be0f01fc8a589c192401b613befe777cb6500ff070` |
| `docs/decision_language/masterAppA-syntax.adoc` | `7f798c8c3c8f3f7cda58d06a83ea73c88ea26dddf1126c1aa5dba3dbfb453244` |
| `docs/decision_language/old_content.adoc` | `636f6d8c5db07c6cbca795e52b0c5948a6100d3dc2b27616f7e54e837a9dd420` |
| `docs/openehr_block_diagram.svg` | `7025efc55609d3f6f6097a5a2bf8f78dc6fe3d12231c61ecee552ec8f032c1e7` |
| `docs/openehr_block_diagram.xml` | `9ff6d3be85d6686e90d755dfd2adbce6ef5f975e9177a415c50cfcc778ce92b9` |
| `docs/overview.html` | `a535e47b26982fe9c2b75f51c3b29397d74d717b54ec599621e47f1a96cd4287` |
| `docs/overview/diagrams/Fox_SDT.drawio` | `199078e1b09fb7254d56f2170a5de49f7867df4dbacb9e964d88b7295fcbf593` |
| `docs/overview/diagrams/RCHOPS21-simple.drawio` | `4179657efa758f01d6586c399be818795c2550bf70b30a7ea703a261d931d605` |
| `docs/overview/diagrams/RCHOPS21-simple.svg` | `aff40ac792bf89fc3cf38d7543a074a82e6ed216d7508be09833b1675955f14b` |
| `docs/overview/diagrams/Rector_model_interfaces-openEHR.drawio` | `dbdd356ae9a9149b6ff0d1f7bd456ff1818b89aaf00a9d85145703d6070ef455` |
| `docs/overview/diagrams/Rector_model_interfaces-openEHR.svg` | `5be0c042d6c5c653f62d7af878f67c27a0b717894aef12a6cbb16f5b58feaf69` |
| `docs/overview/diagrams/Rector_model_interfaces.drawio` | `cf4ad90ea8c8cc1b3c93618d1d57a7b03c6c2cffe54cfef4d91af3e7733d177e` |
| `docs/overview/diagrams/Rector_model_interfaces.svg` | `7f7621d31026400b750e39f3eaaa0b5c919f6ebeb3c2d1e688b98fa8ec887f6d` |
| `docs/overview/diagrams/architecture.drawio` | `9a0515cbcf9d827ad9fb882b617c3382752b0514d3c17a503d7608f59e0ce563` |
| `docs/overview/diagrams/artefact_relations.svg` | `e315c63662440ab75f632a27bc7a79a5e12b6a9551b08062692879ed80aad44e` |
| `docs/overview/diagrams/artefact_relations.xml` | `439b470d1858ecf191ba03a7cd198260db4f287d551e02df719026225121dcf5` |
| `docs/overview/diagrams/conceptual_model.drawio` | `99a287a0e71b83ed7bb212045d702837b195cacf17d21fc154766fa1a305381c` |
| `docs/overview/diagrams/conceptual_model.svg` | `c9663a03fcc67c0f7e112175843437c9e469030fd97d73f453273e32922874f3` |
| `docs/overview/diagrams/distributed_plan_execution.svg` | `8ae3b1782629fb81b034f8260b9e9c5dc538bd0ffd433b048386a5f9ad0bd0be` |
| `docs/overview/diagrams/distributed_plan_execution.xml` | `75ee722732734f6cd1a661976a5c13cfab45511ac959be769f5ed190ae707449` |
| `docs/overview/diagrams/gdl-architecture.drawio` | `0680f95bfbe8b833b938cf93d6574fc38f9f985fc6cb9f3b947cb92a40c0d712` |
| `docs/overview/diagrams/gdl-architecture.png` | `12bc23cfcb5315e9207c61e428a59e9316aa5b887642e3e2d78f4446fff714e6` |
| `docs/overview/diagrams/gdl-architecture.svg` | `a085ad9222790238b2b817dc45d24957fd9c075c502768b3b58397237a435592` |
| `docs/overview/diagrams/plan-architecture.drawio` | `ebadff11c051176b0b1c2acbb30c6e32b490935b1eed1598b3ad8c4336b5eb5f` |
| `docs/overview/diagrams/plan-architecture.png` | `dc030e5112266f77aadfc1018e91c99b1b49dd7f4732f9561c3e907e1c613d84` |
| `docs/overview/diagrams/plan-architecture.svg` | `ad858bb50c9041ded91b832d70f3d4d4a83de0682781cd8b3dc0a7c429b14e23` |
| `docs/overview/diagrams/simple_plan_rule_structure.drawio` | `3153146e159d832c45a0239f0c3e8b294f8e2729fe97fb36e912b491ca16a03d` |
| `docs/overview/diagrams/simple_plan_rule_structure.svg` | `7e7042d9d46109326e101cf2cb1ac5ae73211c4034683b91214780fe1f868f73` |
| `docs/overview/diagrams/source_artefacts.drawio` | `7c33bdf28bd2e3888135ccba146d5d4b98b42fc8eafa12a575d9c1585f8f72c0` |
| `docs/overview/diagrams/source_artefacts.svg` | `c96181a17f4a2e4d1e0c86d85639218f85e93d678dffc843180a119ce5c85f81` |
| `docs/overview/diagrams/subject_dataset.drawio` | `606fbe5844494611a64ca812f3084c3150c404cce77cff9e2e4f959c750aa1a3` |
| `docs/overview/diagrams/work_plan_structure.svg` | `56570f8d5485fb4ab636f1460740bb492bfc25c8e091743ab390e0e04804350f` |
| `docs/overview/diagrams/work_plan_structure.xml` | `952c5943511271c0310ceb8e79192686bb6f84af28dabb37f4726c79c972eca8` |
| `docs/overview/diagrams/workflow_execution_paradigm.png` | `d90342283cbc1d8291ce342fe72e6875c5318cfeab7aeac19d84de6771fd8ca9` |
| `docs/overview/diagrams/workflow_execution_paradigm.svg` | `5b2bc678fdd13c4c275e5ce7bc6af42fc36f644b7cb9a26f1e7a3b2ae62e145e` |
| `docs/overview/diagrams/workflow_execution_paradigm.xml` | `19e26153771836a14dfcd5a9d4dc707eafcae0a9ed0987ddadd22c545ed84954` |
| `docs/overview/images/cha2ds2vasc.png` | `5631dbb4f27ccd40dfc1e7735d52541dbd4234b44fda83540d13a19b4d5b9674` |
| `docs/overview/images/cyclophosphamide_instruction.png` | `d86f668ee5cad403dcbf7ea0aa39d9f5705e2ff8f8c1e8321cd3fd1e7d1a4b10` |
| `docs/overview/manifest_vars.adoc` | `b24ae2e3366841057efd4b959e8d20cd67125b9183fa0a31532880c387f82cfd` |
| `docs/overview/master.adoc` | `44d32acd585808de8ff9a8fc5278f888ae33c14bb9bc4d48dbda09c411d0fc8f` |
| `docs/overview/master00-amendment_record.adoc` | `97af8cdd4b7f88ea19d3f0a2882f8e30bd8de18fb2131c5ef8360c7d0ec53532` |
| `docs/overview/master01-preface.adoc` | `1524a3de036c9e03448467d07a39c3efcd9aaa6c0f5f0b9dca3de68cebce74a1` |
| `docs/overview/master02-introduction.adoc` | `94593ecf07ac8eac8ec417da7f39f01bc6772cd61586a26252fcba1c41ce4e5a` |
| `docs/overview/master03-needs.adoc` | `d2b13570e68adfdd5fd516c7a0f0c57097a6bef9ae5dc67e86bb1ba1b5e4a102` |
| `docs/overview/master04-artefacts.adoc` | `d42e7e9312cdeb96b0188f5ae8952739ab1cfcdded814398f3db3b7ae4d8510f` |
| `docs/overview/master05-deployment_paradigm.adoc` | `f63dd620c758bb1a8e28401e430aa03c01b568bf5ee71b70d0d7b332dfea3097` |
| `docs/overview/master06-conceptual_architecture.adoc` | `9b9c1c8533a00f70bf03fccba215818009dd64e8d91e2099a7558c137ceca3f4` |
| `docs/overview/master07-deployment_architectures.adoc` | `27bf38305f2edc53cef47a273ec4c2adf5d2f3059ca2ebc4efb38f4920236a3b` |
| `docs/overview/masterXX-subject_proxy.adoc` | `e6cd26cd435f432c513f755f7876fdddfc523b7d21315d5da4940deeefffd1b8` |
| `docs/process_examples.html` | `3436af8572efe63e6393bbec7b4602014fc9000e2ab3d6c6723b383a92710ba7` |
| `docs/process_examples/diagrams/ACEP_covid19_severity.drawio` | `682350897dc6766c4ef435de27e29ec4b4675470c7c5b81bfec469a3b82ad556` |
| `docs/process_examples/diagrams/ACEP_covid19_severity.svg` | `f919607e2111614b4f9afba700e909bf43cd0b6475751f9829eda8e9df55bd3a` |
| `docs/process_examples/diagrams/NEWS2.drawio` | `f2d7126474779462502def66e6ec19f36a8764df2a89991d3bc2ecfe47c0c214` |
| `docs/process_examples/diagrams/RCHOPS21-admin.drawio` | `5c3574e7d5279c512769e84408f3ef2b479ec55628b69433c19d59a075d59d6a` |
| `docs/process_examples/diagrams/RCHOPS21-admin.svg` | `bd92ac478f4f7a6e8b32f90d1f59739902b3830b65bab3bb57360383e62ac467` |
| `docs/process_examples/diagrams/RCHOPS21-pre.drawio` | `9fd3a4db5a7e5a83d515e13b0bb15becc803b9a6c2e14d4e420fff9dd9ebff29` |
| `docs/process_examples/diagrams/RCHOPS21-pre.svg` | `829792093cb15430f83a3580ffb8ea3d4098c70f1d829c04c2aaf86fbe4ed5c6` |
| `docs/process_examples/diagrams/breast_cancer_chemotherapy.pdf` | `724ecbc197dd8156a98047a6624961e33e7084f2b3be2bed3ff09e010392e83e` |
| `docs/process_examples/diagrams/breast_cancer_chemotherapy.vsdx` | `15e9fd4191a7d6dba5887eef7b6909f73fcd623f5c0fddecf82c7dfb191beac9` |
| `docs/process_examples/diagrams/example1.xml` | `df75234f27d208113c48cb7a36d6461603fccece8b7bc730d5c683980d71de59` |
| `docs/process_examples/diagrams/example2.xml` | `cb4d65f983ceb25121206a0a6ca057817b8456b9d3f3c3ed9f387331a8eb236f` |
| `docs/process_examples/diagrams/exception_task_plans.drawio` | `23e573276feb61b1c7cae026fd8fcff0ed9db4cbbcb73be74e618d2d2a35c2e7` |
| `docs/process_examples/diagrams/exception_task_plans.png` | `50e98bea9a7521e0c75b0726ff963b6f63271ae5d0e081e2a02c89dc98cbb611` |
| `docs/process_examples/diagrams/exception_task_plans.svg` | `cd7acb9216c4d01ac4d00f904da282d88b3f374f71a0b712302801c0112662c6` |
| `docs/process_examples/diagrams/exception_work_plans.drawio` | `289746e7cfaf0681994f39f4a9cd1ed78804099f83d15187d85bb7a20ed679f8` |
| `docs/process_examples/diagrams/exception_work_plans.png` | `1ff2870e56bf3d3ffcb0c95beb7d63273ef4dead88b6aada1e242c990100646c` |
| `docs/process_examples/diagrams/exception_work_plans.svg` | `bd6349623b03ea3539829d23bfbb0e9487b1dfd169e679a4626169da9f4960f4` |
| `docs/process_examples/diagrams/order_coordination.drawio` | `28fd9b122a0ab9048628a18927878e8711a677489058989684e9d69ef9f8c050` |
| `docs/process_examples/diagrams/order_coordination.svg` | `4b6a63ffcf5a2862b70f70a2edb09acb2e045517d1785b1a8b02b6e25c94c007` |
| `docs/process_examples/diagrams/outpatient_eye_clinic.drawio` | `84f3c4ffe64f1d1366cb1b5e574502bc81e9b165c34ee84fa06116775548c276` |
| `docs/process_examples/diagrams/outpatient_eye_clinic.svg` | `4a4707c8042d357a54f3788aca3bd5dd1b6b2974c0b84abe261ce7cffd3071cb` |
| `docs/process_examples/diagrams/prenatal_risk_assessment.drawio` | `288808c51cc5f2e163fe70b296e57927b74a972bdd6821717928551e4577ae9f` |
| `docs/process_examples/diagrams/prenatal_risk_assessment.svg` | `29f57daa4fbe80a93417bb42254a588d0163bd4401d484747b28e12e6af80f71` |
| `docs/process_examples/diagrams/prenatal_risk_assessment2.drawio` | `a461496101a46db3bc8944d84f0179f8f826069ee2df8e547d7f9b66a8411c4f` |
| `docs/process_examples/diagrams/prenatal_risk_assessment2.svg` | `1e03e48f45502cba8c0517d1e4f7dda3e293219ab7ec663d908a7f3994fd5266` |
| `docs/process_examples/diagrams/reuse_diabetes.drawio` | `f92c169ee607347ce897ec103b601536f2b09c6020136477539c8681de10805c` |
| `docs/process_examples/images/NEWS2-clinical_response.png` | `6c72409289112d6d4c13ed51bf28d425af485299035e24d39b446d21a6e677f4` |
| `docs/process_examples/images/NEWS2-score.png` | `3a601f024501a87daf6a69432fd8885a93a488152b29fe84fe2bc6859d2aec20` |
| `docs/process_examples/images/NEWS2-thresholds_triggers.png` | `caafb823fe6bcf0e88487f38fa1769c5a33918aa9841bd6d3713d7a628e17268` |
| `docs/process_examples/manifest_vars.adoc` | `852ab4395c69f64a493992cbd4565aa8759d768162815320b45e9606e1e90391` |
| `docs/process_examples/master.adoc` | `b2550e45ce765dd9d4f1c61d7d61e0736062a64802339b241f90fc714316eb35` |
| `docs/process_examples/master00-amendment_record.adoc` | `2e68a9f5b003748b850bb0b00f34a2ddd9cdbd0fa3a64f45b480c52a3ce3a3fa` |
| `docs/process_examples/master01-preface.adoc` | `577ef7e8d868b672a5587c14fb3f54b12d351efb06303d24a44d0b2f636e8738` |
| `docs/process_examples/master02-overview.adoc` | `621ffcdce877ab58916ff7804835500b8162eb94d1d42a49ae6d19d634b54ebc` |
| `docs/process_examples/master03-teamwork.adoc` | `066b4229fcea90fcaca086c9028f18d93d824a5935682c4925d032e5d7db7f2b` |
| `docs/process_examples/master04-order_management.adoc` | `f833d10c0a895d769617ec3aa5fa3f3daac9be75276ff3d043965a2dfd90ab2f` |
| `docs/process_examples/master05-chemo.adoc` | `154eef07afbe9c2d74543c81857bec412f3410fb2be04fce78be591376ffc9e7` |
| `docs/process_examples/master06-antenatal.adoc` | `a6642edbdfdfdae8c8d25dc550f358c571b2e5e07e9bb33d397fea3d64832d3d` |
| `docs/process_examples/master07-cancer_prescribing.adoc` | `aef811810b52c703f684d847b1b4389174ce9c571be797a6fe0d567890ffac27` |
| `docs/process_examples/master08-Covid19_severity.adoc` | `a4575353432b9a8adfecdf63838c96d9ecfcf7d485cd306e4d31e8f03e8439ce` |
| `docs/process_examples/master09-cha2ds_vasc.adoc` | `146d77ae05b0e3892957b63bdce3fa007f005a59ccc9123662a20d0d6e735d19` |
| `docs/process_examples/master10-qrisk.adoc` | `3528e96ae2ba9062566ea0fe03396a4d3b1095a3840384be39f0343fbbb7758f` |
| `docs/process_examples/master11-news2.adoc` | `abd54d17dacc839661a2f432c4f69c9a749e9b2f9bb57b18af3b7c98f24db67b` |
| `docs/process_examples/master12-bmj_sepsis.adoc` | `bdb0c664760df583f67d0ccf3fb069b0d64c43a1896d90f6f0e760dec978ec49` |
| `docs/process_examples/master20-common_DLMs.adoc` | `990d9bee6b5cad35d42b5cc4285f0eebde79c95894ac82eaf69f8a9d59727298` |
| `docs/task_planning.html` | `86f6d1f41057b0935dfef05a2a4aa26879ebfda41b86dfb0677d5a8f667b0f8c` |
| `docs/task_planning/diagrams/IHC_stroke_decision_path.png` | `8e093b070a97f11372ea4af80a3e9113a086f7226df5bab8d802d1d7aadc8685` |
| `docs/task_planning/diagrams/clinical_process_planning.png` | `d095ad0d97f6eb9de924b389ed6829bceb327959add95b2ecbdeae4f47f5d260` |
| `docs/task_planning/diagrams/clinical_process_planning.svg` | `b5f88cc0027dc5f85726b8c050bd333961986bf909ea7c74861c304fbe2f1b2c` |
| `docs/task_planning/diagrams/clinical_process_planning.xml` | `80f3ba8c2a699e00d72c3e60cc4b895f78bd086a2fb87352c3108de6417a86ef` |
| `docs/task_planning/diagrams/computational_environment.svg` | `75dd9c7a690f7d7003bc89b3a38b429e3aaffef9f7970ba284b7b2b2ed2f248d` |
| `docs/task_planning/diagrams/computational_environment.xml` | `89bccb04de2bb962759cc2015c9dd5d0673bad065db511b224a6e2c1498faddf` |
| `docs/task_planning/diagrams/conceptual_artefact_framework2.drawio` | `369a9880c733a10d8cdefc5a3e20b6938b05607d606cc2eb0a94ab44c77b1efd` |
| `docs/task_planning/diagrams/conceptual_condition_based.drawio` | `f292c2f80c46858b49b37486935859eb175dcc333da450400794794f5d75c16b` |
| `docs/task_planning/diagrams/conceptual_condition_based.svg` | `4107aff455904bdc46b5b3763e27a399811fff924904b1e2b5f9558347b1c987` |
| `docs/task_planning/diagrams/conceptual_decision_based.drawio` | `21034d867418e9ed10de724c4f769e9f818a061ab12f13da2465b70f6baffef0` |
| `docs/task_planning/diagrams/conceptual_decision_based.svg` | `9ccce97d52439c7fe0358143d3b299c0afd0bb0e4205de417f1854549369d9f0` |
| `docs/task_planning/diagrams/condition_branch_merge.svg` | `adb40a7dfc42f3fa37fbae3a256743f3db05125b639922cd2fd9f03dc38556ee` |
| `docs/task_planning/diagrams/condition_branch_merge.xml` | `45543a167c0d64be863e783d16f3ecab8811669c0a06f4c2a22ea7e030f7e289` |
| `docs/task_planning/diagrams/condition_branch_merge2.svg` | `3c8e9e05f9b9ae37c30b5851ccb82e9cad375a5551f3b33627de4466d1b310f3` |
| `docs/task_planning/diagrams/condition_branch_merge2.xml` | `8e3993c66343ea91ef1da34c2382de7916609311052712b2d3e1e5d6c1deb37e` |
| `docs/task_planning/diagrams/condition_structure.svg` | `e93373e120bf699d2cbfb33667d5db7f0f97d2fa3a321c80677308d7f00aa828` |
| `docs/task_planning/diagrams/condition_structure.xml` | `1c096d5d3d32040e5b06ad7d7d3a0ee0269eb5859a4f6aaddba115a6f8166b24` |
| `docs/task_planning/diagrams/conditional_all_that_apply.drawio` | `c145e03a108e93cdd65d7e91c9d5e813541b4d6f3527b71d048aaca4d1db1300` |
| `docs/task_planning/diagrams/data_currency.png` | `2f7c07bd8ff967b26259213cf99c0ba3d82e980e67e4e1f94b54050174509bc8` |
| `docs/task_planning/diagrams/data_currency.svg` | `37ad2484732dbd03a2a750ca0dcab1144f0068f0c551888526f7ea036699ac55` |
| `docs/task_planning/diagrams/data_currency.xml` | `16d3514309408288d876e50ae52d313f5b922cf438742682edfdca5c9aaf0616` |
| `docs/task_planning/diagrams/decision_structure.svg` | `5834e60e15f72bab6b4f4c14f7c56775cfb184e61c2d1a857e2f078849f033b6` |
| `docs/task_planning/diagrams/decision_structure.xml` | `96ca26d9a54e61c1a2d8cd23c83ea0d54cd3bb7219e315ef839ad21a472df479` |
| `docs/task_planning/diagrams/dispatchable_no_wait_callback.svg` | `6ca03805937a866cedc2aa7ff7fa225147ab6a25f257dd51012438216b154f3b` |
| `docs/task_planning/diagrams/dispatchable_no_wait_callback.xml` | `66a349b1db61e297665f8d5f8e00fed413ab04e1c7152c3452b523fc4bc5c27c` |
| `docs/task_planning/diagrams/dispatchable_no_wait_no_callback.svg` | `0d1f2b7b94c3bd824b76d2ae14fde23291d69739d71c707023c2f8452ce753e2` |
| `docs/task_planning/diagrams/dispatchable_no_wait_no_callback.xml` | `aeab61e0d53abc31e62d311d0ba9c40beac792cbcb3e122a3194dd6df4cd536a` |
| `docs/task_planning/diagrams/dispatchable_wait_callback.svg` | `a457bac8795f295d0e0020bd12ab2fe39fee505a6636524fd8d04ee073dae6dc` |
| `docs/task_planning/diagrams/dispatchable_wait_callback.xml` | `0837dd9d999267381b02a7b1f53a785ce3fc1c6f5f29e8d22b4c8eae806773e2` |
| `docs/task_planning/diagrams/dispatchable_wait_no_callback.svg` | `585cb1d9f4eed5022176d401ef9bfc7252c1f35933beff5143f52686d6ccf2ab` |
| `docs/task_planning/diagrams/dispatchable_wait_no_callback.xml` | `abd0cc669b5648485fbd11f73af038033999ec82ab53586cca9261c5a03784b0` |
| `docs/task_planning/diagrams/event_appointment.xml` | `cadafd07b3e1704bca3250a905ed88993c3d828efd97d47acfa507a71c7a6695` |
| `docs/task_planning/diagrams/event_calendar_event.svg` | `79b88d2319a8ec11eec73b39191339db21a93449009af9723219db05179483cd` |
| `docs/task_planning/diagrams/event_calendar_event.xml` | `0ea2dcb8f796d2c0d515e57e292e4b31178b81bff0c58426b15c0c0545c53191` |
| `docs/task_planning/diagrams/event_callback.svg` | `e4717a4b8ed6c6bfe5997e88b52a915e2e9bce9d094220b4e3d8b151ff4fe5e6` |
| `docs/task_planning/diagrams/event_callback.xml` | `35730e62bf93a6541eb0b94a09b13dd0df4b2552f3456b1c14988009abc26595` |
| `docs/task_planning/diagrams/event_delay.svg` | `770756628ac01809e1827add10b6c94ef2fbe5b35ee2d076a4616dda2a8e1d9b` |
| `docs/task_planning/diagrams/event_delay.xml` | `d0871cc675634894ed8445a71ab8a6e838159c8490a3cbd45790d1968c70bc29` |
| `docs/task_planning/diagrams/event_manual_notification.svg` | `db174048aa0532d1262eb7eae5ff62aa6fd1afb049a36e388ec93b69b7b765e0` |
| `docs/task_planning/diagrams/event_manual_notification.xml` | `dde79fb8351fca9c39204cded4802fb6d33821f03d5eedf65cc3d7a4324726f3` |
| `docs/task_planning/diagrams/event_state_trigger.svg` | `61947de56d36c429a8947c17798d2a0d18cfcf34345250d46cf151f35a087875` |
| `docs/task_planning/diagrams/event_state_trigger.xml` | `fc99d0e0b84857da40af685950a7efa79586a636b5a69fb0539845d59d1b5b23` |
| `docs/task_planning/diagrams/event_structure.svg` | `22f110bda7169b9e6a5acd5cc9247acea93f0adca34a038f60b5e6523ea5eb77` |
| `docs/task_planning/diagrams/event_structure.xml` | `97be31bc32621fd34284582819960ac47295413b0d9c4ca55239709ef346800c` |
| `docs/task_planning/diagrams/event_system_notification.svg` | `b7331e902b739f14ec122623f3a5e06800048d73422c8848aedbf55547bd34be` |
| `docs/task_planning/diagrams/event_system_notification.xml` | `391a86a350a565f30fb3e52394078aed052562f7502b35313d786994d35e5ed3` |
| `docs/task_planning/diagrams/event_task_transition.svg` | `edb77903ed1987ca7534a6741f9f09ef400c2e95a126b2ffc9b201f5c0a8e9e0` |
| `docs/task_planning/diagrams/event_task_transition.xml` | `9aa903b1c77eb298805acf7d614a3d4c443202a22762a26e33c771930db2c48b` |
| `docs/task_planning/diagrams/event_timeline_moment.svg` | `7a37105cd582865c2d3bb9b3bdf88c0090cebe5c72be671b0db17df3f782abd0` |
| `docs/task_planning/diagrams/event_timeline_moment.xml` | `6c5c125cf2f37bf0fa5e0c3ecca2bb5560eaffd6a7ef92de926133ca782773b0` |
| `docs/task_planning/diagrams/event_timer.svg` | `152590728d74f2ad83d600fe11ea495c44039fb53045d05f5755d2c192ccd2b8` |
| `docs/task_planning/diagrams/event_timer.xml` | `98982f0faa1e4dd4c0d31f2d9a91238c2ac306184dc500655dc7c6d5f2262059` |
| `docs/task_planning/diagrams/manual_callback.drawio` | `dd65c845a543903d03b8e67f15aab1d78877027a4caf764a5a9c6d774d020a19` |
| `docs/task_planning/diagrams/manual_callback.svg` | `df8653e0afa385e281922e7adbd33fefe48f4a4c35b513759ed49eb30ca22752` |
| `docs/task_planning/diagrams/planning_artefacts.svg` | `0aa2742c9da4022424f512af13a108ad6eb9eab3decd3c4037d6a96bfa666895` |
| `docs/task_planning/diagrams/planning_artefacts.xml` | `fc436ced625f3b60c16c2b0bf9e512f6f833f0f94f4c9a270d6e3aa1a4c26aab` |
| `docs/task_planning/diagrams/planning_runtime_structures.svg` | `62c4c2e2852940cb20a9577cbb59f1f14c3eda2c19bb9aedeb27c4c4047712b7` |
| `docs/task_planning/diagrams/planning_runtime_structures.xml` | `849b52b6c61b9d76b963913b2d0f4225a5dc9773459392fd83a23c2cf392ecef` |
| `docs/task_planning/diagrams/progressive_data_capture.svg` | `78d1fda54793e9b411aaf2d0e323bc4af94eb1833834f5d582982f38855d30a5` |
| `docs/task_planning/diagrams/progressive_data_capture.xml` | `375b9bc33bccdf7e5bc6e12d1a129510387e24a415dbc1004f8b8fb8978b703d` |
| `docs/task_planning/diagrams/task-defined_task.svg` | `2acabfdbf2e358b303f75f7cea5ee94adfc636083a0ecd84b128b5150326f860` |
| `docs/task_planning/diagrams/task-defined_task.xml` | `065eadd1315e1415c039fa60f30f644cd5b77d52dd3ce9b8fd77089a3ce4c986` |
| `docs/task_planning/diagrams/task-external_request.svg` | `adeaba01f4950492e25b97f66a0c8cbc0d2e437658852f4e03283ea66b7929d2` |
| `docs/task_planning/diagrams/task-external_request.xml` | `cb6503cc886d24fc198451ed5b8678ed993b4bec76bd9a64c593972316fe9aff` |
| `docs/task_planning/diagrams/task-hand_off.svg` | `0d1f2b7b94c3bd824b76d2ae14fde23291d69739d71c707023c2f8452ce753e2` |
| `docs/task_planning/diagrams/task-hand_off.xml` | `f36a0aeca6346f771c6d0e45e2d8d565d1159104d21fa702c78da16a6e001d0f` |
| `docs/task_planning/diagrams/task-sub_plan.svg` | `c9ffebbaa42bf2f16a7248bde2a25076b48352f542831a616d40a44107611e53` |
| `docs/task_planning/diagrams/task-sub_plan.xml` | `b08371a300276937b90ff29c2420adbefb721e0197a3d014c4c3a75faf604565` |
| `docs/task_planning/diagrams/task-system_request.svg` | `34f755734e76f43796e605f5e9c1d763baf71467e29096aac4944400e0bf794c` |
| `docs/task_planning/diagrams/task-system_request.xml` | `c34930998a2145039fa51dc6148b107d7df3c0198f823c918653f9c6e2506ff9` |
| `docs/task_planning/diagrams/task_availability.svg` | `fed2a162219e11b63e5fa1c97ae2689a68ff1166dc718b342d6bd203b6d74f92` |
| `docs/task_planning/diagrams/task_availability.xml` | `af2ee145ac4cde176ca6519e98198d63d3f018470ed960626ffa2d6a6d868dd3` |
| `docs/task_planning/diagrams/task_coordination.png` | `2fdc7edfa4faf2e6f87197d21ed5d17cc5a2da218fbe47095ccf3c1181dab149` |
| `docs/task_planning/diagrams/task_coordination.svg` | `349c6658667fa1744936a4a59ae855db9f5c9b76528ad39373f37f1be11b9caa` |
| `docs/task_planning/diagrams/task_coordination.xml` | `6173358870343cc9ff9e447a2ed40a388d95f276642eeac6209b4e28ffbdbb30` |
| `docs/task_planning/diagrams/task_definition.svg` | `8e87dc0028a9cf701e4b32fb9328f36b46092f389a96a8a500857f3501681447` |
| `docs/task_planning/diagrams/task_definition.xml` | `b2de939e08f57bc4f3231df807aaec0b261e7ab51e4898cab413a15879f35af6` |
| `docs/task_planning/diagrams/task_group_parallel.svg` | `84777cb7c8887c7fc4ca9cc1510bb592b3a355d51a6f52fec844f50a9838a71b` |
| `docs/task_planning/diagrams/task_group_parallel.xml` | `47b55437e998fcaee3ebd6f620af97cff9f9151026a86302e9c69f5f140487a3` |
| `docs/task_planning/diagrams/task_group_parallel_and.svg` | `f9c0fa95127fd3d89fed67571f8ece7b760d415f6d6c403b50b21e1ddb68df1f` |
| `docs/task_planning/diagrams/task_group_parallel_and.xml` | `e7c9a292556f863984798232a6b8ae7df6080ab6b17d6f26ee1e60b6b2d304d7` |
| `docs/task_planning/diagrams/task_group_parallel_or_all.svg` | `24c34dfb658e7993b820ede00aa6a811c8b5ddb9f8e28cac11511990bf0ac711` |
| `docs/task_planning/diagrams/task_group_parallel_or_all.xml` | `71ac1dfd3f589b82513411dd63bc33e4c17ce780e4985dbcce12fbdefebd57b1` |
| `docs/task_planning/diagrams/task_group_parallel_or_first.svg` | `abb713cc671d4e31c988684492717f6d1e9fa1a24b15d75cd87ba95fc07c06e3` |
| `docs/task_planning/diagrams/task_group_parallel_or_first.xml` | `2d26c047ae9dd51b42bfe490c38963eaa15860876b550d3d7d88df2219d2c6dd` |
| `docs/task_planning/diagrams/task_group_parallel_xor.svg` | `9738766d55310fa44106f6c796f0ad8fc993efd99163ee474f6603e8a4a12101` |
| `docs/task_planning/diagrams/task_group_parallel_xor.xml` | `c94a74e060e3c1680c1dc6c5d16571fa1aaa89d4a25c2f8d1b37573353d2d874` |
| `docs/task_planning/diagrams/task_group_sequential.svg` | `b378b2af0b83d7e4e2f199c000d8c6fb8bd1be297a566b0f2adf1ae5a599ea48` |
| `docs/task_planning/diagrams/task_group_sequential.xml` | `759ba0647f5d1ccfd7d0eb371673068da21f0f9d8be1a6e39b00f7a4f3299385` |
| `docs/task_planning/diagrams/task_grouping.svg` | `4f6f7cf1efd6237cc439f030625cb62d8b2f7dff050cbbf61e9046f171a4bfba` |
| `docs/task_planning/diagrams/task_grouping.xml` | `8358a1eeb3d39936ad636a58004eb899856347174c38e64fe6e563dc2ddf4b20` |
| `docs/task_planning/diagrams/task_grouping2.svg` | `11096624fb7bfaa680c358c6e68ae2f0f76dcab16bcf2ea48392fcc194fe9cac` |
| `docs/task_planning/diagrams/task_grouping2.xml` | `749dbd9711b9bb7b388fe75bffbc6db0c2a2e17225e615fc3a193e49b548296c` |
| `docs/task_planning/diagrams/task_linking.svg` | `96c0f799f80ee2a66f476f8d6b8b3664f3d0486ea08272f79ec40d61ee2e1d9f` |
| `docs/task_planning/diagrams/task_linking.xml` | `af93cfb01e24b21fcae9dc5085926283b97fb182b49eefcf67660599ca294f61` |
| `docs/task_planning/diagrams/task_planning_overview.svg` | `ed4bd430b90f08d9157981624e23cfd1bfb8a8535736fe944333f7d3505e2d99` |
| `docs/task_planning/diagrams/task_planning_overview.xml` | `df2552847c79defc4fa3faae8cb443aeac4807a9c5b735c329db4a3c89179c07` |
| `docs/task_planning/diagrams/task_semantics.svg` | `436715f9a44f88cd2b89f02e293cd5340a7b9c794cbfb7cfb944b21daea8c77e` |
| `docs/task_planning/diagrams/task_semantics.xml` | `66c3bd366cb299f7e1c02632df5c30354d99e7c1d7a97149784f5cc6cd233839` |
| `docs/task_planning/diagrams/task_taxonomy.svg` | `058addd2aeddaeb9fa6e32065140808748d27c85d0556700799b2d7a9fe673f2` |
| `docs/task_planning/diagrams/task_taxonomy.xml` | `dd8c6fa9f861fe982db131dbab400f28f1d68d59fca4a92348240b247fa05ba6` |
| `docs/task_planning/diagrams/task_wait_state.svg` | `e628384893293371bbc29496da16e691caf704ece441b37315727d69b40af1e6` |
| `docs/task_planning/diagrams/task_wait_state.xml` | `decf6c48f8d8d4dd39c13894048f9cbd7bdcc69c5e4b08468c56917460cc5703` |
| `docs/task_planning/diagrams/task_wait_state_reminder.svg` | `533b67ca54053916c7f5290dd38d4f9ff6bc30af37cc0f1855e3b2dd2c6f8604` |
| `docs/task_planning/diagrams/task_wait_state_reminder.xml` | `7a82440e3f3c1081d9da4fc8f169825b5082cca1bf25cedf39b692a819f45221` |
| `docs/task_planning/diagrams/timeline_moment_semantics.drawio` | `4c0ecec1280489a451db657053b0957649f3311298633f3a1ef7d447ed3f342e` |
| `docs/task_planning/diagrams/timeline_moment_semantics.svg` | `8e025eefcca005927b4c923038f43bdc548c28e4871e57976fd875780625687d` |
| `docs/task_planning/diagrams/tp_modelling_wf.png` | `ce3cf9a81bec9e8d8e9ffa17379dff7fbef5d7861095288530e8d1e03483c441` |
| `docs/task_planning/diagrams/tp_modelling_wf.svg` | `7eb9e97e852016016c542714f0dec9d4e77e502627455d8bb55f5e9d27af242e` |
| `docs/task_planning/diagrams/tp_modelling_wf.xml` | `e5451a0dbeeef6e66cf311e0d3cce1a2a8c1ef215b51b7205eb209551bbfc4cf` |
| `docs/task_planning/diagrams/uc_task_callback_1.svg` | `d8c72ec957c002076967107637ebb3e6fdc5bb73612e28a344d59ae94bba2f6e` |
| `docs/task_planning/diagrams/uc_task_callback_1.xml` | `9fa811569b6daab285fc0d1f619fd58152db25586fbf97ff49d0bdd564d6c50d` |
| `docs/task_planning/diagrams/uc_task_callback_2.svg` | `136eab320b112c94689ff18f770e483b24e5d1f84c69312a2d3c2dcf38dc64a4` |
| `docs/task_planning/diagrams/uc_task_callback_2.xml` | `01339f4667dcefc5b8fe70dbc5cdfaf3da0797df79a2a9ec760e304338279382` |
| `docs/task_planning/diagrams/uc_task_timing_1.svg` | `4f2b7f6fa3cd786e1ca0b8ebf4daf226542df863526333a0d7407f6eb24068fd` |
| `docs/task_planning/diagrams/uc_task_timing_1.xml` | `46052aa516255469de6e6935695b67c88294cec470403fed7cbf7408d44b78fa` |
| `docs/task_planning/diagrams/work_task_plans.svg` | `de26876b41c998fc88cb6e56f9bc4a27305970d8594aa0d342363bc81c3e9edd` |
| `docs/task_planning/diagrams/work_task_plans.xml` | `984b2d93c1ee7fead6410aacdb9984fa88aa4e310fbe13e17c795371d27a2fdf` |
| `docs/task_planning/diagrams/wp_tp_hierarchy.svg` | `2d03750350e25d0f2dacf6e7453044c9904a800c850d74ae0643ac1855a05be2` |
| `docs/task_planning/diagrams/wp_tp_hierarchy.xml` | `0ec38b909ed1d3e891ff69c492e4aa862b237eb18c28fdf0227b1dda71d74d31` |
| `docs/task_planning/diagrams/wp_tp_hierarchy2.drawio` | `98d1532ec4d6960cd951f561267a2a05f0bdf6434162a8f6c61c209b64168be8` |
| `docs/task_planning/diagrams/wp_tp_hierarchy2.png` | `8e87afa7cc462f3c52d92c2969c7997796b5643e5c169a420d9f7ae559b7cebc` |
| `docs/task_planning/manifest_vars.adoc` | `7aa79c6eae854102771d5173da72dd7344434d6273aef165621bc4262ff970c2` |
| `docs/task_planning/master.adoc` | `5e0a89e3361d45cb439fb6deaa980cef3696aefc4ade6a1e89e3609b37e70578` |
| `docs/task_planning/master00-amendment_record.adoc` | `3e69ba2790d70086d37f76151695e37600c99f2ab4661109dde4d1019db5ad3c` |
| `docs/task_planning/master01-preface.adoc` | `835f78a72766002274907fa1a4439d201c10b28b3b909383d519883de2e9ae7d` |
| `docs/task_planning/master02-background.adoc` | `95c30c96b77c11f7589dee86326645e08c518f20d4ca93cdce2a3e3ee5004604` |
| `docs/task_planning/master03-requirements.adoc` | `db537871a73a9943f741cb0ee3138e161373ef448f40ecc6cd83259c96f73273` |
| `docs/task_planning/master04-design.adoc` | `24bdfbd469b1d88c5df966f6e34b6802c754e7c46e9417fae89827ad31ec7fbe` |
| `docs/task_planning/master05-model_overview.adoc` | `e130ef30990d54728b0331463300c285d5e162dbb916a7ce776f0ebdf1003058` |
| `docs/task_planning/master06-1-definition_overview.adoc` | `598d673e72cc4e9d31b45062936d69c50f03b53d961bb5cb1b073508adeb48dc` |
| `docs/task_planning/master06-10-definition_cost.adoc` | `46d8b054b9cf038b32b75e39878e1d37da3c725caf1c1aa7d7f89de75acced79` |
| `docs/task_planning/master06-2-definition_plan.adoc` | `fe693a646cad6008b32da1fa81ecf02a9fd27f4fe0aa46a47774d696db372413` |
| `docs/task_planning/master06-3-definition_task_plan.adoc` | `1cc4c204d9b562d9befa3ecc19ed6f57f179fc85aeb070da26ac33598ee66545` |
| `docs/task_planning/master06-4-definition_task_semantics.adoc` | `0a27d73eb0b85ad527b8b9518a227f4c734cf07b1e7a6135e3a73abc6e2e69f3` |
| `docs/task_planning/master06-5-definition_task_actions.adoc` | `ebcddc1dfb21df43d2637e94408d3d96b0b6f04f3cfb193aca8467830384b5d1` |
| `docs/task_planning/master06-6-definition_data_sets.adoc` | `1b871a8b5552e71ea7b872d0e12426223ecb1964ae7a4299a45909b08f1355e5` |
| `docs/task_planning/master06-7-definition_conditional.adoc` | `4b71d6819b38aa5918e5952d15e86a2fe58827f764dc0fc59b87f1d0b22f1761` |
| `docs/task_planning/master06-7a-dlm_usage.adoc` | `b311a3c569c7a6bb023d3f8dfb20fa38ed75f826bf0d94817a05304ff799c77b` |
| `docs/task_planning/master06-8-definition_order_tracking.adoc` | `5e8bcc70a0df23a459b1e0a416ddf757f49b30b61d4289db38807df820a22efa` |
| `docs/task_planning/master06-9-definition_events.adoc` | `814a44a43d76deec8d5f69a1e4903d3a1f6c5272ce28d0df2a170574a597f72b` |
| `docs/task_planning/master07-global_semantics.adoc` | `1bef53d4de5137e1f0c7de3e0354b5289cc969494c670ca151a53b69110ab804` |
| `docs/task_planning/master08-execution_model_overview.adoc` | `1c8874d5102696e3113bde5c343658b3b19f72f4bde77586096cd855ce448623` |
| `docs/task_planning/master09-model_materialised.adoc` | `df73cac245c61e834d524f4d4f47b0e1428eb09748e98ae888a286b85a2e446c` |
| `docs/task_planning/master10-model_history.adoc` | `73df7d347ca532a6b7f05badf8f39f8975cab27bdbe92d1b4458a7ec9d31d5fd` |
| `docs/task_planning/master11-service_model.adoc` | `a4245e6872f91a4c0e23d323d1d587de167672437e5f356cf78fd8008794472c` |
| `docs/task_planning/master12-ehr_semantics.adoc` | `52bd16740701dde8cffc33b0fb942425aea79493d0f488b3cc18f4ac93d48fa6` |
| `docs/task_planning/masterxx-scenarios.adoc` | `ede11719555561bab561f619324a976d42bc9823544185767cfb7656686fa214` |
| `docs/task_planning/masteryy-impl_guidance.adoc` | `10d9dcc8dc4a29474ffdc1fa8698e1b2bc47710863c427706df71b90399ae026` |
| `docs/tp_vml.html` | `34383f9d96173a75dcc2206d7a931c768efb3ffeaf922b62b101f0631977bc7c` |
| `docs/tp_vml/diagrams/EX-parallel_sync.drawio` | `850bf5949b5b10a03a2776834eb23d585c38910972ae3bb4b3dc524efec2ebc7` |
| `docs/tp_vml/diagrams/EX-parallel_sync.svg` | `e6e381962456aef684f495b4d6dcb2467938a440714ef1a60c7829541dba4653` |
| `docs/tp_vml/diagrams/TP-VML-conditionals.svg` | `80114514ec9cbe8c5a2d2bcca16f000b9759bdfe17eee89cbdc45fb65ef7d25b` |
| `docs/tp_vml/diagrams/TP-VML-conditionals_condition.svg` | `5571f240e3e42b061094b398e273edda54bba0126db4636899a1b90110c81fa3` |
| `docs/tp_vml/diagrams/TP-VML-conditionals_condition.xml` | `3620198ab0a10cd1dec2a39f43ec8159dc2c9598d6feb2e09702492c8fa89968` |
| `docs/tp_vml/diagrams/TP-VML-conditionals_decision.svg` | `df67896fab38bcf29265a1595cf95f7d1e9afce67f42f70485ac6e60cd7d8585` |
| `docs/tp_vml/diagrams/TP-VML-conditionals_decision.xml` | `554567e5a95a5479266bf69cc87f8dbbc7c6d1adbc58998527d42649ac805bd7` |
| `docs/tp_vml/diagrams/TP-VML-conditionals_event.svg` | `4872ef593c6872435b0aa74f376f5be35a7ef8f25442263dbb484e0eea7f37ef` |
| `docs/tp_vml/diagrams/TP-VML-conditionals_event.xml` | `00a1a0ae56ef024f02beb4a511b4a8778857fbe5f7745a87c106af0ff4fcfee1` |
| `docs/tp_vml/diagrams/TP-VML-events-wait.svg` | `df07e9d79e2b4053402c95b2c953c49d5ca104b2531b281283d85871c1fef1f4` |
| `docs/tp_vml/diagrams/TP-VML-events-wait.xml` | `0b79f91cac79dceadc08bf3210a563d7cf8b7d3ba6c172ca02f02a0beabfa87b` |
| `docs/tp_vml/diagrams/TP-VML-events.svg` | `6c1028701f4a3bc4bc25d171419d376bd43a0f558ee9b1b512befe785d7e1023` |
| `docs/tp_vml/diagrams/TP-VML-events.xml` | `ef169d889fc600ddf5e57ce5d87111293479fdc8c1ae70bbf630a7a54dfa282b` |
| `docs/tp_vml/diagrams/TP-VML-palette.svg` | `9e53a4904cf67de15155dfe784b9ea9fa8e63471ca011fb6246b0fda04fae292` |
| `docs/tp_vml/diagrams/TP-VML-palette.xml` | `65378c496c92bf2ec257f686a5138c18dedc0f6004e4073cf74ebd44a54e9e06` |
| `docs/tp_vml/diagrams/TP-VML-plans.svg` | `87369046084975dd63b05a00f05132173ce44d43df4e400181d854351bb9d398` |
| `docs/tp_vml/diagrams/TP-VML-plans.xml` | `480e61c50e4e9b18752d4566020eec3c049fa3873f6a843d9a3b5f5caa55baf4` |
| `docs/tp_vml/diagrams/TP-VML-task_groups.svg` | `2cd1fd4cd5ee0f1883afcc15c17d5830a9e1ff6e8b38dcda852c52020d767ead` |
| `docs/tp_vml/diagrams/TP-VML-task_groups.xml` | `655b858f496136a24df922fbc681bfeca1306064a93be50d68a5e05b06b47fc7` |
| `docs/tp_vml/diagrams/TP-VML-task_repeat.svg` | `a7391ed1f3d48092bbba9e396736ad43961b12188073c646c1016b171a085cfb` |
| `docs/tp_vml/diagrams/TP-VML-task_repeat.xml` | `c0fb7f335bdbecd8f123009873753df2ee22d6f28b82adbdf4d8fac7abf1978f` |
| `docs/tp_vml/diagrams/TP-VML-tasks.svg` | `d91a08d7e8977752c000e5b3ed47850073e1ee60eb1a579bff8d8154f5c86948` |
| `docs/tp_vml/diagrams/TP-VML-tasks.xml` | `9ba9ce348d3f47e558c8ae67f06001677e9bd00a5c2289b8ad8b9544cb8c6bbd` |
| `docs/tp_vml/diagrams/handshake-150.png` | `3e03739593939a1553f3e8c1aab58aebda3c383e9bc941d2acb2d8d79d0a5c8a` |
| `docs/tp_vml/diagrams/handshake-50.png` | `f63706fed2b8dd0e895c936e2e6ecd9df34ccd9ff7813e3bb64330a37c979b70` |
| `docs/tp_vml/diagrams/handshake-600.png` | `184a2051a3cc82f5cacbb150dceec7421fe951808e6272eb858b5483f2c8c006` |
| `docs/tp_vml/diagrams/phone_160.png` | `cd4caff6497cc24472ad8d53227d7104f32d6ab293d8790bce615d2b86c03d96` |
| `docs/tp_vml/diagrams/phone_50.png` | `c37260f90c62d845ec5be20eed85c6d7438fffa92a13dd3719b4958fd4c468fe` |
| `docs/tp_vml/draw.io-lib/TP_VML2.xml` | `fb48ed535776903adb53bafa2d5e62aac1bff07945625e497e58e2752b160825` |
| `docs/tp_vml/draw.io-lib/TP_VML_events.xml` | `ba942f5b08660aecaa49b6df3830645b78b792a0149044d73fd0f19d0fb84b8d` |
| `docs/tp_vml/draw.io-lib/TP_VML_groups.xml` | `6464d2e1f14214dc00c82702229f0b55ef9d7ac1f66ec04ba4df53d0c72c59e3` |
| `docs/tp_vml/draw.io-lib/TP_VML_plans.xml` | `e63ebf1f020b7454d2e757aeb1060a26093c371855a88727abaea4f7cb9fa70d` |
| `docs/tp_vml/draw.io-lib/TP_VML_tasks.xml` | `e5e149c709ba2dcea2982a7e53d9ac08f64e63cae45d01e77756f539ab8785a9` |
| `docs/tp_vml/manifest_vars.adoc` | `ab266d265374fa4d5890857603cdd12e842126d2a6d22e270627ee47498d92a0` |
| `docs/tp_vml/master.adoc` | `6fa18dd9cf2aa62154b1bd199673de85f6ad31f89f516ba88eeaed6b32ae2b33` |
| `docs/tp_vml/master00-amendment_record.adoc` | `1a17c2ae6a78296af6d25684aba8143ab6b843fe89a09c86aa26bb3e5d0f8265` |
| `docs/tp_vml/master01-preface.adoc` | `fc1344778a32d7577495dc63845f4c8ae6c5c70f0c1d331cfe4b3cbc44f48f1c` |
| `docs/tp_vml/master02-overview.adoc` | `621ffcdce877ab58916ff7804835500b8162eb94d1d42a49ae6d19d634b54ebc` |
| `docs/tp_vml/master03-elements.adoc` | `ba33e0b4b80577b18bc7bb61e2ad4ecd0aa855ff41af23a5c746039a6f34f515` |
| `docs/tp_vml/master04-patterns.adoc` | `0b54ce627405b16d9487be05fe7a02646aaad3f02e48c3296a54453730f6d886` |
| `manifest.json` | `35cfe6a428c07e443be02cce8f6b2af240306906ef73cc9bf43d89a2f65480c3` |
