<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: openEHR CDS (GDL2), Release-2.0.1

Vendored verbatim by `scripts/vendor/cds.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `openEHR CDS` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/openEHR/specifications-CDS>
- Pin: tag `Release-2.0.1`, verified to resolve to commit `99f5bb102e31d5ec76f041c9cac7930e21232d84`
- Fetched: 2026-12-09
- Layout: the upstream paths, unchanged
- Files: 84 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `920d8d1c690822277b3ed12f618385e565b4374ca0a1a038ebb4cc7a0f20ffaa`

## Licence and status

- Repository LICENSE statement: Creative Commons Attribution-ShareAlike 3.0 Unported (CC BY-SA 3.0). The file is vendored here as `LICENSE`.
- Document statement: the rendered GDL2 document says "Creative Commons Attribution-NoDerivs 3.0 Unported" in its front matter.
- Governance page statement: <https://openehr.org/governance/> ("What's
  covered") puts the specifications under the Creative Commons
  Attribution-NoDerivs 3.0 Unported licence (CC BY-ND 3.0) and the
  computable artefacts (UML, XSD, JSON, BMM) under CC BY-SA 3.0.
- Governing statement: CC BY-ND 3.0, the stricter of the statements, governs
  the text (docs/architecture.md section 2.2; upstream report 12, issue #110). Using
  the text to implement it is permitted; publishing a modified copy is not,
  so these files stay verbatim and a correction is a patch applied only to
  an unpublished build copy.
- Status: the GDL2 document of Release-2.0.1 is STABLE, which the script
  checks. The GDL document beside it is RETIRED and is not implemented.
- Not for modification: FerroTASK implements this text and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  text is wrong, a patch under `patches/` applied to an ignored build copy
  that is never committed or published.

## What it is

The GDL2 text FerroTASK implements in full (docs/architecture.md
section 6), with its examples under `docs/GDL2/examples/` and the class
tables under `docs/UML/classes/` that the GDL2 model diff test compares the
generated `openehr-cds` model with (section 4.1). The examples are
demonstration material, never for clinical use. Read by the GDL2 engine's
citations and the model diff test.

## Files

| File | sha256 |
|---|---|
| `LICENSE` | `3f941b3b89cf7b8370ceb83cc76d2120d471b58735d8ca60238a751a48d7f72f` |
| `README.adoc` | `393fc83e5f9bffbaf8bd51b6a4e390a8c9bd62e6f58f6acc298227219a257261` |
| `computable/UML/openEHR_UML-CDS.mdzip` | `61e0e1a2c96e7547e52bb4ed833b57d404670c3be992b28c14e05259bc85dd83` |
| `docs/GDL.html` | `3dfe265ce8c672420f77ce3fea9360e22677fd155789fac6dfed9c9e53a16c1a` |
| `docs/GDL/diagrams/expression-relational-model.png` | `cfa38aa091e2b0b55efe64536e32afb931bfd40865acf230ef05cac03987f801` |
| `docs/GDL/diagrams/gdl-relational-model.png` | `da847f10954d52a97c34791bd3cbe23be775777a301367f873d013674664595d` |
| `docs/GDL/javacc/expression.jj` | `e8f5ee2b092b908fffb61abd0fb8047178b1c6929f1b34f417ba3ec95b77bb88` |
| `docs/GDL/manifest_vars.adoc` | `e58687f42a8fdfe7d17776c273f38dd8f9c12aba39ac43ba5a6a5d1c7d067e2b` |
| `docs/GDL/master.adoc` | `16264f925a4c1ed4f7531aedf75498638af25e338b0fb570275aad5f885f8b42` |
| `docs/GDL/master00-amendment_record.adoc` | `7817c8b8f2e01e1fdb9b985c829dc9a6188fe57776c44b761f56cc6266e9bf22` |
| `docs/GDL/master01-preface.adoc` | `b42153737ef3255c44e65d3f6eb1d5a1108dfeb20cc6921c3e802fee53f169d9` |
| `docs/GDL/master02-overview.adoc` | `b27784726cbd4a62b1eb5ae23e54e3813a1f7b94d62b37fab68f1c0409cc60f3` |
| `docs/GDL/master03-design.adoc` | `83ffcdb6524496dbdad1c3d3382b36707814200e9bb08448cb5f3c13f939302d` |
| `docs/GDL/master04-implementation.adoc` | `c07add8dd9f4cacd5da65499ff3431f7c15e64e729d152f1cfd8d9fe1aec3cfc` |
| `docs/GDL2.html` | `a684bb2e6bafe89b83358feec787e60de188d53f2290364969281e32cc577b16` |
| `docs/GDL2/diagrams/announce.png` | `2118b904e17d283a29a675fd47f298a7745e599fb27e0b66adc6b10cc2ad8696` |
| `docs/GDL2/diagrams/gdl2_announce.png` | `a874706d705888065d7afa8b45e27594b403503242fc8049684a560f0178420f` |
| `docs/GDL2/diagrams/gdl2_announce.xml` | `c9759793c60fb1bfdcd60d8629ee37415288eaeb0c4d886c1c8d797774f7ed0a` |
| `docs/GDL2/diagrams/gdl2_execution_model.svg` | `705484ad6b80e22424c82b9ffe419643198dbe514afec87bdace6f1d972fdced` |
| `docs/GDL2/diagrams/gdl2_execution_model.xml` | `3c65553abe0f84be97216c521c9419e4fc7b29909d09172739a2ab94cd730c73` |
| `docs/GDL2/diagrams/gdl2_guideline_structure.svg` | `41973a850b32dd7539c2c3fa72540733e582ba05f23fbacbba529f1befe794f8` |
| `docs/GDL2/diagrams/gdl2_guideline_structure.xml` | `3f7cc0828cea5497f1f8b6981ea918ffccc060a4d46a771a5296df24dc4bc093` |
| `docs/GDL2/examples/ACE_inhibitor_ramipril_match.v2.gdl2.json` | `9fd18168d5109ce84d3dd1615c853b6b97bfa0fcac8480946cbd2b50895e52e5` |
| `docs/GDL2/examples/BMI_Calculation-FHIR.v1.gdl2.json` | `58abf709e9ccda127ab76bc2abc11c5e81364017dc6a91f565657c0f9204d31f` |
| `docs/GDL2/examples/CHA2DS2VASc_Score_calculation.v1.1.0.gdl` | `d3b6c8d50c376894b9742ecb688c9db2c2512d9a91745fadf36bf8da112e2dde` |
| `docs/GDL2/examples/CHA2DS2VASc_diagnosis_review.v1.1.0.gdl` | `dbc3daa69aa9fa71d15405ce4511618eaced7b58c0f7cfc405e64999e22ac82f` |
| `docs/GDL2/examples/Coeliac_disease_alert.v2.gdl2.json` | `4e5a56ac9f03de3287ffadcf15d23e2b5cae1710edbd379a0ab9fa267ed7b533` |
| `docs/GDL2/examples/QRISK2-2015_risk_calculation.v2.gdl2.json` | `ba2bbe3e64905d1ff578b6d5515144b816ff2c579d450dd1788a49e1d02f6d10` |
| `docs/GDL2/manifest_vars.adoc` | `c1746d83e77fa3b4aac5b3a7e50d0091a4d6f98e49232c84df0dfd3096e2a724` |
| `docs/GDL2/master.adoc` | `bdd00407f5741c081900970e4c2b04197ddf1d94a6b17dc45d4f8f355f23cf88` |
| `docs/GDL2/master00-amendment_record.adoc` | `ac1413d64c752171d0a5d0fd12fe77c94b3fd7b0f21a8f4e6c41a883d822c2c8` |
| `docs/GDL2/master01-preface.adoc` | `65a340af501ea056457922284c71c80f84b8b15735c5a5c192956922a47ac118` |
| `docs/GDL2/master02-overview.adoc` | `af247979f1d380aed97483ae4590222011ee94b627f900f548510b68a9514a4f` |
| `docs/GDL2/master03-requirements.adoc` | `fff34205f1ab2f553aa5a0648f0ba88df76d0e2f73c1c31d0d1276a6f88dec3e` |
| `docs/GDL2/master04-language.adoc` | `ece12326f1943e9769bbebf74d9cfa7f46cdda939f6e991cb6f8de49c817e672` |
| `docs/GDL2/master05-model.adoc` | `cac7287698f0cc1359cf3e3a0f539bd35b4a012ad097ce3c144357a5d431cfc8` |
| `docs/GDL2/master06-syntax.adoc` | `75457511cd74aedd607fdda7ee144995bfbcce7d96ab20f8e0ee0feda8077e5b` |
| `docs/UML/class_index.adoc` | `4db8f3cddef03087ac38d7cd702eb71ec7d0b7244b50f71b4c50cc4013d9fac0` |
| `docs/UML/classes/action.adoc` | `512db8c18e984574e9b2073bc9ca99aaa9b30edec1946a0864c0613a6edeeaf7` |
| `docs/UML/classes/action_type.adoc` | `ef1e9cfa557b4ebd94be82c837a24e3e149080eb15e6d2b247b01c05fb41f343` |
| `docs/UML/classes/assertion.adoc` | `7f380999742a2372e87c2bd6b4b538ea340f305a42e715a772800135decf84b7` |
| `docs/UML/classes/assignment.adoc` | `b47cdf1585310427d32a84dfcae89e2e144cc6705210051a990b28e23f1dee30` |
| `docs/UML/classes/binary_operator.adoc` | `44dc16a6518f5a6cf3467fe19bb9029539fc32da2614674b09c9ce0447474b4b` |
| `docs/UML/classes/boolean_constant.adoc` | `6a2183bc866c03fc98db36b3289551c3e5766055502585a8168ad11a2d60a52b` |
| `docs/UML/classes/card.adoc` | `02d4496c1233ff9b281d38f72bc31c929e5727887352f1759c0417f09e01c48d` |
| `docs/UML/classes/cds_request.adoc` | `319bd1c4c108c66ddd67b1cb5060892830737281bf9a0adec0c2e1a586f02138` |
| `docs/UML/classes/cds_response.adoc` | `70fefe68c69c61231ce75fe6f6826a045f22b9d350927f11729fa1f98406ae9b` |
| `docs/UML/classes/code_phrase_constant.adoc` | `ba805d3bdbddf574957052ae5175f84a5ebda93599d8b48a527049d1d1f0f9b4` |
| `docs/UML/classes/coded_text_constant.adoc` | `4b4ccb89d796c40a68113e6e5c550962c4909164eaf8aad80d62940cd779dd16` |
| `docs/UML/classes/constant.adoc` | `b03c6228e0bd07606fdac797e43f4dc68e6ef48e6e0b81144e773a7da3ffd4d9` |
| `docs/UML/classes/data_binding.adoc` | `b945e0479e6e406a61a5ab66034f13f24b93b3bcdeb231e66c9124bafb926aa3` |
| `docs/UML/classes/date_time_constant.adoc` | `54da62efa5e5b87af529d9efb8a9e48bfa0c2adf8ee9d3f3592eb86d7673038e` |
| `docs/UML/classes/element.adoc` | `1932176efe400739a92fd68a8ccf7fe9496f704703427dfcbf6b350afece8bc3` |
| `docs/UML/classes/expression_item.adoc` | `886f2b0a495eef9d8a84e2dbaac5ff8c358704b521c850f950c4ec275937a560` |
| `docs/UML/classes/function_call.adoc` | `39cd624ec116ce9948419d11c6e6db380c27dac603205a1b2cfa69c35ea897fe` |
| `docs/UML/classes/function_kind.adoc` | `11304a290de6f7c6f7ad1d7d433dbc52fe2854fcc954635742f397cd854cf83c` |
| `docs/UML/classes/guideline.adoc` | `6f36d1f25fcfaecb8b82c151a88935edb9d4cb3cb9a33a2efc39922bb0efc025` |
| `docs/UML/classes/guideline_definition.adoc` | `1ab24d5d590f4aa4c560d3ada1095ef274f8ee91785e44f68e2db7fc76fadb33` |
| `docs/UML/classes/indicator_type.adoc` | `622e45ac62311d1a6c8215260c2b9e3e65cd3184dc5f6ff92822f0a6192f5864` |
| `docs/UML/classes/integer_constant.adoc` | `f8b9eb3dbe5bfbdeda8f254e445d498499a2b863903d1b43c6bb32e7130b8292` |
| `docs/UML/classes/operator.adoc` | `a4698197a2e90c6fffbba70f5755d1014f2c4f09702129f12325eee6fb0f749d` |
| `docs/UML/classes/operator_kind.adoc` | `4ba824b611e7f383e6f8251bbf8c5f460152b4f181f4418ba388c6aed311404a` |
| `docs/UML/classes/ordinal_constant.adoc` | `2d72119214f3c082ce39d22567427777dabd845a3ba0364dd115088ec2574dfc` |
| `docs/UML/classes/output_template.adoc` | `7b65c80b9239aace5e342274a3b81c037ae245149fee3f97cb4ca735afc6a70c` |
| `docs/UML/classes/quantity_constant.adoc` | `bf9a8a3222cf2506566c5d80bfd60f168e07397d8c2737a3c4b27ea4c200918a` |
| `docs/UML/classes/rule.adoc` | `52a91a533c357c8edbc316c249118b029fb0e52479a8192a0312af80929b00db` |
| `docs/UML/classes/source.adoc` | `661e188de679f34b7d112c9f61b39033b5e6f099affcc1ef8c828dae04c5b438` |
| `docs/UML/classes/statement.adoc` | `ae06a07560352176be8c9d6d522195857d4dcf99f87e03057298a4782d12d2e2` |
| `docs/UML/classes/string_constant.adoc` | `928c5a558927a9e05c62499d06f5e17b5b61e30c04b121de69219e758ecb29bb` |
| `docs/UML/classes/suggestion.adoc` | `b1beb30bab588c656949abc1c6fe41c957c0c5141c871203edf42d4dc578ab64` |
| `docs/UML/classes/term.adoc` | `8e2eb74aa7e249e3d391b4b37832ed67aa310c01e700b64af6fdb0b7ce54387d` |
| `docs/UML/classes/term_binding.adoc` | `70a930f7ae718baaa1640721e11cebc14b106308a7f5d860a216d0ddc6cfa594` |
| `docs/UML/classes/terminology.adoc` | `58ede4b7c40a54e9cf61911658aeda9613aed2cf3be942f207ab71296df6c52d` |
| `docs/UML/classes/unary_operator.adoc` | `4548b0cd3812a6d111a1f96bcb55a576de09af5ae7195452863639c3d2949323` |
| `docs/UML/classes/variable.adoc` | `e3a52a5a312aca870489cd4362849e0a15cec7340623aa73b4d1a17710eb6d77` |
| `docs/UML/diagrams/CDS-cds-packages.svg` | `706badb61a88bca449355aa8f36dcabb7b25f8f67b38dd2766bddc4452d356c0` |
| `docs/UML/diagrams/CDS-cds.cds_hooks.svg` | `8677a1bb73fabbfa119c4246bbe30f3678698cc1678c002d9b356bbeb1ff659a` |
| `docs/UML/diagrams/CDS-cds.expression.svg` | `461f1bf6820dc2c8cd3cf19f41bafde8efbee6e3668bbb26e9c6eba07b7ccb0a` |
| `docs/UML/diagrams/CDS-cds.guideline.svg` | `d30551df76a33df60a4f9d0bfd80d9c9de60934ab021915b4b7db13e2af46dba` |
| `docs/index.adoc` | `68c266b15721be2501fae6e650e97dc6a7271405ee7ecf45e8dac923c8590a70` |
| `docs/index.html` | `365cf79a2458b8bf5e206e4e5d623b773427a25f76879a41a0d0ef66653a9e0d` |
| `docs/openehr_block_diagram.svg` | `baad3a53c265f8f44fc4099a8c00844e71df5d8e53c951dcccf84a186aefe694` |
| `docs/openehr_block_diagram.xml` | `bd2dfb32154ee3a79b8abbbdc6c536d8ef44402d02d5d91f5e04ca53c8a87999` |
| `manifest.json` | `87d7a069b62933729cec8e2ef00cd550925ba1e71e076e82514d6a6286ab890e` |
