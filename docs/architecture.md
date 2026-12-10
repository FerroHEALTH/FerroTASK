<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Architecture

FerroTASK is a generic engine that runs openEHR Task Planning work plans and
GDL2 guidelines that the deploying organisation authors, against an openEHR
CDR it reaches over the openEHR ITS-REST API, with a server and an operator
console. This document is the design of record. It is the output of the
research pass of 2026-12-09 over the primary sources (issue #16):

- the openEHR PROC, CDS, LANG, BASE, RM and ITS-REST specifications;
- HL7 CDS Hooks 2.0.1;
- the EU texts that frame a health product (MDR, AI Act, EHDS, GDPR, CRA),
  with the Commission's guidance on them;
- the prior art, and the setup the family products share.

Every decision below names its ground. Where a specification is silent, the
decision is labelled "no specification governs this: FerroTASK's own design". Where a
specification contradicts itself or another source, the contradiction is
named and listed in section 21 as an upstream report. The official sources
lead: where this document adds what no source asks for, or disagrees with
one, the source wins and this document changes.

Almost nothing here is built yet. The repository holds the licence, the
brand, the tracker, the working discipline, the CI tiers, the vendored
corpora and the Cargo workspace with one empty crate (section 15). Every
crate, lane and page below lands through its own issue, in the order of
section 18.

## 0. Contents

1. The picture
2. What FerroTASK implements, and the status of each text
3. Pinned versions
4. The models
5. Expressions
6. GDL2 evaluation
7. Task Planning execution
8. The execution store
9. The CDR
10. The automation policy
11. The API surface
12. The operator console
13. The regulatory frame
14. Examples and conformance corpora
15. Workspace layout
16. Verification
17. Supply chain and release
18. Build order
19. Decision register
20. Open questions
21. Upstream reports
22. Owner calls
23. What is outside
24. Reuse
25. Operations
26. Post-quantum

## 1. The picture

FerroTASK is one server process beside a CDR, with its own PostgreSQL store.
The store holds the artefacts, the running plans and the record of what the
engine did. It holds no clinical record: every clinical value FerroTASK reads
comes from the CDR, and every clinical result it produces goes back to the
CDR as a standard RM composition.

```mermaid
flowchart LR
    subgraph callers["Callers"]
        EPD["Customer EPD<br/>CDS client, worklist client"]
        AUTH["Artefact author and<br/>clinical approver"]
        OPS["Operator"]
    end
    subgraph task["FerroTASK"]
        API["REST API<br/>artefacts, approvals, instances,<br/>worklist, explanations"]
        HOOKS["CDS Hooks 2.0.1<br/>discovery, services, feedback"]
        CORE["Engine core, no I/O<br/>GDL2 evaluator, TP executor,<br/>automation policy"]
        LANG["openehr-lang<br/>EL parser; EL type checker<br/>and evaluator pending in FerroEHR"]
        MODELS["openehr-proc, openehr-cds<br/>generated TP and GDL2 models<br/>pending in FerroEHR"]
        SCHED["Scheduler<br/>durable timers, change events"]
        PORT["CDR port<br/>reads, AQL, commits"]
        STORE[("Execution store<br/>PostgreSQL 18 or 19")]
        CONSOLE["Operator console<br/>FerroUI, no patient data"]
    end
    subgraph outside["Configured deployments"]
        CDR["openEHR CDR<br/>ITS-REST 1.1.0"]
        TERM["FHIR terminology server"]
        IDP["SMART authorization server"]
        AUDIT["Audit record repository<br/>ATNA, EHDS log"]
    end
    EPD -->|"hook calls, feedback"| HOOKS
    EPD -->|"on behalf of the user"| API
    AUTH --> API
    OPS --> CONSOLE
    CONSOLE -->|"operator API"| API
    API --> CORE
    HOOKS --> CORE
    SCHED --> CORE
    CORE -->|"TP conditions"| LANG
    CORE -->|"artefact models"| MODELS
    CORE --> PORT
    CORE <--> STORE
    SCHED <--> STORE
    PORT -->|"AQL, composition reads,<br/>contributions"| CDR
    CDR -->|"change feed or AQL poll"| SCHED
    CORE -->|"is_a, $subsumes"| TERM
    API -->|"token checks, token exchange"| IDP
    HOOKS -->|"token exchange with FerroTASK's user assertion"| IDP
    API --> AUDIT
```

Five things cross the edge: hook calls and API calls in, CDR reads and
commits out, terminology calls out, token checks out, and audit records out.
The engine core sees none of them directly: it takes inputs through ports and
returns decisions as values, so the whole evaluation can be run against
fixtures with no server (section 9.1).

## 2. What FerroTASK implements, and the status of each text

| Text | Status as published | What FerroTASK does with it |
|---|---|---|
| Task Planning (TP), PROC Release-1.7.0 | RETIRED on every document; development line PAUSED (SPECPROC-56) | implements the release text, marked RETIRED, section 7 |
| Decision Language (DL), PROC | PAUSED; execution model "TBD" | not implemented; decision logic goes to GDL2, section 5.3 |
| TP Visual Modelling Language (TP-VML), PROC | PAUSED | read as iconography for the console's plan graph, no interchange format |
| Expression Language (EL), LANG development | DEVELOPMENT | the language of TP conditions, parsed by the EL parser of the family's `openehr-lang` crate, section 5.1 |
| GDL2, CDS Release 2.0.1 | STABLE | implemented in full, section 6; the expression grammar is our own, section 5.2 |
| ITS-REST 1.1.0 | EHR, Query, Definition, System STABLE | the CDR wire, through the published `openehr-its` client, section 9 |
| HL7 CDS Hooks 2.0.1 | STU 2 Release 2 | the decision-time push to the EPD, section 11.2 |

### 2.1 Task Planning is a retired text, implemented as released

The Task Planning text is not a live standard, and FerroTASK says so
everywhere it names it. PROC Release-1.7.0 (2024-08-06, tag `Release-1.7.0` at
`4b367a8f305169b4477beb2d037c6b63c75f19ab`) carries the status RETIRED on all
five of its documents. The development line carries PAUSED. The openEHR
change process defines it as: "the specification will not undergo further changes
unless exceptional circumstances arise; specifications with this state are not
recommended for new implementations, but may still be in use"
(<https://specifications.openehr.org/governance/change_process>, lifecycle
states). The normative content is unchanged since Release-1.6.0 (2021-06-11,
TRIAL at the time). The 1.6.0, 1.7.0 and development texts differ only in the
status line, the copyright years and the amendment record.

**Decision:** FerroTASK implements the Release-1.7.0 text at `4b367a8`. Ground:
it is the last released text, its normative content equals 1.6.0 and the
development snapshot, and a release tag is a durable pin where a branch head
is not. FerroTASK quotes its status as RETIRED and names the PAUSED development
line beside it. The development snapshot `6e4559bc` was rejected as the pin
because it is an unreleased branch with the same text.

The text is published under CC BY-ND 3.0. Implementing it is permitted;
publishing a modified copy of the text is not. FerroTASK vendors it verbatim
(section 14). It records every correction it needs as an `errata` issue,
an upstream report where the text is at fault (section 21). Where the text is wrong, a minimal patch
is applied only to an unpublished build copy (section 14.1). The vendored
copy is never edited and the patched text is never published.

**Watched question: a licence change for Task Planning.** The member
consultation of 2026-10-26 says "A protocol has been agreed between openEHR
Foundation and openEHR International (Licensing Changes Policy)" for a
licence change. That policy is not publicly published, and
FerroTASK vendors no copy of it. The rest of this paragraph and the list
below therefore rest on the copy the research pass read and on nothing
vendored: a version 1.0, approved 2026-07-08, which applies to PAUSED
specifications only. Task Planning is PAUSED, so it is in scope. GDL2 is STABLE, so it
stays under CC BY-ND and the policy does not touch it. Once a durable copy
is published, it is vendored and this summary is checked against it.

Under the policy, the Specifications Editorial Committee recommends a licence
to the CIC Board. The members get 30 days' notice in which to object or
propose another licence. The Chair and the CEO review the replies, and the
Foundation Board ratifies the outcome. The policy offers three outcomes:

- **CC BY-SA:** anyone may fork the text, and openEHR can never take a fork
  back under ND.
- **CC BY or CC0:** anyone may fork the text, and openEHR may take a fork
  back under ND.
- **Ceasing publication:** openEHR stops publishing and transfers the IP,
  possibly to a single main author, who may then publish it under any
  licence.

A copy already published under ND stays under ND. Only an explicit
republication carries the new licence, and a republished version is no
longer part of the openEHR community's work or focus. For Task Planning the
Committee recommended CC0 and opened a member consultation on 2026-10-26
(<https://discourse.openehr.org/t/community-consultation-task-planning-specification-licensing-change/17430>);
it closed on 2026-11-25, and the closing post of 2026-11-30 says the CIC
Board considers it at its December 2026 meeting. No outcome was published by
2026-12-10: the topic holds no later post, and `openEHR/specifications-PROC`
holds no tag after `Release-1.7.0` and no change of its `LICENSE` or of the
documents' licence line. Issue #5 tracks the outcome.

What this means for FerroTASK:

1. FerroTASK pins PROC Release-1.7.0 under ND today, and that copy stays ND
   whatever the outcome. If Task Planning is republished under a new
   licence, FerroTASK's pin moves to the republished version, with a new
   corpus pin and a new `PROVENANCE.md` (section 14).
2. A republished Task Planning sits outside openEHR's development, so a
   maintained line has to come from someone else: a third-party fork, or
   FerroHEALTH itself.
3. Ceasing publication in favour of a single author is a risk: the licence
   of the text FerroTASK implements would then rest on that one person.
4. **Decision:** FerroTASK takes no fork now. OC8 stays the owner's call and
   is decided once the outcome is published. Until then FerroTASK's answer to
   the text's silences, defects and ambiguities is the **FerroTASK
   implementation profile**: the FerroTASK issues labelled `errata`
   (section 14.1). They name every point where the PROC, GDL2 or EL text is
   silent, wrong or ambiguous, and state with a citation exactly what
   FerroTASK does there; the decision register (section 19) holds the rest
   of FerroTASK's own design. No profile document is kept beside the
   issues, so the record has one source (owner decision of 2026-12-09). The
   profile is FerroTASK's text about the specifications and no modified
   copy of theirs (CC BY-ND 3.0 allows no derivatives), and the upstream
   reports of section 21 stay as filed.

**Detecting a republication (decision, #43).** A republication can appear in
three places, and a scheduled watcher reads all three (#371): a new tag on
`openEHR/specifications-PROC`, of any name, since a republication need not be
a `Release-X.Y.Z`; a changed licence statement in that repository's `LICENSE`
or in the five rendered documents at the head of its default branch, read for
the statements `scripts/vendor/proc.sh` checks at the pin; and a new post in
the consultation topic, where the outcome and any announced republication or
fork are posted. Each signal files one issue carrying the steps below. A
quiet poll files nothing, and a poll that cannot read a source fails the run.
FerroEHR's release watcher reads only `Release-X.Y.Z` tags of the same
repository and files on FerroEHR's tracker, so it does not cover this. No
specification governs the watcher: FerroTASK's own design.

**Moving to a republished text (decision, #43).** OC8 comes first: the owner
picks the line FerroTASK follows, and the pin stays at Release-1.7.0 until
then. The move then takes these steps, in one pull request per repository:

1. **The pin.** The PROC row of `docs/VERSIONS.md` names the republished
   text by repository and commit, with its tag where it has one, and a new
   tree digest. The corpus keeps its directory, `docs/specs/proc/`, so its
   patches and every reader keep their paths. `scripts/vendor/proc.sh`
   checks the republished licence and status statements in place of CC
   BY-ND and RETIRED, and the regenerated `PROVENANCE.md` states them.
   `scripts/checks/versions.sh` asks every corpus fetched from
   `openEHR/specifications-*` for the CC BY-ND governing statement, so for
   this corpus it takes the republished licence instead; a text published
   outside `openEHR/` is not asked for the openEHR statements at all.
2. **The patches.** `scripts/vendor/apply-patches.sh proc` runs over the
   new text, and each patch takes one of three outcomes. One that applies at
   its line stays. One that reverse-applies means the republished text
   corrects the defect: the patch is deleted, its `errata` issue records the
   pin that corrects it, and its upstream report closes. One that no longer
   applies at its line is rebased: regenerated with zero context at the new
   lines, under the same name and `Issue:` header, with the same correction.
   A rebase never changes what a patch corrects; where the republished text
   changes the defective passage another way, the point is decided again on
   its `errata` issue.
3. **FerroEHR.** FerroEHR vendors the same PROC text and applies the same
   patch files for its class-table test (section 4.1), so its pin and its
   copies of the patches move in a FerroEHR issue filed beside FerroTASK's.
   FerroTASK's model diff test runs over its new patched tree against the
   published `openehr-proc`. If the class tables changed, the BMM and
   `openehr-proc` move first and FerroTASK takes the release.
4. **The record.** The status FerroTASK quotes changes from RETIRED to the
   republished text's own status, in sections 2, 2.1 and 3, the README and
   the corpus row of section 14.
5. **The licence consequences.** Under CC BY or CC0 the bar on sharing an
   adaptation falls away, so the owner revisits the patch format of owner
   decision 12 and the residual risk paragraph of section 14.1 goes or
   changes with it. Under CC BY-SA the patched text may be shared only under
   CC BY-SA.

### 2.2 The two specification licences

The `LICENSE` files of `openEHR/specifications-PROC`, `-CDS`, `-LANG`,
`-BASE`, `-RM` and `-QUERY` say CC BY-SA 3.0, and the `LICENSE` file of
`openEHR/specifications-ITS-REST` is the Apache License 2.0. Every rendered
document, the ITS-REST OpenAPI documents' `info.license` and the governance
page say CC BY-ND 3.0 for specifications (<https://openehr.org/governance/>,
"What's covered"). The governance page puts "computable artefacts" (UML,
XSD, JSON, BMM) under CC BY-SA. FerroTASK records both statements in each
`PROVENANCE.md` and treats the stricter one, CC BY-ND, as governing the text.
Upstream report 12.

## 3. Pinned versions

The pins move into `docs/VERSIONS.md` with the issue that vendors each corpus;
this table records the ground. A corpus is pinned by commit, and no moving
tag or `latest` URL is used.

| Component | Pin | Ground |
|---|---|---|
| Task Planning (PROC) | Release-1.7.0, `openEHR/specifications-PROC` tag `Release-1.7.0` at `4b367a8f305169b4477beb2d037c6b63c75f19ab`; status RETIRED, development PAUSED | the last released text; section 2.1 |
| GDL2 (CDS) | Release-2.0.1, `openEHR/specifications-CDS` at `99f5bb102e31d5ec76f041c9cac7930e21232d84` (2024-07-31); GDL2 document 2.0.0, STABLE | the only STABLE text in scope; the development text is unchanged in content |
| Expression Language (LANG) | development, `openEHR/specifications-LANG` at `46406fe57c606aba7c0c7a9fd60a31bc7749c175`; EL DEVELOPMENT | TP conditions are EL strings (TP §5.2); no released EL text exists (LANG Release-1.0.0 predates EL) |
| EL grammar | the grammar `openehr-lang` vendors and parses: `openEHR/openEHR-antlr4` `reader_common/src/main/antlr/{ElParser,ElLexer}.g4` with their imports, at `767ce2137eef5fbf4e74251280244a831c2c874c` (2026-10-09) in `openehr-lang` 0.10.0, which vendors it; FerroTASK records the pin and keeps no second copy (the family reuse rule); Apache-2.0 | the grammar EL Appendix A names; its published include path is wrong (upstream report 8); FerroTASK takes the pin of the crate that parses it, section 24 |
| BASE | Release-1.2.0 (STABLE), `openEHR/specifications-BASE` tag `Release-1.2.0` at `fba868df1fad9fe15ae0483f3e3ac1c3fa94d735` | the foundation types TP and GDL2 use (`Iso8601_*`, `Hash`, `List`, `Interval`, `AUTHORED_RESOURCE`) |
| RM | 1.1.0, the released generation, through the `v1_1` module of the published `openehr-rm` crate | the RM TP's examples and GDL2's bindings name; the reference CDR emits RM 1.1.0 and 1.2.0 side by side and defaults to 1.2.0 (open question Q15) |
| AQL (QUERY) | Release-1.1.0 (STABLE), `openEHR/specifications-QUERY` tag `Release-1.1.0` at `b03c48000d17eeae1e4f8868bfba3dfb59df8b3f` | the query language of input bindings and stored queries |
| ITS-REST | Release-1.1.0, `openEHR/specifications-ITS-REST` at `24058992d5fa96e8dfbd855d9c133f328387fc09` | the family's CDR wire; the published `openehr-its` `rest-client` is generated from it |
| HL7 CDS Hooks | 2.0.1 (STU 2 Release 2), <https://cds-hooks.hl7.org/2.0.1/> | the standard decision-time integration an EPD already speaks; GDL2 §4.4 output templates target it |
| SMART App Launch | 2.x, through `ferrohealth-smart` | the family's resource-server crate |
| PostgreSQL | 18 and 19 | the family's database lines: 19 the default, 18 the oldest the store runs on, refused below at connect and migrate |
| Rust toolchain | as `docs/VERSIONS.md` pins it (1.99.1, MSRV 1.98, edition 2024) | the family toolchain rule |
| FerroUI | `ferrohealth-ui`, pinned exactly | the family's console library, section 12 |
| Family crates | as `docs/VERSIONS.md` pins them, set by the issue that adds each dependency; the `openehr-*` crates at 0.8.1 on 2026-12-09 | section 24 |
| Post-quantum algorithms | X25519MLKEM768 (RFC 10024) for every TLS 1.3 key exchange; ML-DSA-65+Ed25519, RFC 9980 algorithm ID 30, for FerroTASK's OpenPGP signatures through `ferrohealth-openpgp-pq`, pinned exactly; ML-DSA-44, ML-DSA-65 and ML-DSA-87 (RFC 9964 §5) for JOSE through `ferrohealth-smart` | owner decision 17 and the family's choices, section 26 |

## 4. The models

### 4.1 Task Planning and GDL2: generated from FerroHEALTH's own BMM

**Decision (owner, 2026-12-09):** the TP model (the `definition` and
`history` packages) and the GDL2 model are generated from a BMM through
FerroEHR's `tools/openehr-codegen`, the generator the `openehr-rm`, `-base`,
`-am`, `-term` and `-lang` crates come from.

openEHR publishes no official BMM for either. `openEHR/specifications-ITS-BMM`
at its head `1c67840603911a4e8a3e5ec74cd1593b76ce0e3d` (2026-10-12) holds AM,
BASE, LANG, RM and TERM schemas only. ITS-JSON and ITS-XML hold no PROC or
CDS schema. The only computable PROC and CDS artefacts the openEHR
repositories publish are MagicDraw `.mdzip` UML files. An unofficial PROC BMM
for 1.0.0, 1.5.0 and 1.6.0 lives in the `openEHR/archie` implementation
repository at `171fce61bf75a0aa4aac2e3bb799163d0b1fcafc`. It is not used.
It is an implementation repository's file with `schema_lifecycle_state =
"development"`. Its included schema ids (`openehr_rm_ehr_1.1.0`) do not
match ITS-BMM's single `openehr_rm_1.1.0`. Its licence is unclear: an
Apache-2.0 file header against the governance page's CC BY-SA for computable
artefacts.

So FerroHEALTH writes two P_BMM 2.4 schemas of its own: one for PROC Task
Planning Release-1.7.0 (106 classes) and one for CDS GDL2 Release 2.0.1 (29
classes). They live in FerroEHR under `tools/openehr-codegen/authored/bmm/`
(FerroEHR #7361, built by #7363).

- **Taken from the class tables:** class names, attributes, types,
  cardinalities and inheritance, with a section reference per class.
- **Self-contained in FerroEHR.** FerroEHR #7361 vendors the PROC and CDS
  texts it reads the class tables from, at the pins of section 3. FerroEHR
  applies FerroTASK's patches (section 14.1), the same files under the same
  `<issue>-<slug>.patch` names, to an ignored copy of its vendored text, and
  its class-table test reads that copy, so a corrected name needs no
  correction in the schemas. FerroEHR reads nothing from FerroTASK at build
  or test time.
- **Not taken:** no specification prose. The schemas carry the model's
  structure only and no CC BY-ND text.
- **Labelled:** each schema is marked as FerroHEALTH-authored and
  unofficial.
- **Two renames:** TP's `EVENT` is `TP_EVENT` and GDL2's `ELEMENT` is
  `GDL2_ELEMENT`, since RM 1.1.0 already defines both names and a BMM
  schema merged with its includes holds one class per name.

`openehr-codegen` emits two published crates from them under FerroEHR's
naming rule, `openehr-proc` (module `v1_7`) and `openehr-cds` (module
`v2_0`). They come with the generated-file banner, the drift check in CI,
byte-determinism and the family's codegen rules. Both are on crates.io (0.10.0
on 2026-12-10), and FerroTASK depends on both from there, like the other
`openehr-*` crates. It hand-writes only what the specifications do not
define: the materialised runtime model, the engine and the store. If
openEHR publishes an official PROC or CDS BMM, it replaces FerroHEALTH's
schema.

**The diff test.** FerroTASK's own test reads the class tables of its
patched specification tree (section 14.1; TP §5 to §6 and §10, GDL2 §5) and
compares
every class name, attribute name, multiplicity and type with the BMM and the
generated model. Every class and attribute in the tables must be in the
BMM, and every difference must be declared in the test as an exception
citing its `errata` issue. A misspelling is no such difference: its patch corrects the
table, and the BMM carries the corrected name only (section 14.1). An
exception that no longer matches a real difference fails the test too. A specification update means
updating the BMM, then regenerating. No specification governs the test: our
own design.

**The materialised model is ours.** TP §9.1 says the materialised model
"should not be considered either normative or complete", and §5 that it is
"presented in outline only". FerroTASK's runtime types (the materialised
plan, the expanded repeats, the per-task runtime record) are its own design,
shaped by TP §8 and §9 and named in the code as FerroTASK types. No type is
named as an `M_*` class, which would claim to be the specification's.

### 4.2 The openEHR RM: the published crates

The RM types, the canonical JSON codec, the OPT models, the ITS-REST
client, AQL, the template formats, ADL2 and the Expression Language come from
FerroEHR's published `openehr-*` crates, as in FerroBRIDGE. Section 24 lists
each one and what FerroTASK takes from it. Nothing in FerroTASK re-models a
class those crates define; a missing feature is an issue on the crates'
owning repository (the family's shared-crate rule).

### 4.3 The serialised forms FerroTASK reads

- **GDL2:** JSON, the form of every file in the corpus and in the
  specification's own example directory, read by `ferrotask-gdl2` (#44).
  GDL2 §4.3.1 also admits ODIN, which FerroTASK reads with `openehr-lang`'s
  ODIN reader (`v1_1::odin`) onto the same GDL2 model (#325), so one
  validation serves both (Q4, settled). The specification's ODIN examples
  and snippets are patched to that model's structure (#323), so ODIN and
  JSON are two serialisations of one model.
- **The published GDL2 JSON is the form of the patched tables.** The
  published class tables contradicted the text's own JSON examples, which
  every one of the 1170 corpus guideline files follows. #323 patches the
  tables to that form: a `language` object holding `original_language`; a
  `description` of GDL2's own `GDL2_RESOURCE_DESCRIPTION` and
  `GDL2_RESOURCE_DESCRIPTION_ITEM`, with no other `AUTHORED_RESOURCE`
  member; `term_definitions` per language as `{id, terms}`, whose terms carry
  `id`, `text` and an optional `description`; `term_bindings` per
  terminology as `{id, bindings}` of `{id, codes, termText, uri}`; no
  `is_differential`, `original_language` or `concept_code` in the
  terminology, since the guideline's `language` and `concept` hold them; and
  the optional `id`, `data_type`, `allowed_values`, `units` and rule
  `description` members. Every `id` that repeats its map key must equal it,
  and an empty `term_bindings` is an empty map. The guideline's terminology
  member is `ontology` (#230).
- **The reader reads that form directly.** Expressions are strings and
  nothing carries a `_type`, so the canonical JSON codec `openehr-cds`
  generates does not read a GDL2 file; `ferrotask-gdl2` reads the form
  itself and parses each expression (5.2) (#44). Corpus files that break
  the patched form are corrected by corpus patches under their own `errata`
  issues (14.1): a term without text (#327), a data binding without type
  (#328), a description nested in `language` (#329), an `id` unequal to its
  key (#330), and the non-GDL2 `termId` and `terminology` (#331). The
  corpus runner reads the corrected copies, and the reader refuses each
  uncorrected form, which its negative tests show on the unpatched files.
  FerroTASK's own design.
- **Task Planning definitions:** no specification defines a serialisation for
  TP instances: TP §4.5 places definitions in archetypes and templates of the
  definition classes, and no ITS-JSON schema covers them. FerroTASK reads a
  work plan definition as openEHR canonical JSON applied to the TP classes
  (the `_type` discriminator and attribute names of ITS-JSON, the class and
  attribute names of the TP text). FerroTASK's own design.
- **Task Planning archetypes and templates (Q1, settled on #67):** TP §4.5
  places a work plan at design time in "openEHR templated archetype(s)
  based on the Task Planning definition model", instantiated for a subject
  "from its templated archetypes", which the planner "may adjust ... in any
  way that maintains conformance with its archetypes and template".
  FerroTASK follows that split. ADL2 archetypes and templates of the TP
  classes go into a definition library, an `openehr-adl`
  `ArchetypeRepository`; each is validated with `openehr_adl::validate`
  against the RM extended by the PROC TP 1.7.0 class table, and each
  template is compiled to an OPT2 with `openehr_adl::opt::create_opt`
  (#375). The definition itself stays the canonical-JSON instance above.
  One whose `archetype_details.template_id` (RM `ARCHETYPED`) names a
  loaded template is checked for conformance with that OPT2 before it
  becomes an artefact (section 7.2), and one naming a template the library
  lacks is refused. FerroTASK writes no ADL parser, validator, flattener,
  class table or instance checker: `openehr-adl` 0.9.0 parses and flattens
  all 25 vendored TP artefacts of `adl-archetypes` and compiles their five
  templates to OPT2, and three FerroEHR issues carry the rest (section
  24.5). The conformance runner holds each of the 25 verdicts: the four
  validity artefacts against their `regression` marker, and the eight
  examples that use pre-1.7.0 attribute names refused with VCARM (upstream
  report #376). FerroTASK's own example archetypes and templates are CC
  BY-SA 4.0 (section 14).
- **Unknown members are refused.** A member the model does not define is a
  load error with its JSON path, in both formats, under the strictness rule
  of `.claude/rules/spec-adherence.md`, with no exception: the corpus
  constructs of section 6.7 are members of the patched text.

## 5. Expressions

### 5.1 Task Planning conditions: the Expression Language

TP keeps conditions as strings: `CONTEXT_EXPRESSION.expression: String` and
its `BOOLEAN_CONTEXT_EXPRESSION` subtype (TP §5.2), used by
`SUBJECT_PRECONDITION`, `CONDITION_BRANCH`, `DECISION_GROUP.value`,
`DECISION_BRANCH.value_constraint` (a `BOOLEAN_CONTEXT_EXPRESSION`,
§6.7.5.7) and `STATE_TRIGGER`. The repeat terminate condition is no
expression of its own: `TASK_REPEAT.terminate_condition` is a `PLAN_EVENT`
(§6.2.5.8). For a `STATE_TRIGGER` FerroTASK evaluates its expression
before each further repetition; for any other `PLAN_EVENT` (a timer, a
notification) repetition stops once that event has occurred. The reading of
a non-trigger event is FerroTASK's own design, since §6.2.5.8 says only that the
condition is "tested prior to each further potential repetition". TP §5.2
names the
Expression Language as their language and carries the note "this section needs
to be upgraded to latest EL and BMM model".

**Decision:** TP conditions are parsed, type-checked and evaluated by
the family's `openehr-lang` crate (FerroEHR), and FerroTASK has no EL
parser, tree, type checker or evaluator of its own. Ground: the family rule
that a published crate is reused and never duplicated. `openehr-lang` 0.10.0
carries a hand-written EL parser that follows the vendored `ElParser.g4` and
`ElLexer.g4` of openEHR-antlr4 `767ce213` with their cADL2 imports. It needs
no ANTLR runtime and runs over the workspace's one lexer for the ADL, ODIN,
BEL and EL family. FerroTASK uses three of its public functions:

- `openehr_lang::v1_1::el::ast::parse_expression` reads one `elExpression`
  of any type into the crate's own tree, `ast::Expr`. The grammar has no
  boolean-only production, so an assertion is an expression FerroTASK
  requires to type as `Boolean`.
- `check::check(&Expr, &impl TypeEnv)` types the tree against the type
  environment FerroTASK implements (below).
- `eval::evaluate(&Expr, &impl ValueEnv)` evaluates it against the value
  environment FerroTASK implements over the plan's context values, with
  absent values as section 6.3 defines them.

FerroTASK keeps the `ast::Expr` of each expression in its compiled program.
At load it walks the tree for the automation policy: every `Feature` with
no scoper and no arguments, other than a name a `Quantified` node binds,
and every `BoundVariable` is a free variable. Each is resolved against the
plan's context variables and classified as patient-derived or workflow
(section 10.1). A production the parser does not realise is a typed
refusal (`ElError::Unsupported`), and FerroTASK refuses an artefact that
meets one.

What FerroTASK reuses and what it writes. None of the reused pieces is a
specification defect.

| Piece | Where it lives |
|---|---|
| Lexing and parsing every `elExpression`, operator precedence from the grammar (the tables patched to it, #114), literals as Foundation Types, decision tables, the `matches` leaf and the quantifiers, into `ast::Expr` | reused: `openehr-lang` 0.10.0 (`v1_1::el::ast`, `v1_1::lexer`) |
| Type checking an `ast::Expr` against a caller's type environment | reused: `openehr-lang` 0.10.0 (`v1_1::el::check`, `v1_1::el::types::TypeEnv`) |
| Evaluating an `ast::Expr` against a caller's value environment | reused: `openehr-lang` 0.10.0 (`v1_1::el::eval`, `v1_1::el::value::ValueEnv`) |
| The type environment and the value environment over the plan's context variables, and the walk that classifies free variables for the automation policy (section 10.1) | FerroTASK's own, in `ferrotask-engine` |

**The EL and DL boundary.** LANG EL has a "Decision Tables" chapter (EL
§5.4) and the BMM 3 expression model has `EL_CASE_TABLE` and `EL_CASE`, but
the grammar files the productions under the Decision Language prefix
(`dlCaseTable`, `dlConditionTable`), and the Decision Language is PAUSED.
The text and the BMM agree, so FerroTASK reads case tables as EL. The
inconsistency is an `errata` issue, #56 (section 14.1), with a patch only if a line
of text proves wrong.

**The EL text against the grammar.** Where the EL text and the grammar of
its Appendix A differ, the grammar is the syntax, precedence included, and
the text is patched to it (upstream reports 16 and 21 to 24). Where both are
silent, FerroTASK adopts the decision `openehr-lang` implements, each
recorded once in its `errata` issue: the decided silences of FerroEHR #7362,
#7373, #7377, #7381 and #7383, from the nesting bound to the three-valued
logic. The numbers follow BASE `foundation_types`: `Integer` and `Real` are
32-bit, `Integer64` and `Double` 64-bit.

**The version.** `openehr-lang` 0.10.0 publishes all three functions with
the grammar's precedence and the BASE number sizes (FerroEHR #7392), and
FerroTASK compiles and evaluates every TP condition through it in its
`condition` module. Q2 is closed: the EL subset is the one `openehr-lang`
realises.

EL is DEVELOPMENT and its object model, the BMM3 expression package, is
PAUSED. FerroTASK records the `openehr-lang` version it parses with, and a
change upstream is a new, recorded pin.

**Typing.** TP §5.2 types context variables with `EL_TYPE_DEF` (#226
patches the text's `EXPR_TYPE_DEF`, a name no specification defines), which
it marks for replacement by a BMM equivalent that was never published.
FerroTASK types each context value with a BASE foundation type or an RM
`DATA_VALUE` type, declared by the variable's populating call (a stored AQL
query's select clause, or a GDL2 guideline's output). FerroTASK type-checks
every expression at artefact load with `check::check`, handing it that type
environment, and an expression that does not type-check refuses the
artefact. FerroTASK never runs an expression it has not type-checked. The
type environment is FerroTASK's own design.

### 5.2 GDL2 expressions: a grammar of our own

The published GDL2 §6.1 says the expression grammar "is implemented using
javaCC specifications" and links
`https://github.com/gdl-lang/gdl2/blob/master/src/main/javacc/expressions.jj`,
which answers 404: the repository does not exist (upstream report 9). The CDS
component page offers the GDL1-era `expression.jj`, which has no `log1p` and
none of the GDL2 function token set (upstream report 11). `openEHR/gdl-tools`
carries a newer `expression.jj` that adds `fired`, which #134 adds to
GDL2's `OPERATOR_KIND` by patch, and `log1p`, but it lacks `sin`, `cos`,
`count` and `sum` of `FUNCTION_KIND`, so it is no GDL2 grammar either. No
normative GDL2 grammar exists, and the patched text says so: #107 makes §6.1
read "No grammar file for these expressions is published", and #109 makes
the component page describe its file as "JavaCC rules for GDL 1; no grammar
file for the GDL2 expressions is published".

**Decision:** FerroTASK's GDL2 expression grammar is its own, written from the
GDL2 text. It takes:

- the operator set of `OPERATOR_KIND` (§5.3.2.5) as patched, `FIRED`
  included, written `fired($gtNNNN)`, whose operand is a `VARIABLE`
  holding a rule's gt-code (6.7); `!fired($gtNNNN)` is `NOT` applied to it;
  and `FOR_ALL` written `∀(...)` only, the one form §5.3.2.5 gives it
  ('∀'). The GDL1 JavaCC spelling `for_all(...)` is refused at load as an
  unknown operator, and no corpus guideline writes either form (6.6);
- `UNARY_MINUS` (#335), a prefix `-` that binds as `!` does, the negation
  of a numeric or quantity operand, so `(-1)` and `(-1),1` read as
  parenthesised negations; a negative ordinal (`-2|local::at0006|50 to
  59|`) is the ordinal constant's signed value;
- the function set of `FUNCTION_KIND` (§5.3.2.7), with `max` and `min`
  taking one argument: a second is refused (#336);
- the constant classes of §5.3.2 as patched: String, Integer, Real (#123,
  below, and the reserved word `e` for Euler's number, #335), Boolean,
  DateTime, Date (`DATE_CONSTANT`, `(YYYY-MM-DD)`, #335, which compares
  with a `DV_DATE` and is refused against a `DV_DATE_TIME` at compile),
  CodePhrase, CodedText, Ordinal and Quantity,
  and the literal `null`, a `NULL_CONSTANT` (#321) that is an operand of
  `==` and `!=` only: `x == null` is true when `x` is known absent, false
  when it is present, and unknown only when `x` is unknown (6.3), and
  `!= null` is its negation;
- variable references `$gtNNNN`, with an optional `|label|` held in
  `VARIABLE.name` and never read by evaluation, and an optional attribute
  after a dot held in `VARIABLE.attribute` (#321), and `$currentDateTime`,
  a `VARIABLE` whose value is a `DV_DATE_TIME`. The attribute is one name
  of the table `321-variable-attribute-path.patch` adds to VARIABLE, each
  with the RM types it admits and the value it reads or sets: `magnitude`
  (`DV_QUANTITY`, `DV_COUNT`), `unit` (`DV_QUANTITY.units`), `precision`,
  `numerator`, `denominator`, `value`, `term` (the coded text, or the
  ordinal's symbol text), `code` and `terminology_id` (of the defining
  code), `year`, `month` and `day` (of a date or date-time) and
  `null_flavor` (of the `ELEMENT`). Each attribute has one name: the
  spelling the GDL2 text writes (§4.3.3 writes `.unit`), and otherwise the
  corpus majority. The minority spellings are refused at load as unknown
  attributes, with their corpus counts on #321: `units` (43), `count` (36,
  where `magnitude` names a `DV_COUNT` 775 times), `label` (2, which `term`
  names), and the test-resource forms `sum` (3) and `create(...)` (3);
- in a data binding's `predicates`, an archetype path as an operand
  (`/data[at0001]/items[at0002.1] is_a local::gt0105`, the GDL2 §2.3
  example) and `max(path)` and `min(path)` (6.4). The published §5.2.2.4
  limits predicates to gt-codes of variables, which its own §2.3 example
  contradicts (errata issue #45). `45-data-binding-predicates-paths.patch`
  corrects `DATA_BINDING.predicates`: a predicate "may take as an operand
  an archetype path within the bound archetype", and `max(path)` and
  `min(path)` "keep the entry with the greatest or the least value at the
  path". The path operand is a `VARIABLE` whose `path` holds the archetype
  path and whose `code` is the binding's gt-code (#321); a path anywhere
  else is refused at load.

**Real literals.** The published GDL2 §5.3.2 defines no real constant: its
constant classes are the other eight above, and `INTEGER_CONSTANT.value` is
an `Integer`. Its own §4.3.3 examples write `/ 10.0` and
`* 0.2119377108760385200000000`, and 257 of the 1151 corpus guideline files
(6.2.1) write a decimal literal outside a string, a label, a code and a
quantity constant (errata issue #123). `123-real-constant.patch` adds
`REAL_CONSTANT` to §5.3.2: "Constant of type Real, written as a decimal
literal: one or more digits, a point, one or more digits, and an optional
exponent of `E` or `e`, an optional sign and one or more digits". Its
`name` "is the literal as written", and its `value` is "the decimal number
the literal writes, rounded once to the nearest Real, ties to even".
FerroTASK reads `Real` as IEEE 754 binary64, the number type of 6.6, so the
compiler converts the exact decimal once to the nearest binary64 value and
no literal is rounded twice. Two of the 257 write the exponent form:
`2.72399E-4` in `Progesterone_to_Estrogen_Ratio.v1` and `1.0E-6` in
`Urinary_Protein_Excretion_Estimation.v1`. FerroHEALTH's GDL2 BMM schema
(4.1) carries the class from the patched table.

The corpus at `f11cfd53` is the evidence
for the concrete syntax the text leaves open (literal spelling, precedence,
whitespace). The grammar is written down in the crate's documentation as an
EBNF, labelled "no specification governs this: FerroTASK's own design", and is
recorded with report 9 and its `errata` issues, #107 and #109. The two JavaCC files are read
as prior art only.

Operator precedence and associativity follow the order the GDL1 JavaCC
grammar encodes where GDL2 keeps the operator. Every GDL2 artefact in the
corpus was written against an engine that derived from it. A difference
between that order and an artefact's evident intent is recorded per case.

### 5.3 The Decision Language is not implemented

**Decision:** FerroTASK does not implement the Decision Language. Ground: DL is
PAUSED, its execution model is "TBD" (DL §2.2), its output section is "TBD"
(§3.10), its requirements are "only very rough for now" (§2.1), and it has no
grammar, only an abstract syntax. An implementation would be FerroTASK's own
language wearing DL's name. Decision logic a plan needs goes to GDL2: a
`SYSTEM_REQUEST` whose `SYSTEM_CALL` names a deployed GDL2 guideline evaluates
it for the plan's subject and binds its outputs to the plan's context
variables (section 7.6). The openEHR overview's intent that "decisional logic
is expressed in dedicated Decision Logic Modules, rather than within the
plan" (Overview §6.2) is met by GDL2 guidelines, which are the CDS
component's STABLE decision artefact. If DL is resumed upstream with an
execution model, the decision is reopened.

### 5.4 Terminology

GDL2 `is_a` and `!is_a` test a value against what a guideline binds in
`term_bindings`, a two-level table keyed first by terminology id and then
by gt-code (GDL2 §5.4.2, `TERMINOLOGY.term_bindings`). Its entries
reference "either terms, ontology concepts, or terminology subsets /
ref-sets", and each `TERM_BINDING` holds a list of external codes,
"typically parsed in either URI form or openEHR standard form namespace
'::' code" (§5.4.2, `TERM_BINDING.bindings`). GDL2 §3.3 asks that a term
bind to a concept "in one or several external reference terminologies",
to multiple concepts, and to ref-sets. `OPERATOR_KIND` defines `IS_A` only
as the "Subsumption operator" (§5.3.2.5). Nothing says how a binding
becomes a terminology query, which bindings apply to a value, or what a
value in another terminology gives (errata issue #47). The rules
below are FerroTASK's own design. The deployment's FHIR terminology server
answers every query through the FHIR R4 terminology module, with no code
system embedded (the family's terminology rule).

**Terminology ids.** An openEHR terminology id maps to a FHIR code system
URI through a versioned mapping, the `systems` of the `terminology` runtime
setting (section 25.11). The
shipped defaults come from the FHIR R4 code system registry
(terminologies-systems.html, and icd.html for ICD-10):

| openEHR terminology id | FHIR system URI |
|---|---|
| `SNOMED-CT` (the corpus archetypes and templates, the GDL2 QRISK2 example), `SNOMED CT` (a corpus guideline), `SNOMED_CT` (the GDL2 §5.4.2 example) | `http://snomed.info/sct` |
| `LOINC` | `http://loinc.org` |
| `ICD10` (the GDL2 §2 example), `ICD-10` (the GDL2 QRISK2 example) | `http://hl7.org/fhir/sid/icd-10` |
| `ATC` | `http://www.whocc.no/atc` |

The R4 registry names no URI for NPU, which ten corpus guidelines bind, so
a deployment that runs them configures NPU's URI itself. The same holds for
the other ids the R4 registry does not name, such as the `DBP`, `READ2`,
`ICD-10-UK`, `ICD-10-SE` and `CIE-10-CM-ES` bindings of the GDL2 QRISK2
example, whose `SNOMED-CT` and `ICD-10` bindings the defaults resolve. A
national ICD-10 edition is never aliased to the WHO edition. The compiler
resolves each terminology id that holds a binding an `is_a` reaches, and
refuses at load an id the mapping does not name, with the id and its JSON
path. A terminology id whose bindings no `is_a` reads makes no query and
needs no mapping. The compiled program and every decision record carry the
mapping version. A new mapping version that changes a URI an artefact
resolves is a changed program, refused until it is compiled and approved
again, as a changed OPT is (6.8).

**Each code by its form.** The compiler classifies each code of a binding
at load:

- **A code** in the `namespace::code` form (`LOINC::6301-6`), its system
  the mapped URI of the namespace; or a code URI, one that starts with a
  code URI prefix the mapping configures for the binding's terminology,
  such as the `http://who.int/icd10/id/` of the GDL2 §2 example, the code
  being the rest. A code URI prefix is a non-empty absolute `http`,
  `https` or `urn` URI that the system URI does not start with, that is no
  implicit value set form, and that overlaps no prefix of another system;
  the mapping refuses any other, with its field path. A code is a code binding: `CodeSystem/$subsumes` with
  the bound code as `codeA` and the value as `codeB`, both in the code's
  system. `subsumes` and `equivalent` are true, `subsumed-by` and
  `not-subsumed` false.
- **An implicit value set** of the system, such as a SNOMED CT ref-set
  (`http://snomed.info/sct?fhir_vs=refset/<id>`) or an ECL expression
  (`http://snomed.info/sct?fhir_vs=ecl/<expression>`, FHIR R4 "Using SNOMED
  CT with HL7 Standards", implicit value sets): `ValueSet/$validate-code`
  of the value against it, its `result` the answer.
- **Any other URI**, taken as the canonical URL of a `ValueSet`: checked at
  load with `ValueSet/$expand` and `count` 0, refused when the server knows
  no such value set, and answered by `ValueSet/$validate-code` as above.
- **Anything else** is refused at load with the binding and its JSON path.

**Which bindings apply.** A value is tested only against the bindings of
the gt-code whose terminology maps to the value's own system, the mapped
URI of the value's `defining_code.terminology_id`. Within those, `is_a` is
true when any code answers true, and false when every code answers false.
A failed call, with no code answering true, is a typed evaluation failure.

**A value whose terminology id the mapping does not name.** A CDR value
whose `defining_code.terminology_id` the mapping does not name has no
system. Its `is_a` and `!is_a` give unknown (6.3), as for a value in
another terminology, with no terminology call. The evaluation counts it in
the unmapped terminology metric of section 25.7, labelled with the id, and
the decision record names the id, so an operator sees it and can extend
the mapping. It is never false, never an error and never silent.

**A value in another terminology.** A value whose system has no binding
under the gt-code, such as a LOINC-coded analyte against the NPU-only
`CKID_U25_EGFR.v0.1.0`, gives unknown (6.3), never false and never an
error. `!is_a` of unknown is unknown, so the rule does not fire and the
trace names the terminology that had no binding. Translating such a value
through `ConceptMap/$translate` is a stated option a deployment may turn on
(the `translate` of the `terminology` setting); it is off by default, and
FerroTASK does not translate unless it is set.

**An uncoded or absent tested element.** GDL2 reads `is_a` over coded
terms: it is the "Subsumption operator" (§5.3.2.5), a binding ties a term
to concepts of external terminologies (§3.3, §5.4.2), and the §2 example
reads its predicate as "the diagnosis is gt0105". A plain `DV_TEXT` with no
`defining_code` names no concept, and an absent element names nothing, so
neither can be subsumed by a binding. Free text can still name the bound
concept, so neither can be shown outside it either. GDL2 does not say this
outright (errata issue #47). FerroTASK makes no terminology call
for such an element, and `is_a` and `!is_a` answer alike:

- in a data-binding predicate, the entry is dropped (below);
- in a `when` or a pre-condition, both give unknown (6.3), as for a value
  in another terminology, so the rule does not fire and the guideline
  does not apply. An author tests absence with `== null`.

The evaluation counts each case in the uncoded `is_a` metric of section
25.7, labelled by artefact and binding, and the decision record names the
entry and whether its element was uncoded or absent.

**`is_a` in a data-binding predicate.** A data binding's `predicates` may
test an element with `is_a`. The corpus writes 21 such predicates, in 9
guidelines, such as
`.../items[at0024] is_a local::gt0052|Creatinine code|` in
`CKID_U25_EGFR.v0.1.0`, which selects the creatinine analyte entry. An
`is_a` predicate is never compiled into AQL (9.2). The binding's AQL fetches
the candidate entries without it, and the engine then tests each entry
through the calls above:

- true keeps the entry;
- false drops it;
- an entry whose tested element is uncoded or absent is dropped under
  `is_a` and `!is_a` alike (above), so it is not selected and never makes
  the variable unknown. A free-text "Creatinine" entry is therefore dropped, but it is
  named in the decision record and counted in the metric, so the operator
  sees it and it is never lost silently;
- unknown, from a value in another terminology or under an unmapped
  terminology id, keeps no entry as a match and makes the bound variable
  unknown (6.3) for this evaluation, `== null` and `!= null` of it
  included, so it never reads as absent. The decision record names the
  entry and its terminology id;
- a failed call fails the evaluation with a typed error (section 11.2),
  never a guess.

GDL2 does not say where a predicate is evaluated; this is FerroTASK's own
design.

`local::` codes resolve inside the artefact's own terminology. A server
that does not support the operation or the value set, and a call that
fails, give a typed evaluation failure carrying the server's status and
`OperationOutcome`, never a "not subsumed" or "not a member" answer. A
`$validate-code` `result` of `false` is "not a member" only when its
`issues` hold no `fatal` issue and no `error` issue whose `tx-issue-type`
is other than `not-in-vs`, `invalid-code` or `code-rule`, and it names no
unknown code system; an unknown value set or code system, a value set the
server cannot expand, or any other error is the typed failure. The
client is the family's `ferrobridge-term` crate, which carries
`CodeSystem/$subsumes`, answered as a typed `SubsumesOutcome`, and
`ValueSet/$validate-code` with a value set named by canonical URL
(`Client::validate_code`), `ValueSet/$expand` with `count`
(`Client::expand`), `$lookup` and `$translate` (Q5, settled).

## 6. GDL2 evaluation

GDL2 defines the model, the places expressions occur (§4.3.1), that
pre-conditions gate the whole guideline (§4.3.2), that the assertions of a
`when` combine with AND (§4.3.3), local variables (§4.3.5) and output
templates (§4.4). It also governs four points this section builds on:

- **Rule order.** `RULE.priority` "Indicates the evaluation order of Rules
  within a Guideline. Rules with a higher priority value are executed first"
  (§5.2.2.3), and §2 repeats it ("Higher priorities are executed earlier").
- **What a rule reads and writes**, as patched (#138, #231). "The when
  assertions may mention 'input' type variables, environment variables,
  and 'output' type and local variables that a default_actions assignment
  or a rule executed earlier in priority order assigns" (§5.2.2.3). Each
  `then` action "is a STATEMENT, either an ASSIGNMENT or a USE_TEMPLATE";
  an assignment "assigns an 'output' type variable or a local variable",
  and "an 'input' type variable is never assigned".
- **Chaining.** "It shall be possible to chain the execution of several
  guidelines" (§3.5), and when a guideline does not apply, "execution will
  pass to other guidelines or terminate" (§4.3.2).
- **The functions.** `FUNCTION_KIND` defines `abs`, `ceil`, `floor` and
  `round` (§5.3.2.7), and `OPERATOR_KIND` defines `FOR_ALL` (§5.3.2.5).

It does not define ties between equal priorities, re-firing, conflict
resolution, null semantics or the treatment of missing and repeated values.
In the prior art the two Cambio engines disagree: one is a Drools
production system with salience and `no-loop`, the other a single
sequential pass with no tie-break. Each subsection below says which of its choices the text
governs and labels the rest "no specification governs this: FerroTASK's own
design". The choices are made for determinism and traceability and checked
against the corpus (section 14), where a disagreement is adjudicated against
the GDL2 text and never matched silently.

### 6.1 One evaluation

One evaluation runs one compiled guideline (or one declared guideline set,
6.5) for one subject at one instant. Its inputs are the compiled program,
the subject's EHR id, the evaluation instant passed in by the caller, and a
data port. Its output is a value: the outputs, and the decision record of
section 8.4. The core reads no clock and does no I/O of its own.

The steps, in order:

1. **Bind the inputs.** For each `INPUT` data binding, read through the port
   the entries of its `model_id` (within `template_id` when given), apply
   its `predicates` (an `is_a` one per entry after the read, 5.4), and
   bind each element gt-code to the values found.
   Only the paths the guideline binds are read (GDPR Art 25).
2. **Evaluate `pre_conditions`.** Every assertion must be true. If one is
   false or unknown (6.3), the guideline "is considered by the execution
   engine as not applying" (GDL2 §4.3.2): the evaluation ends with no output
   and a record that says which pre-condition held it.
3. **Run `default_actions`** in declaration order.
4. **Run the rules** (6.2).
5. **Collect the outputs**: the `OUTPUT` bindings' element values and the
   renderings the `USE_TEMPLATE` statements made (6.2, GDL2 §4.4), in the
   order they were made.

### 6.2 Rule order: one pass by priority

Rules run ordered by `priority` descending, the higher number first, as GDL2
§5.2.2.3 requires ("Rules with a higher priority value are executed
first"). Three choices inside that order are FerroTASK's own design, since the text
does not make them (the ties, the single pass and no re-firing); the
statements a `then` holds come from the patched text:

- **Ties** between equal priorities are broken by the rule's gt-code in
  ascending numeric order. This replaces the reference interpreter's
  hash-map order, the exact defect the prior art names.
- **One pass.** Each rule is evaluated once against the state the rules
  before it left. When its `when` holds, its `then` statements run in
  declaration order. A rule with no `when` fires: `RULE.when` is 0..1, and
  the GDL2 §2.3 rule `gt0026` has none and must run to set its total
  (errata issue #48). A single pass is the GDL2 interpreter's model
  and makes the trace a list a reader can follow.
- **`use_template` in `then`.** The published §4.3.3 and §4.4 place
  `use_template($gtNNNN)` in a `then`, while the published `RULE.then` is a
  list of `ASSIGNMENT` and `STATEMENT` has no subtype that could hold it
  (errata issue #231). `231-rule-then-statements.patch` retypes `RULE.then`
  as a list of `STATEMENT`, "either an `ASSIGNMENT` or a `USE_TEMPLATE`,
  and the actions execute in the order given", widens §4.4 to name the
  statement, and adds the `USE_TEMPLATE` class to §5.3.2, so `RULE.then`,
  §4.3.3 ("then Statement(s)") and §4.4 agree. `USE_TEMPLATE` has
  `template_id`, "a key of `GUIDELINE_DEFINITION.templates`", and optional
  template-local `assignments`, and is written `use_template($gtNNNN)` or
  `use_template($gtNNNN($gtA=expr;$gtB=expr))`, the form the bjornna/gdl2
  test resources use; FerroTASK reads and writes both. "Each execution of
  the statement renders the template once, when it executes": its
  template-local assignments are evaluated in order, every `{}` mention
  takes the current value of its variable, and a template-local variable
  holds its value "only within the rendering this execution makes". The
  renderings join the output in the order they were made, so the two
  statements of `use_template_with_quantity_twice_set_value_test.v0.1` give
  two renderings. The target and the assignments are checked at load
  (6.8).
- **No re-firing.** A rule never fires twice in the same evaluation, and a
  later assignment never re-evaluates an earlier rule. An assignment to the
  same variable twice keeps the last value; both are in the trace.

### 6.2.1 What a rule may read and assign

GDL2 §5.2.2.3, §4.3.5 and the `RULE` description disagree on what a `when`
may read (upstream report 18). #138 patches §5.2.2.3 and the `RULE`
description to one sequential reading that agrees with §4.3.5: a `when`
may mention an `INPUT`-bound variable, `$currentDateTime` (the environment
variable the description admits) and an `OUTPUT`-bound or internal variable
that a `default_actions` assignment or a rule earlier in the order of 6.2
assigns, and it reads the value the last of those assignments set. The
gdl-lang/gdl2 interpreter evaluates a guideline this way, in one
priority-ordered pass. gdl-tools runs a Drools agenda, which can activate a
rule again after a later assignment; the patched text does not admit that.
The corpus is written in the sequential reading, as the counts below show.

The corpus at `f11cfd534d6fb4bd5def85b0c96d6ed17a5defe0` holds 1151
guideline files, counted in the git tree at the pin: 1148 `*.gdl2.json`
files and three other guideline JSON files, with the one `*.test.json` left
out. Two pairs of names differ only by case
(`BSA_Dubois_calculation.v0.0.1.gdl2.json` and
`Rule_of_Nines.v0.0.1.gdl2.json`), and each pair is the same blob, so a
checkout on a case-insensitive file system shows 1149. Every corpus count
in this record is over the 1151 files, each blob of a case pair counted. A
mention is a `$gtNNNN` in an expression, outside a `|label|` and outside
the argument of `fired()`, which names a rule. Of the 1151, 1149 carry a
definition, and 725 have a `when` that mentions a non-input variable: 711
an `OUTPUT`-bound one and 26 an internal one, with some guidelines doing
both.

Two shapes stay refused at load, each with a typed diagnostic that names
the rule, the statement, the variable and its JSON path:

- **`WhenReadsUnassigned`:** a `when` mention of an `OUTPUT`-bound or
  internal variable that no `default_actions` assignment and no earlier
  rule assigns. It could only ever read absent, and the patched text admits
  only a variable an earlier assignment sets. Thirty-one corpus guidelines
  fall in this case.
- **`ThenAssignsInput`:** a `then` or `default_actions` statement that
  assigns an `INPUT`-bound variable. The patched `RULE.then` admits an
  output or a local variable and says an input variable is never assigned,
  so the value read from the CDR is the value every statement reads, and
  the check of section 10.3 that every bound input was read present runs
  on it. Seventeen corpus guidelines assign one, for example
  `$gt0004|Interdialytic period|.magnitude = $gt0004|Interdialytic
  period|.magnitude / 60` in `Residual_Renal_Function_RRF_Calculation.v0.0.2`.

An assignment in a `then` or in `default_actions` assigns an
`OUTPUT`-bound variable or an internal variable, so a calculation can keep
an intermediate value. A `then` expression may read input, output and
internal variables, including what earlier assignments set (the §4.3.3
QRISK2 example accumulates its output that way). Within one guideline a
rule's output feeds a later rule's condition this way; across guidelines,
chaining as GDL2 §3.5 requires runs in topological order (6.5).

### 6.3 Absent values and three-valued assertions

An element with no value read is **absent**. `== null` is true for an absent
operand, false for a present one and unknown for an unknown one; `!= null`
the reverse (the patched `NULL_CONSTANT`, #321). `is_a` and `!is_a` on an absent element drop
the entry in a data-binding predicate and give unknown elsewhere (section
5.4). Every other operator with an absent operand, a function or an
arithmetic operator included, gives **unknown**, except `count` and `sum`
over a binding that selected no entry, which give 0 (6.4). `&&`, `||` and `!` follow Kleene's three-valued logic (`false &&
unknown` is false, `true || unknown` is true, `!unknown` is unknown). At a
rule boundary or a pre-condition, unknown counts as not satisfied: the rule
does not fire, and the trace records the assertion and the absent input. An
absent input is never defaulted to a value (the never-list of section 10).
A false assertion likewise means a rule that does not fire or a guideline
that does not apply, as `RULE.when` (§5.2.2.3) and §4.3.2 say, and never an
exception. The published `ASSERTION` (§5.3.2) raised one at runtime, against
both (errata issue #48); `48-assertion-no-exception.patch` makes it say "An
assertion that is not `True` generates no exception: in a rule's when the
rule is not fired, in pre_conditions the guideline does not apply, and in a
data binding's predicates the entry is not bound".

**An unknown value.** A bound variable that section 5.4 makes unknown, and
every value computed from it, carries unknown through the rest of the
evaluation:

- `count`, `sum`, `max` and `min` over a list with any unknown member give
  unknown;
- a function or arithmetic operator with an unknown operand gives unknown,
  and so does a comparison on it;
- `FOR_ALL` (6.6) takes an unknown entry under Kleene logic;
- a `then` that assigns from an unknown expression assigns unknown;
- an output whose value is unknown is never committed, applied or sent,
  and the decision record names it and the binding that made it unknown;
- an unknown input counts as not present for the check of section 10.3.

GDL2 has no unknown value; this is FerroTASK's own design, the reading of
6.3's three-valued logic carried through values.

The trace says "not available" for an absent input and does not distinguish
data the CDR does not hold from data the caller may not see, so an EHDS Art 8
restriction is never revealed through an output (section 11.3).

### 6.4 Repeated values

A binding whose predicates leave more than one entry binds each element to a
list. The aggregate functions `count`, `sum`, `max` and `min` take the list.
Any other use of a multi-valued element gives an **ambiguous input** outcome
for the rule or pre-condition that uses it, which does not fire, recorded with
the binding and the count. GDL2 data bindings commonly select one entry with a
`max(/data/events/time)` predicate, whose operand is a `VARIABLE` holding
the path in `VARIABLE.path` (5.2); FerroTASK evaluates that predicate form as
"the entry with the greatest value at the path", ties broken by the
composition version uid, so the selection is deterministic. FerroTASK's own design.
Quantities in different units compare by UCUM conversion (section 6.6). The
universal quantifier `∀(...)` (6.6) is the one other construct that takes a
multi-valued element whole; it is written in that form only (5.2).

**Aggregates over no entries.** GDL2 defines `count` as "Count of
instances of an element" and `sum` as "Total sum of N element values"
(§5.3.2.7) and says nothing of a binding that selected no entry after
its predicates (errata issue #48). FerroTASK decides:

- `count` gives 0 and `sum` gives 0, the empty sum. An empty `sum` over a
  `DV_QUANTITY` element gives 0 in the binding's declared unit, or unknown
  when the binding declares no unit;
- `max` and `min` give absent, so any use of the result is unknown (6.3);
- an entry a data-binding predicate dropped as uncoded or absent (5.4) is
  not counted. Each drop is recorded in the decision record and shown by
  the explanation endpoint (11.4), for example "1 uncoded entry excluded",
  so a clinician can check a proposal that rests on `count == 0`;
- an unknown entry, from a value in another terminology or under an
  unmapped terminology id, still makes `count` and `sum` unknown (6.3).

FerroTASK's own design where GDL2 is silent.

### 6.5 Chaining across guidelines

GDL2 requires chaining: "It shall be possible to chain the execution of
several guidelines in order to support complex decision making process"
(§3.5), and when a guideline's pre-conditions fail, "execution will pass to
other guidelines or terminate" (§4.3.2). It names no mechanism, so the
mechanism below is FerroTASK's own design. Inside one guideline a later rule
reads an earlier rule's assignment (6.2.1); chaining carries one
guideline's result to another guideline's condition.

FerroTASK runs a **guideline set**, a deployment record that names its
members: each member's `OUTPUT` elements may feed another member's `INPUT`
elements of the same archetype and path. The order is the topological order
of those output-to-input edges, ties broken by guideline id; a cycle refuses
the set at deployment. A member whose pre-conditions fail produces no output
and the set moves on to the next member, as §4.3.2 says. Inside a set, an
output is passed in memory; it is not committed to the CDR to be read back. A
guideline outside a set never sees another's outputs. This replaces the
reference interpreter's list order with no dependency analysis.

### 6.6 Numbers, time and determinism

Magnitudes are IEEE 754 binary64. The transcendental functions (`exp`, `log`,
`log10`, `log1p`, `sqrt`, `sin`, `cos`) are computed with a pure-Rust `libm`
implementation, so a result is the same bit pattern on every target a release
builds for; the platform's maths library is never called.

The functions GDL2 §5.3.2.7 defines follow its text:

- **`round`** "Returns the closest long to the argument, with ties rounding
  to positive infinity": 2.5 gives 3 and -2.5 gives -2. The result is a
  64-bit integer. An operand whose result does not fit, or a NaN or an
  infinite operand, is a typed evaluation failure, never a saturated or
  zero value (FerroTASK's own design for the cases the text leaves open).
- **`ceil`** returns "the smallest double value that is greater than or
  equal to the argument and is equal to a mathematical integer".
  **`floor`** returns "the largest double value that is less than or equal to the
  argument and is equal to a mathematical integer". Both stay binary64.
- **`abs`** "Returns the absolute value of a double value".
- An absent or unknown operand follows section 6.3: the result is
  unknown.

**Quantities in different units.** GDL2 does not say how two `DV_QUANTITY`
values in different units compare (errata issue #129).
**Decision:** a comparison converts by UCUM through the family's
implementation, the `ucum` module of FerroBRIDGE's published
`ferrobridge-fhirpath` crate, which reads the vendored UCUM 2.2 essence
(`Canonical::parse` and `is_commensurable`). The value comparison
converts one magnitude into the other's unit with `Canonical::convert`, a
`rust_decimal::Decimal` in and out; `compare_size` orders only the units
and never compares two values. Units that do not convert, because they are
not commensurable, are no UCUM expression, or are a special or arbitrary
unit the module refuses, and a `convert` that returns `Overflow` for a
magnitude outside the decimal range, give unknown (6.3), never an error
and never false. So does a `units_system` other than UCUM, which the RM
reads an absent one as; two values whose units and units system are
written alike compare directly. Many corpus literals use spellings that
are no UCUM expression (`gm/dl`, `mEq/l`, `lb`, and `u/l` for enzyme
units, which UCUM reads as the atomic mass unit), so each compares as
unknown against a value in another unit; the engine's suite pins these
spellings. FerroTASK's own design, implemented by #129.

Two constructs the text names without semantics are FerroTASK's own design:

- **`.precision`.** An assignment such as `$gt0003|BMI|.precision = 1` (the
  GDL2 §4.3.3 example) sets the RM `DV_QUANTITY.precision` attribute. GDL2
  states no rounding. FerroTASK keeps every intermediate value at full
  binary64. It rounds the magnitude to that number of decimal places only
  when the value leaves the evaluation (output collection, 6.1 step 5). It
  rounds the shortest round-trip decimal form of the binary64 value, with
  the tie rule of `round` (ties toward positive infinity), so one tie rule
  governs the language.
- **`FOR_ALL`** ('∀', §5.3.2.5). FerroTASK reads it as a unary operator over
  one assertion, written `∀(...)`, the one form the patched text gives it;
  `for_all(...)` is refused at load (5.2). The assertion must mention at
  least one multi-valued element (6.4), all from one data binding; a mention of elements from two
  bindings is refused at load, since the text gives no way to pair their
  entries. The operator iterates the binding's entries and evaluates the
  assertion per entry under Kleene logic: false if any entry gives false,
  otherwise unknown if any gives unknown, otherwise true. A binding that
  selected no entry gives unknown, never a vacuous true, so "every reading
  below a limit" is never satisfied by having no readings. No corpus
  guideline uses it.

`$currentDateTime` is the evaluation instant the caller passed in,
as a `jiff` timestamp with its offset; the core has no other source of time.
Same program, same inputs, same instant: same outputs and same trace, byte
for byte.

### 6.7 Corpus constructs adopted by patch

The corpus uses constructs the GDL2 text lacks or names differently. Each
is adopted into the text by a patch under its own `errata` issue (section
14.1), and FerroTASK reads and writes it like any other member of the
patched text:

- **`FIRED`** (#134). The patch adds `FIRED` to `OPERATOR_KIND`
  (§5.3.2.5), written `fired($gtNNNN)`. "Its operand is a `VARIABLE` whose
  code is the gt-code of a rule of the same guideline. It is `True` if and
  only if that rule fired earlier in the same execution of the guideline,
  and `False` otherwise, so a reference to the rule itself or to a rule
  that executes later is `False`." Earlier means earlier in the order of
  6.2. `!fired($gtNNNN)` is `NOT` applied to it, so `!fired` of the rule
  itself or of a later rule is true. An operand that names no rule of the
  guideline is refused at load, since the patched text requires a rule.
  The gdl-lang/gdl2 interpreter evaluates it this way, checking the set of
  rules fired so far in its priority-ordered pass. gdl-tools matches a
  `FiredRuleReference` fact its converter inserts when a rule fires, and in
  its Drools agenda a fact a lower-salience rule inserts can still activate
  a higher-salience rule, so there a reference to a later rule can be true;
  FerroTASK follows the patched text. It appears in 120 of the 1151 corpus
  guideline files and in 7 of the 25 guideline files of the bjornna/gdl2
  test resources. Five of them reference the rule itself or a later rule,
  and each loads and evaluates by the patched text: the `!fired` guard on
  the rule itself (the Drools no-loop idiom) in `RAADS-14.v1` (4 rules),
  `IES-R.v1` (9) and `Pediatrics_Sirs2.v1` (2), and in the test resource
  `Stroke_prevention_dashboard_case.v1` (2), and the 15 references to later
  rules in `tPA_Contraindications_for_Ischemic_Stroke_guideline.v0`, most
  of them the tautology `fired(x)||!fired(x)`.
- **The `gdl_version 2.1` members** (#135). Six top-level members the
  GUIDELINE table lacks appear in the corpus: `uuid` (110 files), `date`
  and `tags` (90 each), `keywords`, `translatedKeywords` and
  `translatedDescriptions` (45 each). Every file that carries one declares
  `gdl_version` `2.1` (264 of the 1151 do), except
  `rome_iv_diagnostic_criteria_for_child_cyclic_vomiting_syndrome.v0.1.0`,
  which declares `2.0` and carries `date` and `tags`. The patch adds all
  six to GUIDELINE as optional members under those names, with the classes
  `TRANSLATED_KEYWORDS` (`language`, `values`) and `TRANSLATED_DESCRIPTION`
  (`language`, `value`) for the two translated lists. `uuid` "is a `String`
  with no constraint on its form, so the empty string is a value": 13 of
  the 110 `uuid` values are empty, and FerroTASK reads them as values like
  any other. `gdl_version` is the plain `String` the table defines
  and gates nothing: a guideline declaring `0.1` (16 test files), `2.0` or
  `2.1` reads by the same rules, and every member is read in every version.
- **The sequential `when`** (#138), described in 6.2.1.
- **`ontology`** (#230). The GUIDELINE table, the §2.3 and §4 examples and
  their prose say `terminology`; the release's own example files, every
  corpus file and both Cambio models say `ontology`. The patch makes
  `ontology` the one name, and a top-level `terminology` is refused as an
  unknown member.

A misspelt or misnamed attribute is corrected the same way. The §5.2.2.4
table names the data binding's element map `bindings` while every example
and every corpus file writes `elements`, upstream report 10; #108 patches
the table, so `elements` is the one name, and a data binding carrying
`bindings` is refused at load as an unknown member (4.3, #124).

### 6.8 Compile at load

A guideline is parsed, validated and compiled once, when it is uploaded:

- every expression parsed;
- every variable resolved to a binding or an internal variable;
- every variable attribute checked against the RM type of the bound
  element, from the closed table of VARIABLE (5.2, #321), and every
  `VARIABLE.path` held to an operand of its binding's `predicates`;
- every binding path resolved against the archetype or the OPT, fetched
  through the CDR's definition API;
- every type checked;
- every `use_template` target checked against `templates`, and every
  gt-code against the `ontology`;
- every output template's `object` checked to parse as a JSON object, and
  kept as the JSON text the source writes (#335).

The compiled program is immutable and keyed by the artefact's content hash
and the SHA-256 content hash of every OPT it compiled against. The store
keeps those OPTs and the compiled program by hash (section 8.1), so a
restart or a new replica loads them without the CDR. An approval covers
the artefact hash and those OPT hashes together, and so does an A2b grant
(section 10.2). The
engine reads the CDR's OPT for each template id at load and at recompile.
If its hash differs from the stored one, the artefact is refused like a
retired one until it is compiled against the new OPT and approved again. FerroTASK's own
design: a changed template is a changed program, so it needs its own
approval. Evaluation never parses. A guideline that fails any check is refused with
every diagnostic and its JSON path; nothing loads with a warning. Ground: the
prior art (Better validates plan templates at deploy; the CQF engine caches
its compiled form keyed by artefact version), and the rule that a silent
partial load is worse than a refusal.

## 7. Task Planning execution

Section numbers are the TP Release-1.7.0 text's.

### 7.1 Where the plan definition lives

TP §4.5.1 expects a work plan definition instance to be "stored in a
Composition in the patient EHR", and §4.7 calls `WORK_PLAN`, `TASK_PLAN` and
`TASK` "new types of information that can be committed to the EHR". RM 1.1.0
has no such class: the TP classes sit in their own `TASK_PLANNING` package
outside the RM, no ITS-JSON schema covers them, and a CDR that validates
compositions against RM 1.1.0 meets an unknown `_type` in `content`.

**Decision:** plan definitions and plan instances live in FerroTASK's store,
never in the CDR. The EHR holds what the RM can hold: the entries the
performed work produces, each carrying `ENTRY.workflow_id` back to the
FerroTASK task that caused it (section 9.4). Ground: RM 1.1.0 has no storage
for `WORK_PLAN`, and TP §8.3 recommends "that run-time state persistence be
implemented outside the EHR proper". If a later RM release adds the
`TASK_PLANNING` package, the decision is reopened.

### 7.2 Artefacts, instances and the three phases

TP §4.5 and §8.1 name three phases. FerroTASK maps them to three records:

| TP phase | FerroTASK record | Change rule |
|---|---|---|
| Design: the definition (§4.5) | an **artefact**: one immutable work plan definition, keyed by the SHA-256 of its canonical bytes | never changes; a new definition is a new artefact |
| Planning and materialisation (§8.1.1) | a **plan instance**: the artefact hash, the subject's EHR id, and the materialised plan | before activation, any part may change (§8.1.4) |
| Execution (§8.1.2, §8.1.3) | the same instance, activated, with task states, timers and history | after activation, only ahead of the runtime window (§8.1.4) |

A running instance keeps the exact artefact it was materialised from for its
whole life. A new artefact version never changes a running instance. Moving
a patient to it abandons the running instance and materialises a new one:
TP §8.1.4 says that for changes beyond the allowed ones "the current version
if already in use will be abandoned in favour of a newer version". The old
instance ends in the abandoned state with a history record naming the new
instance, and the new instance's history root names the old one (section
25.10).

**Materialisation** (§8.1.1) copies the definition into the instance and
unrolls each `TASK_REPEAT` up to the end of the first runtime window. It
keeps dead branches, since pruning is left to execution and the record then
shows every path the definition offered. It creates the execution history
root.
**Activation** (§8.1.2) starts the timeline clock: every `TIMELINE_MOMENT`
offset becomes an absolute instant from its `timeline_origin`, and every
timer inside the window is written to the store as a durable timer (8.3). The
runtime window defaults to 12 hours, the upper end of the "at least a working
shift (e.g. 8-12 hours)" TP §8.1.2 asks for, and is set per deployment. As the
window advances, the scheduler materialises the next window's repeats, so an
unbounded repeating plan stays bounded in the store. **Termination** (§8.1.3)
follows the text: a task plan ends when its path completes or is abandoned,
a work plan when all its task plans have ended, each with a history record.

### 7.3 The task lifecycle: one closed transition table

`TASK_LIFECYCLE` (§6.2.3.1) has the states planned (0), available (1),
cancelled (2), abandoned (4), underway (5), suspended (6) and completed (8).
The published text names the transitions only in Figure 13 (upstream report
7); #105 adds Figure 13's sixteen transitions to §6.2.3 as a table and says
"no other transition between lifecycle states exists". FerroTASK encodes
that table as one closed table; every other move is a typed refusal that
names the state and the verb.

| From | Verb | To | Who may cause it |
|---|---|---|---|
| planned | `enable` | available | the engine, when §6.2.3.2's availability holds, including the initial tasks at activation (§7.1.2) and the first task of every branch of a parallel group, choice groups included (§6.3.2, §6.7.1), except the branches a condition or decision group does not follow (§7.1.3, section 7.4) |
| planned | `override` | available | a performer; records a `TASK_EVENT_RECORD` of the override (§6.2.3.2); refused on a closed task (section 7.5) and, as a branch choice, on a branch of an undecided choice group whose `override_type` accepts no override (section 7.4, Table B), except a condition or decision group held after an unknown evaluation, a group a resume stops at because a condition is unknown included, where no evaluation result exists to override, so the override is accepted whatever `override_type` says and the commencement after it decides, or on a stopped group releases the stop as Table B column 9 gives (FerroTASK's own design, section 7.4); it exits the task's `TASK_WAIT` and disarms the wait and its timeout (section 7.3); on a node a resume stops at, it releases nothing, and since it disarms the task's own `TASK_WAIT`, that event no longer lets the resume traverse it; in an `EVENT_GROUP` it disarms the branch's event (section 7.4); the stop ends by section 7.8 ("The stop ends with its node") |
| planned | `not_needed` | cancelled | a performer, a `TASK_WAIT.next_state` fired by a human action (§6.9.4.3), a `REMINDER` fired by a human action whose handler names cancelled (§6.9.4.2), or the engine on a branch a group decision leaves unchosen, every branch of a condition or decision group that matches none (§6.3.2, §7.1.3, section 7.4) or through a resume on any trigger, on a task nobody has commenced that the resume passes as an intermediate, a task of a group it passes included, with no `wait_spec` (§7.2.4) or traversed, at once or once its stop ends by section 7.8 ("The stop ends with its node"), by its event, a performer's release of the resume hold or a performer commencing a member of a stopped group (FerroTASK's reading of §7.2.4's "algorithm of cancellation" and "manually overridden"), or leaves on the path it departs (FerroTASK's own correction in the patched §4.6.3, section 7.8) |
| planned | `cant_do` | abandoned | a performer, a `TASK_WAIT.next_state` of abandoned fired by time or performer input (§6.9.4.3), a `TASK_WAIT` timeout (§6.9.4.1), a `REMINDER` or other `TIMER_WAIT` handler naming abandoned, fired by time or by a human action (§6.9.3.2, §6.9.4.2), a group's own timeout on the first tasks of its branches while it is undecided (§7.1.3, section 7.4), or the global timeout on a task whose live wait it unblocks, a task a resume stops at and the first tasks of an undecided group or of a group a resume stops at included (section 7.5) |
| available | `commenced` | underway | a performer, or the engine on an automatic dispatch with `wait = True` (§6.9.5, section 7.6); the commencement of a task a resume stops at, or of a member of a group a resume stops at, releases the stop by section 7.8 ("The stop ends with its node") |
| available | `done` | completed | a performer, or the engine on an automatic dispatch with `wait = False` (§6.9.5, section 7.6) |
| available | `not_needed` | cancelled | a performer, a `REMINDER` fired by a human action whose handler names cancelled (§6.9.4.2), or the engine on a branch a group decision leaves unchosen (§6.3.2, §7.1.3, section 7.4) or through a resume on any trigger, on a task nobody has commenced that the resume passes as an intermediate, a task of a group it passes included, with no `wait_spec` (§7.2.4) or traversed, at once or once its stop ends by section 7.8 ("The stop ends with its node"), by its event, a performer's release of the resume hold or a performer commencing a member of a stopped group (FerroTASK's reading of §7.2.4's "algorithm of cancellation" and "manually overridden"), or leaves on the path it departs (FerroTASK's own correction in the patched §4.6.3, section 7.8) |
| available | `cant_complete` | abandoned | a performer, a `REMINDER` or other `TIMER_WAIT` handler naming abandoned, fired by time or by a human action (§6.9.3.2, §6.9.4.2), any timeout that abandons an available task, a group's own `TASK_WAIT` timeout, a choice group's own `timeout` or the global timeout, wherever the task sits, a performer's `override` having made it available included (section 7.5, a timeout moves a task by its state), or the engine on a dispatch withheld because its wait would begin at or after the global due instant (section 7.5) |
| underway | `suspend` | suspended | a performer, a callback, or a timeout whose handler names suspended (§6.9.5.1) |
| suspended | `resume` | underway | a performer, or a callback (§6.9.5.1) |
| suspended | `cant_complete` | abandoned | a performer, a callback, or a timeout, the global timeout included on a blocking dispatchable task that waits for its callback (§6.9.5.1, section 7.5) |
| underway | `finished` | completed | a performer, or a callback (§6.9.5.1) |
| underway | `not_needed` | cancelled | a performer, or the engine through a resume a human action fires, on a commenced task the resume passes as an intermediate, a task of a group it passes included, or leaves on the path it departs; a resume on other input holds on it until it is terminal, ended by its performer or by the callback it awaits (FerroTASK's own correction in the patched §4.6.3, section 7.8) |
| underway | `cant_complete` | abandoned | a performer, a callback, or a timeout, the global timeout included on a blocking dispatchable task that waits for its callback (§6.9.5.1, section 7.5) |
| cancelled | `retry` | available | the engine, only through a resume, on any trigger, as a new execution of the task: at a resume location earlier on the current path and on its re-run, or at a resume location on a branch the choice of another branch cancelled and on the tasks of that branch control flow reaches after it (§7.2.4, section 7.8) |
| completed | `redo` | available | the engine, only through a resume, on any trigger, as a new execution of the task: at a resume location earlier on the current path and on its re-run, or at a resume location on a branch the choice of another branch cancelled (§7.2.4, section 7.8) |

The verbs are Figure 13's names and are the API's transition verbs (section
11.1). A task starts in planned. The published §6.2.3.2 says each task
"starts in the initial state", a value `TASK_LIFECYCLE` lacks (upstream
report 1); #99 makes it read "starts in the `planned` state", and makes §7.3
say that the algorithms' `Initial` "is not a `TASK_LIFECYCLE` value: it is
the result for an empty input set, and denotes the state before `planned`,
in which the members of the Task Group are not yet materialised". Completed and cancelled are success, abandoned is
failure and terminates the plan with a failure status (§4.6.3).

**The engine's own moves.** The patched §4.6.3 (#113) says setting task
states "is entirely reliant on the system receiving input from
performers, the callback notifications of the target of a Dispatchable
Task included, with the following exceptions, which the system causes
itself: a Task enters the `available` state from `planned` through the
`_enable_` transition when the conditions of Task availability are met,
the initial Tasks of a Task Plan on activation and the first Task in
every branch of a parallel Task Group included, except the branches of a
Condition Group or Decision Group that its processing does not follow
(sections 6.2.3.2, 6.3.2, 7.1.2 and 7.1.3); a Task whose Task Wait is
exited enters instead the state that `TASK_WAIT._next_state_` names, if
that attribute is set (section 6.9.4.3); a Dispatchable Task whose
`_wait_` is `False` is advanced to `completed` on dispatch, which
records only that the work was dispatched (sections 6.4.1 and 6.9.5); a
Dispatchable Task whose `_wait_` is `True` and whose dispatch is
performed automatically enters the `underway` state on dispatch, until a
callback (or timeout) occurs (section 6.9.5); a Plan Item that a timeout
unblocks is transitioned to the state that the `_success_action_` of the
timeout names in `EVENT_ACTION._receiver_thread_next_state_`, and
otherwise to the `abandoned` state, which is the state the Work Plan
global timeout always gives (sections 6.9.4.1 and 6.9.5.1); a Plan Item
for which a Reminder or another Timer Wait fires is transitioned to the
state that its `_success_action_` names in
`EVENT_ACTION._receiver_thread_next_state_`, if that attribute is set
(sections 6.9.3.1, 6.9.3.2 and 6.9.4.2); once a branch of a parallel
Task Group with XOR logic is chosen, which for an Event Group is the
first event on its branches and for a Condition Group or Decision Group
its evaluation, except that for any of these whose `_override_type_` is
set to a value other than `prohibited`, and for a Condition Group or
Decision Group whose evaluation is unknown, it is the performer's choice
of a branch, and which for any Task Group with XOR logic is a performer
commencing any Task of a branch through `_commenced_` or `_done_`, or a
resume to a location on a branch, when that comes first, every Task of
each remaining branch not yet in a terminal state is transitioned to
`cancelled`, effectively cancelling the non-chosen branches, and once a
Condition Group or Decision Group is decided with no branch chosen, its
evaluation matching none, which section 6.7 allows by making the 'else'
branch optional, every Task of every branch is transitioned to
`cancelled` the same way (sections 6.3.2, 6.7, 6.7.1, 7.1.3 and 7.2.4);
a resume on any input, a timer included,
transitions to `cancelled` each Task that it leaves on the path it
departs, or passes on its way to a resume location ahead or on an
alternate path, as an intermediate Task or as a Task of a Task Group it
passes, which it leaves without choosing a branch, and that has not been
commenced, being in the `planned` or `available` state, an intermediate
Task with no `_wait_spec_`, which section 7.2.4 says may be
automatically cancelled, and one it traverses included; a resume that a
performer's action fires also cancels each Task it leaves or passes in
the `underway` state; a resume on any input holds, offering each Task it
leaves or passes that is still in the `underway` or `suspended` state to
its performer, until each of them is in a terminal state, brought there
by its performer or by the callback notification that a Dispatchable
Task awaits (section 6.9.5); and a resume on any input, including one
that the `_resume_action_` of an Event Action fired by a timer causes,
puts the Task or Group at a resume location earlier on the current path,
or on a branch that the choice of another branch has cancelled, back
into the `available` state through `_retry_` from `cancelled` or
`_redo_` from `completed` (section 7.2.4)". Each exception rests on the
sections it cites, so the list is the whole set of moves the text gives
the execution engine or the system itself. Three parts of the resume
exception go beyond §7.2.4 and are FerroTASK's own design (section 7.8).
§7.2.4 names a forward resume "the above algorithm of cancellation with
condition and event checks" and gives a traversed node no state, so
cancelling an intermediate the resume traverses is FerroTASK's reading
of that sentence. §7.2.4 says nothing of the path a resume leaves, so
the cancellation of the Tasks a resume leaves there, the limit of that
cancellation to Tasks nobody has commenced unless a performer's action
fires the resume, and the hold on a commenced Task are FerroTASK's own
correction. Leaving a Task Group the resume passes undecided, its Tasks
split the same way, is FerroTASK's reading of §7.2.4's traversal of a
conditional group, which names no branch. §7.1.3 gives a condition or
decision group whose evaluation matches no branch no outcome, so its
decision with no branch chosen, cancelling every branch, is FerroTASK's
own design, also written into §4.6.3 (section 7.4). So is the
performer's choice of a branch of a condition or decision group whose
evaluation is unknown, whatever its `override_type` says, as the moment
that group's branch is chosen (section 7.4).

FerroTASK takes exactly those moves as the engine's, each a row of the
table above, and no other. Where the text leaves a move's scope open, the
bullet says how far FerroTASK takes it and labels that as its own design:

- **`enable`** when §6.2.3.2's availability holds. On a precondition or a
  `STATE_TRIGGER` that reads patient data it is a proposal to a performer
  (section 10.1).
- **`TASK_WAIT.next_state`**, cancelled only when a human action fires it
  and abandoned otherwise (§6.9.4.3; the never-list below).
- **`done` on a `wait = False` dispatch**, recording only the dispatch: on
  an automatic dispatch by itself, and on a performer's dispatch inside
  that performer's request (below).
- **`commenced` on an automatic `wait = True` dispatch.**
- **The timeout transition.** A timeout abandons by default, through
  `cant_do` from planned and `cant_complete` from available, underway and
  suspended. A timeout handler may name another state Figure 13 reaches
  from the task's state, which in practice is suspended through `suspend`
  from underway, and never completed. A timeout fires only while it is
  armed in a live scope (section 7.5). The global timeout always abandons,
  and only the plan items it unblocks, a wait that would begin at or after
  its due instant included, a withheld dispatch's task among them (section
  7.5).
- **A `REMINDER` or other `TIMER_WAIT` handler's next state**, which the
  load check below limits to abandoned when time fires it, and to
  cancelled or abandoned when a human action fires a `REMINDER`.
- **The XOR cancellation**: `not_needed` on the branches a group decision
  leaves unchosen in a parallel group with XOR logic, a choice group
  included (§6.3.2, §6.7.1), and on every branch of a condition or
  decision group whose evaluation matches none (section 7.4). A
  performer's choice of a branch of a condition or decision group whose
  evaluation is unknown is a decision of the same kind (section 7.4). It is part
  of the decision, made in the decision's transaction, and covers every
  task of those branches not yet terminal, none of which a performer has
  commenced, since the first commencement of any task of a branch is
  itself the decision (section 7.4, Table B). Reading "commencing" as `commenced` or `done`, a
  cancellation deciding nothing, and the whole branch as the
  cancellation's scope are FerroTASK's own design within §6.3.2 and
  §7.1.3.
- **The moves of a resume** (section 7.8), split by whether a performer
  has commenced the task. On any trigger, `not_needed` from planned or
  available on each task the resume leaves on the path it departs or
  passes as an intermediate, nobody having commenced it: an intermediate
  with no `wait_spec` ("may be automatically cancelled", §7.2.4), one
  the resume traverses (a forward resume is "the above algorithm of
  cancellation with condition and event checks", §7.2.4), each task of a
  group it passes, which it leaves undecided, and a departed one
  (FerroTASK's own correction: §7.2.4 says nothing of that path). On a
  resume a human action fires, also `not_needed` from underway on each
  such task. A task left in underway on non-human input, or in suspended
  on any input, holds the resume, with a worklist item, until it is
  terminal, ended by its performer or by the callback it awaits. And
  `retry` or `redo` at a resume location earlier on the current path or
  on a branch the choice of another branch cancelled, on any trigger, a
  timer included (§7.2.4). Every resume patient data can steer, through
  its trigger, a condition it traverses or a wait it passes, is a
  proposal a performer confirms, whatever fired it and whatever its kind
  (section 7.8). On the re-run that follows a current-path resume, the
  engine also takes `retry` or `redo` on each finished task control flow
  reaches again, each a new execution of the task that replaces the
  first, and after an alternate-path resume onto a cancelled branch it
  takes `retry` on each cancelled task of that branch control flow
  reaches after the resume location (section 7.8), FerroTASK's own
  design within §7.2.4.

A callback is input from the dispatch's target in the sense of the patched
§4.6.3, so the edges it causes (below) are no move of the engine's. The
callback the engine produces for a built-in call when the call completes
(section 7.6) counts as that target's input too: the built-in system is
the target, and the engine only carries its result. An
automatic dispatch, on which the engine takes `commenced` or `done` by
itself, is one of:

- a `SYSTEM_REQUEST` the engine calls unattended to an operation of class
  `logistics` on a workflow trigger (section 7.6);
- a `SYSTEM_REQUEST` to a built-in system, `cdr.aql` or `gdl2.evaluate`,
  an internal read with no external effect, on any trigger (sections 7.6
  and 10.1);
- a `HAND_OFF`, which posts a work item for the linked task plan and does
  no clinical work itself (section 7.6).

This list is closed. The engine makes an automatic dispatch only in a
live scope (section 7.5), never for a closed task, never in a branch of a
group with XOR logic before the group is decided (section 7.4), and never
when
its wait would begin at or after the global due instant (section 7.5).
Every other dispatch is made by a performer: an
`EXTERNAL_REQUEST`, and a dispatch held as a proposal. These take the same
edges, underway with `wait = True` and completed with `wait = False`, only
on the performer's own dispatch, inside the performer's request. A
`wait = False` completion, automatic or the performer's, records only the
dispatch in the TP history and commits nothing to the EHR (below). The
engine never completes a clinical task by itself: the work a task stands for is reported done by a performer or by a callback from the
remote performer, and a `wait = False` completion records a dispatch, never
the work (never-list item 3, section 10.4). FerroTASK's own design under
owner decision 9, within the patched text.

Availability (§6.2.3.2) holds when the preceding members of the owning group
are completed or cancelled, any wait state has been exited, and the subject
preconditions evaluate true. It holds "even if performer and/or resources have
not been allocated". A precondition that evaluates unknown (an absent input)
leaves the task planned and shows the precondition in the explanation; a
performer may override it, as TP allows (§4.6.4: "the performer is always
allowed to override the external and subject pre-conditions").

**Callbacks.** §6.9.5.1 sets the next state of a blocking dispatchable task
from the callback status. In the standard model it is "success → completed",
"fail → abandoned" and "timeout → abandoned". In the order-tracking model
the ISM state of the remote action maps onto the task ("postponed →
suspended", "scheduled → underway", "active → underway", "cancelled →
cancelled" and the rest). In the custom model the artefact names the
mapping. A handler
(`success_action`, `fail_action`, `custom_actions`,
`timeout.success_action`) "may override the default next state" through
`EVENT_ACTION.receiver_thread_next_state` (§6.9.3.1). The table above
lists the edges a callback causes, each one a Figure 13 edge from underway
or suspended. A callback status is input from the remote performer in the
sense of §4.6.3, so it may suspend, resume, complete or abandon a task. It
is no human action, so it never cancels one (never-list item 7, below). A
callback status that maps to cancelled, such as ISM `cancelled`, is
recorded with its status, the task stays where it is, and a worklist item
asks the principal performer to cancel it (an A2a proposal, section 10.1).
A handler that names cancelled, the §6.9.5.1 table's use "to e.g. convert
fail to cancelled", is refused at load (below). FerroTASK's own design.

**Callbacks with no edge.** The §6.9.5.1 table maps a status to a state,
and that state may have no Figure 13 edge from the task's current state.
FerroTASK decides each such case, FerroTASK's own design:

- **No edge from the current state**, for example ISM `completed` (mapped
  to completed) while the task is suspended, where Figure 13 has no
  suspended to completed edge. The callback is recorded in the history with
  its status and the state it maps to, and the task stays where it is. A
  worklist item asks the principal performer to decide (an A2a proposal,
  section 10.1). FerroTASK never chains two edges to reach the mapped
  state.
- **A status that maps to the current state**, for example ISM `active`
  (mapped to underway) while the task is underway: the callback is
  recorded with its status, the task stays where it is, and nothing is
  proposed. The §6.9.5.1 order-tracking table expects it ("May catch
  multiple callbacks via use of `underway` target state").
- **A task in a terminal state** (completed, cancelled or abandoned): the
  callback is recorded and changes nothing.
- **A task not yet dispatched** (planned or available): the callback is
  recorded as unexpected and changes nothing.
- **A repeated callback**, one whose correlation id (section 7.6) and
  status are those of the last callback applied for that dispatch, is
  recorded once and applied once. A different status under the same
  correlation id is a new callback, so each step of an order-tracking
  sequence such as scheduled, active, completed applies.
- **A callback whose expectation is disarmed** (section 7.5), such as one
  whose correlation id names an earlier dispatch of a task that a retry or
  redo (§7.2.4) dispatched again, or a dispatch on a branch a group
  decision left unchosen, is recorded and changes nothing.
- **A callback that matches no dispatch** is refused at the callback
  endpoint (section 11.1) and logged: one whose correlation id FerroTASK
  never issued, whose `task_id` is not the instance-level task id that
  correlation id belongs to, whose `request_id` differs from the external
  request's, or that comes from a system other than the one the dispatch
  went to.

**Next states are checked at load.** A `TASK_WAIT.next_state` (§6.9.4.3),
which moves a task from planned to "a state other than available", may name
only cancelled or abandoned, the states Figure 13 reaches from planned. A
`receiver_thread_next_state` on a blocking task may name only a state
Figure 13 reaches from underway or suspended, as the §6.9.5.1 table says
("Only target states reachable from underway can be used"). Any other value,
for example planned to underway, refuses the artefact at load with the
element's path. For a non-blocking task (§6.9.5.2) the next state of a
callback or timeout applies "_with respect to the Task Group enclosing the
current point of execution_, which may be the top-level Group of the Task
Plan", and may name only cancelled or abandoned. Neither a callback nor a
timer is a human action, so the never-list below leaves only abandoned,
"the whole Plan abandoned (`abandon`)" (Table A row 19). Two handlers
fire while the task may still be planned, so the same planned rule holds for
them. One is the action of a `TASK_WAIT` timeout, which fires only while
the task is planned: a performer's `override` or commencement exits the
task's `TASK_WAIT`, and that transaction disarms the wait and its timeout
(FerroTASK's own design). The other is the action of a `REMINDER` (§6.9.4.2),
which fires while the task is planned or available. Each may name only a
state Figure 13 reaches from every state the task can then be in, and the
never-list below narrows that further. A handler fired by time may name
only abandoned. A `REMINDER` fired by a human action may also name
cancelled, and a `REMINDER` fired by a `STATE_TRIGGER` may name no next
state. A third handler fires while a group is undecided: the
`success_action` of a `CHOICE_GROUP.timeout`, which time fires while the
first tasks of the group's branches are planned or available (section
7.4). It may name only abandoned, the one state the never-list leaves a
timer that Figure 13 reaches from both, and any other
`receiver_thread_next_state`, available among them, refuses the artefact
at load with the element's path.

**The never-list at the lifecycle.** Owner decision 9 forbids unattended
cancellations and completion by timeout, and TP §4.6.3 says task states are
"entirely reliant on the system receiving input from performers". FerroTASK
therefore refuses at load:

- a timeout handler that names completed; a timeout abandons the task by
  default, and its handler may name another state Figure 13 reaches from
  underway, but never completed (never-list item 3);
- a move to cancelled fired by anything other than a human action. A
  human action is a performer's own transition or a
  `MANUAL_NOTIFICATION` from a performer. Every other event is non-human
  input: a timer, a calendar or timeline event, a transition the engine
  makes, a state trigger, an `EVENT_VARIABLE`, a `SYSTEM_NOTIFICATION`
  and a callback. None of them may cancel a task, so a callback handler,
  or a handler or `TASK_WAIT.next_state` that such an event fires, may
  not name cancelled (never-list item 7). Section 7.8 applies the same
  definition to a resume. Two cancellations need no human action, and
  each meets only tasks no performer has commenced: the XOR cancellation
  a group decision makes of the branches it leaves unchosen (section
  7.4), and a resume's cancellation of the tasks it passes or departs
  that nobody commenced (section 7.8). Neither runs on patient data
  unattended: a decision that patient data fires and a resume that
  patient data can steer are proposals a performer confirms. A task
  whose scope is left by any other cause is closed, never cancelled
  (section 7.5, Table A);

- a move to abandoned fired by patient data (a `STATE_TRIGGER` or an
  `EVENT_VARIABLE` reading a CDR-populated variable). Abandoning a task
  abandons its task plan (§4.6.3) and so removes tasks on a patient value.
  A timer or timeout may still abandon;
- a `resume_action` that patient data can steer, taking effect
  unattended: one whose trigger, a condition its resume can traverse or
  a wait its resume can pass reads patient data loads as a proposal,
  whatever fires it, of any kind and onto any location, which takes
  effect only when a performer confirms it (section 7.8, section 10.1).

These checks are FerroTASK's own design, grounded in owner decision 9 and
§4.6.3.

**`wait = False`.** A dispatchable task with `wait = False` is a context
fork, and the stroke example of §6.5 uses one on a hand-off. The published
text completes it on dispatch while §4.6.3 makes task states depend on
performer input (upstream report 15). #113 patches the three passages to one
reading: §4.6.3 names it among the system's own moves, and §6.9.5 says "the Task transitions
to the `completed` state; this state records in the Task Plan execution
history that the work was dispatched, is no confirmation that the work was
performed, and causes nothing to be committed to the EHR". FerroTASK
accepts it on any dispatchable task and records the completion in the TP
history only. A performer's commit is made only inside that performer's own
request (section 9.4), and the automation policy still applies at commit
(section 10.3). A later callback or timeout is processed "_with respect
to the Task Group enclosing the current point of execution_, which may be
the top-level Group of the Task Plan" (§6.9.5.2): its expectation is an
arm of the task plan's scope (section 7.5), and a next state it names
abandons the task plan (Table A row 19).

### 7.4 Groups and aggregate state

- **Sequential groups** follow the §7.3.1 algorithm, and parallel groups the
  §7.3.2 table for their `concurrency_mode` (`xor_one_path`,
  `and_all_paths`, `or_first_completed`, `or_all_started`); the OR-join
  algorithm of §7.3.2 applies only to `or_first_completed`, as its table
  row says. The work plan's state is the AND over its top-level task plans
  (§7.3.3). Choice groups behave as `xor_one_path` (§7.3.2).
- **A group with no chosen or commenced branch.** Patched §7.3.2 computes
  a group with XOR logic by "Apply the algorithm to the chosen branch",
  and an `or_all_started` or `or_first_completed` group by applying it
  "to each commenced branch". A group with XOR logic has no chosen branch
  while it waits for its decision, none when it is never decided (a
  resume passes or departs it, section 7.8, or every task of it ends
  before a decision), and none when it is decided with no branch chosen
  (below). An `or_*` group has no commenced branch until a task of one is
  commenced. The input set is then empty, and `aggregate_state` and
  `or_join_state` return `Initial`, which patched §7.3 says "denotes the
  state before `planned`, in which the members of the Task Group are not
  yet materialised", while the members exist. FerroTASK gives such a
  group the state the §7.3.1 algorithm gives over all its members:
  planned or available while a member is open, since nobody has
  commenced one, and once every member is terminal `cancelled`, or
  `abandoned` where a member was abandoned, which has already abandoned
  the task plan (§7.3.1). The API and the history show that state, never
  `Initial`, and the parent's aggregation reads it as it reads any
  member, so a cancelled group lets control flow go on (§6.2.3.2).
  FerroTASK's own design (upstream report 25).
- **Branches on arrival.** When control flow reaches a parallel group,
  "once any wait state is satisfied, the first Task in _all of the
  outgoing branches_ is made `available`" (§6.3.2), and the patched
  §4.6.3 names that `enable` among the engine's moves ("the first Task in
  every branch of a parallel Task Group"). A choice group is a parallel
  group ("`_execution_type_` is constrained to `parallel`", §6.7.1), so
  the rule holds for its branches, with the exceptions the patched §7.1.3
  makes. In an `EVENT_GROUP` the first task of each branch carries the
  branch's `TASK_WAIT` (§7.1.3): each is reached and its wait and any
  timeout are armed (section 8.3). A `CONDITION_GROUP` is processed with
  "in-order processing, with the first matching path followed", and a
  `DECISION_GROUP` by evaluating its value and finding "the first branch
  whose `_value_constraint_` (a value range) contains the value, and
  follow it" (§7.1.3). No branch of either is enabled before the group is
  decided, and then only the chosen one, so the other branches are never
  reached and arm nothing. In an `xor_one_path` group and an
  `ADHOC_GROUP` the first task of every branch is available.
- **The group decision.** A parallel group with XOR logic, an
  `xor_one_path` group or a choice group, is decided once, by the first
  of the actions Table B gives its kind. The patched §4.6.3 names each
  one:
  - the first branch event of an `EVENT_GROUP`, which "is processed by
    waiting for one of the events on the branches to occur" (§7.1.3);
  - the evaluation of a `CONDITION_GROUP` or a `DECISION_GROUP` (§7.1.3);
  - in a choice group whose `override_type` is `allowed` or
    `allowed_with_reason`, the performer's choice of a branch in place of
    the event or the evaluation, since "If set to a value other than
    `prohibited`, user interaction is assumed, and runtime processing must
    enter a wait state" (PROC `CHOICE_GROUP.override_type`);
  - in a condition or decision group whose evaluation is unknown, the
    performer's choice of a branch, whatever `override_type` says: no
    evaluation result exists, so the choice overrides nothing (below;
    FerroTASK's own design, which the patched §4.6.3 names: "and for a
    Condition Group or Decision Group whose evaluation is unknown, it is
    the performer's choice of a branch");
  - in any group with XOR logic, a performer commencing any task of a
    branch, through `commenced` or `done`, an overridden task and a
    performer's dispatch included. The text has "one branch is chosen by a
    performer transitioning a Task from the `available` state" and "the
    choice of path(s) to follow in the parallel case is determined _by the
    performer, not the system_" (§6.3.2). Where the task is an automatic
    dispatch the engine holds (below), the performer commences it by
    choosing its branch through the API (section 11.1), with any
    justification recorded (§6.7.1: "a justification may be provided at
    execution-time for having overridden or made a particular adhoc
    choice");
  - a resume to a location on one of its branches, "or a resume to a
    location on a branch, when that comes first" (patched §4.6.3), on an
    undecided group and on a decided group the resume enters again
    (section 7.8).

A decision fired by patient data is a proposal (section 10.1): a
condition or decision group whose conditions read patient data, an
`EVENT_GROUP` branch event that is a `STATE_TRIGGER` or `EVENT_VARIABLE`
on patient data, or a resume onto one of its branches that patient data
can steer (section 7.8), posts the branch to the principal performer,
and the group is decided when a performer confirms one, a human action
(never-list item 7). The load check of section 7.8 classifies every such
resume as a proposal. A choice group whose `override_type` allows
override posts its evaluated branch, or the branch of its first event,
the same way, and the performer confirms it or chooses another, giving
the reason where the value is `allowed_with_reason`; a resume onto one
of its branches that no human action fires is posted the same way. Until
then the group is undecided and a further branch event posts its branch
beside the first. Every decision, and every commencement of a task on a
branch of an undecided group with XOR logic, writes the group's scope
row with its row version compared (section 8.2) in the transaction that
would commence the task. Of two concurrent decisions exactly one
commits, and the other is refused with a conflict before its task
commences; a losing event is recorded with no effect. A timeout that
unblocks a group before it is decided, its own `timeout` (a
`TIMER_WAIT`, "Timeout handler to use if `CHOICE_GROUP` blocks
unexpectedly", PROC `CHOICE_GROUP`) or the global timeout (section 7.5),
decides nothing: the text gives a timeout no branch, and the group's own
one is set "to force processing if none of the specified events occurs"
(§7.1.3). The group is a Plan Item the timeout unblocks, which the
patched §4.6.3 transitions "to the state that the `_success_action_` of
the timeout names in `EVENT_ACTION._receiver_thread_next_state_`, and
otherwise to the `abandoned` state". A group's state is derived from its
members (§7.3.1), so the first task not yet terminal of each branch
takes the timeout transition of section 7.3, which a timer may only take
to abandoned, by its state (section 7.5).
A `CHOICE_GROUP.timeout` handler naming any other state is refused at
load (section 7.3). That abandons the task plan (§7.3.1), whose end
leaves the group undecided (Table A rows 3 and 9). The text is silent on
what a group timeout decides, so deciding nothing, and moving the group
through its first tasks, are FerroTASK's own design. A branch's own
`TASK_WAIT` timeout decides nothing either: it is no branch event ("The
`TIMER_WAIT` generates a timer event if no other event is received",
§6.9.4.1). Its task is abandoned by its state (section 7.5), which abandons the task plan
(§7.3.1), and the task plan's end leaves the group (Table A).
- **An evaluation that matches no branch, or is unknown.** §6.7 makes the
  else branch optional: "A final 'else' branch may be defined using a
  `CONDITION_BRANCH` with an expression representing the `True` value",
  and of a `DECISION_GROUP`, "The branch sub-ranges should ideally be
  individually mutually exclusive, and collectively they should cover the
  entire value range of the expression", with a catch-all branch that
  "may be represented". An evaluation can therefore match no branch, and
  §7.1.3 gives that case no outcome. When every condition evaluates false,
  or the value lies in no `value_constraint`, the group is decided with no
  branch chosen: every branch is unchosen, so the XOR cancellation takes
  each of its tasks, none of them ever enabled, to cancelled through
  `not_needed` in the decision's transaction and disarms its arms; the
  group takes cancelled (above), and control flow goes on after it. The
  no-match is an evaluation result and decides as a match does: at once
  on workflow facts, and on patient data or where `override_type` allows
  override as a proposal whose item names no branch. The performer may
  confirm the no-match, which decides it. Choosing a branch instead
  overrides the result, so it is accepted only where `override_type` is
  `allowed`, or `allowed_with_reason` with the reason ("Override of the
  branch choice by user is prohibited", PROC `OVERRIDE_TYPE` as #112
  patches it). Under `prohibited` or an unset value the only choice action is
  to confirm, as for a proposed match, and until the performer confirms, the
  proposal stays pending, bounded by the group's own `timeout` and the
  global timeout (section 7.5). An evaluation is unknown when a condition evaluated
  before the first true one is unknown, or `DECISION_GROUP.value` is
  unknown, on an absent input (section 6.3). FerroTASK never defaults it
  to false or to a match (never-list item 6, section 10.4): the group
  holds undecided with nothing in it enabled, and a worklist item asks
  the principal performer to choose a branch, with no branch preselected
  and the unknown conditions shown. The performer's choice, through the
  API's choice of a branch (section 11.1), decides the group for that
  branch, a human action, with any justification recorded (§6.7.1).
  `override_type` governs only overriding an evaluation result, and an
  unknown evaluation leaves no result to override, so the choice is
  accepted whatever `override_type` says. The patched §4.6.3 names it as
  the moment the branch is chosen, so the XOR cancellation that follows
  is one of the engine's own moves (section 7.3). A later change of the
  data decides nothing by itself. The
  held group is a wait of the instance, bounded by its own `timeout` and
  the global timeout (section 7.5). §7.1.3 says only that the processing
  "proceeds instantaneously, i.e. there is no wait state involved", so
  both outcomes are FerroTASK's own design (upstream report 26).
- **What decides nothing.** A performer's `not_needed` on a task of an
  undecided group's branch says the task is not needed, so FerroTASK
  reads §6.3.2's "transitioning a Task from the `available` state" as
  taking the task up, through `commenced` or `done`, and a cancellation
  decides nothing. The branch then holds: the cancelled task's
  successors stay planned until the group is decided for that branch,
  since in an XOR group "Only one branch can be started" (§6.3.2), and
  one of them is commenced before then only through an override whose
  commencement decides. An `override` alone decides nothing; the
  commencement that follows it does. In a choice group whose
  `override_type` is `prohibited`, a performer's `override` of a task on
  a branch the group's processing has not chosen is refused as an
  override of the branch choice ("Override of the branch choice by user
  is prohibited", PROC `OVERRIDE_TYPE` as #112 patches it). An unset
  `override_type` names no "kind of user override that would be accepted
  at runtime" (PROC `CHOICE_GROUP`), and FerroTASK reads it as
  `prohibited`. A condition or decision group held after an unknown
  evaluation has no processing result to override, so neither refusal
  reaches it: an `override` of a task on any of its branches is
  accepted, and the commencement after it decides as the performer's
  choice (above). In an `ADHOC_GROUP` and an `xor_one_path` group the
  choice is the performer's by definition, so an override there needs no
  `override_type`. A resume that passes the group as an intermediate
  decides nothing either: it leaves the group with no branch chosen
  (section 7.8, Table B), and the group takes cancelled once its tasks
  are terminal (above).
- **The XOR cancellation.** At the decision, every unchosen branch leaves
  its scope (section 7.5) in the decision's own transaction: every task of
  it not yet terminal goes to cancelled through `not_needed`, and every
  arm in it is disarmed. §6.3.2 has "the first Task in all remaining
  branches is transitioned to `cancelled`, effectively cancelling the
  non-chosen branches", and FerroTASK takes "effectively cancelling the
  non-chosen branches" as the scope: cancelling only the first task would
  make the second task of a branch available by §6.2.3.2's control-flow
  rule. No proposal is needed. The unchosen branches' tasks were never
  commenced, since the first commencement of any task of a branch is
  itself the decision and a concurrent one is refused before it commences
  (Table B). On a group an alternate-path resume enters again, the resume
  decides only once no task it departs is open (section 7.8). Their
  cancellation is part of the decision, which is the branching "that only
  changes which advisory tasks are offered" of A1 (section 10.1), or a
  performer's own decision on patient data. The cancelled branches stay
  outside the group's aggregate ("Apply the algorithm to the chosen
  branch", §7.3.2). Once a branch is chosen the group is "equivalent to a
  sequential Group" (§6.3.2), so the group's scope ends at the decision,
  its own `timeout` with it, and the chosen branch runs on in the
  enclosing scope. A decision with no branch chosen cancels every branch,
  ends the group's scope the same way and leaves nothing to run on:
  control flow goes on after the group (above).
- **No automatic dispatch before the decision.** In an `xor_one_path`
  group or an `ADHOC_GROUP`, and in a choice group a performer's override
  reaches, a task that is an automatic dispatch (section 7.3) is only made
  available while the group is undecided. The engine dispatches it when
  the performer's choice decides the group for its branch, and never on
  another branch, so no branch runs before the choice §7.1.3 waits for
  ("It will thus block until input is supplied").

The decisions for each kind of group, action by action. Every cell
quotes the patched text that governs it or is FerroTASK's own design,
labelled; §16 tests each row.

**Table B: group decisions**

| Group | First branch event | Commencing any task of a branch | An override, then commencement | Cancelling a first task | Evaluation | A performer's choice where `override_type` allows override | A resume onto a branch | A resume that passes the group | The choice group's own `timeout` | Branch timeouts | The global timeout | Two branches race |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `EVENT_GROUP` | decides for its branch, "processed by waiting for one of the events on the branches to occur" (§7.1.3; patched §4.6.3); on patient data a proposal decided on the performer's confirmation (section 10.1); where `override_type` allows override, a proposal (column 7); an `override` of a branch's first task disarms its `TASK_WAIT`, which is the branch's event, so a later event on that branch is recorded and does nothing (sections 7.3 and 7.4) | decides for its branch (patched §4.6.3); before the first event a task is available only through an override (next column); on a group a resume stops at, column 9 | accepted only where `override_type` is `allowed`, or `allowed_with_reason` with the reason, and the commencement decides (patched §4.6.3, §6.7.1), on a group a resume stops at as column 9 gives; refused where it is `prohibited` or unset, as an override of the branch choice (PROC `OVERRIDE_TYPE`, #112; unset read as `prohibited`, own design) | decides nothing; the task's wait and timeout leave scope with its execution, and the branch holds until the group is decided for it (own design within §6.3.2) | none: the group has no condition | "runtime processing must enter a wait state" (PROC `CHOICE_GROUP.override_type`): the first event proposes its branch, and the performer's confirmation or choice of another branch, with the reason for `allowed_with_reason`, decides (patched §4.6.3, §6.7.1) | undecided: decides for its branch, "or a resume to a location on a branch, when that comes first" (patched §4.6.3), on a human action and on other workflow input such as a timer; a resume patient data can steer (its trigger a `STATE_TRIGGER` or `EVENT_VARIABLE` on a CDR-populated variable, or a condition it traverses or a wait it passes on the way reading one, section 7.8) is a proposal, and the group is decided only when a performer confirms it (section 10.1, never-list item 7; classified at load, section 7.8); where `override_type` allows override, a resume no human action fires is a proposal as in column 7; decided: the resume enters the group again as a new group scope and decides it by the same rules once nothing it departs is open (Table A row 15; own design within §7.2.4) | left, never decided by the traversal (section 7.8): traversed when an event on one of its branches is known to have been received, recorded in the history in a transaction committed before the resume's, as is its own `wait_spec`'s event if it has one ("the relevant conditions and/or events are known to be true, or to have already been received", §7.2.4); otherwise the resume stops at it, its branch waits and own `timeout` armed, until a branch event arrives, which lets the resume traverse it and decides nothing, or the stop ends by section 7.8 ("The stop ends with its node"): a release resume hold (section 11.1), which is no override, so `override_type` does not apply, a performer commencing any member, its wait disarmed, or the group terminal for any cause; once passed, each task nobody commenced is cancelled through `not_needed` in the resume's or the release's transaction, a commenced one is cancelled from underway on a human-fired resume and otherwise holds the resume, and every arm is disarmed, the group taking cancelled once its tasks are terminal (section 7.4); a branch event on patient data makes the resume a proposal and releases a stop only through the performer (section 7.8)(own design within §7.2.4) | undecided: decides nothing; the group is a Plan Item the timeout unblocks, which goes "to the state that the `_success_action_` of the timeout names in `EVENT_ACTION._receiver_thread_next_state_`, and otherwise to the `abandoned` state" (patched §4.6.3), and time may give only abandoned, a handler naming any other state refused at load (section 7.3): the first task not yet terminal of each branch is abandoned by its state (section 7.5), the task plan is abandoned (§7.3.1) and its end leaves the group undecided (Table A rows 3 and 9; the text is silent on a decision, so deciding nothing is own design); decided: the timeout left scope with the group at the decision (Table A row 4), nothing | decide nothing: a `TASK_WAIT` timeout is no branch event (§6.9.4.1); its task is abandoned by its state (section 7.5), which abandons the task plan (§7.3.1; Table A rows 3 and 9); after the decision a timeout on an unchosen branch reaches a disarmed arm and does nothing (section 7.5) | undecided: decides nothing, as the group's own `timeout`: "a global timeout will break the wait state" (§7.1.3), the first task not yet terminal of each branch abandoned by its state (section 7.5) (patched §4.6.3); decided: its scope has ended, nothing | the decision writes the group's scope row with its row version compared (section 8.2): one of two events, an event and a commencement, or two commencements commits; a losing event is recorded with no effect and a losing performer is refused before the task commences (own design) |
| `ADHOC_GROUP` | decides nothing: the group waits for user input (§7.1.3); an event that exits a first task's own wait makes that task available | decides for its branch, "for any Task Group with XOR logic is a performer commencing any Task of a branch through `_commenced_` or `_done_`" (patched §4.6.3); a held automatic dispatch is commenced by the performer's choice of its branch (section 11.1); on a group a resume stops at, column 9 | decides for its branch; the choice is the performer's by definition (§6.7.1 "ad hoc"), so no `override_type` applies; on a group a resume stops at, column 9 | decides nothing; the branch holds until the group is decided for it (own design within §6.3.2) | none: no criteria are defined (§6.7.1) | no effect: nothing is evaluated, and the choice is already the performer's (own design) | as `EVENT_GROUP`: undecided, decides for its branch (patched §4.6.3), a proposal when patient data can steer it (never-list item 7, section 7.8); decided, enters the group again (Table A row 15); `override_type` has no effect (column 7) | left, never decided by the traversal (section 7.8): it has no condition or event of its own (it "waits for user input", §7.1.3), so it is passed at once, as a task with no `wait_spec` (§7.2.4), unless its own `wait_spec`'s event is not known, which stops the resume as for `EVENT_GROUP`; its tasks are cancelled or hold the resume by commencement, and its arms are disarmed, as for `EVENT_GROUP`, a held automatic dispatch never sent; a resume is no performer's choice, so no branch is chosen (own design within §7.2.4) | as `EVENT_GROUP`: decides nothing; the timeout "can be used to defined actions if no user input supplied" (§7.1.3), and the first task not yet terminal of each branch is abandoned by its state (section 7.5) (patched §4.6.3), a held automatic dispatch never sent; decided: nothing | a first task's `TASK_WAIT` timeout, or a `REMINDER` fired by time, abandons it and decides nothing; the task plan is abandoned (§7.3.1; Table A rows 3 and 9) | undecided: its "implicit wait state" is broken (§7.1.3), the first task not yet terminal of each branch abandoned by its state (section 7.5), and a held automatic dispatch is never sent; decided: nothing | as `EVENT_GROUP`: serialised on the group's scope row, the loser refused before it commences |
| `xor_one_path` | decides nothing: the group has no branch events; an event that exits a first task's own wait makes that task available | decides for its branch, "as soon as one branch is chosen by a performer transitioning a Task from the `available` state" (§6.3.2), read as `commenced` or `done` (own design); on a group a resume stops at, column 9 | decides for its branch, as in an `ADHOC_GROUP` | decides nothing; the branch holds until the group is decided for it (own design within §6.3.2) | none | none: `override_type` is an attribute of `CHOICE_GROUP` only | as `ADHOC_GROUP` | as `ADHOC_GROUP` | none: `timeout` is an attribute of `CHOICE_GROUP` only (PROC `CHOICE_GROUP`) | as `ADHOC_GROUP` | the text gives it no wait state, so an undecided group's available first tasks stay; a reached first task behind an armed `TASK_WAIT`, and the first not-yet-terminal task of each branch of a group a resume stops at, is abandoned by its state (section 7.5) | as `ADHOC_GROUP` |
| `CONDITION_GROUP` | decides nothing: "there is no wait state involved" (§7.1.3) | before the decision no task of the group is available, so a commencement needs an override first (next column); after it, ordinary control flow on the chosen branch | on the evaluated branch while the decision is pending, decides it as the performer's confirmation; on another branch, decides only where `override_type` allows override, with the reason for `allowed_with_reason`, and is refused otherwise (PROC `OVERRIDE_TYPE`, #112); on a group held after an unknown evaluation, accepted whatever `override_type` says, since `override_type` governs only overriding an evaluation result and none exists, and the commencement decides for its branch as the performer's choice (own design, section 7.4); on a group a resume stops at, column 9 | decides nothing; on a pending decision the branch holds until the group is decided for it (own design within §6.3.2) | decides at once on workflow facts with `override_type` `prohibited` or unset, "in-order processing, with the first matching path followed" (§7.1.3), the other branches cancelled (patched §4.6.3); on patient data a proposal decided on the performer's confirmation (section 10.1, never-list item 7); no match, with no else branch ("A final 'else' branch may be defined", §6.7): decided with no branch chosen, every branch's tasks, never enabled, cancelled through `not_needed` in the decision's transaction, the group cancelled and control flow going on after it, at once on workflow facts with `override_type` `prohibited` or unset, and on patient data or where `override_type` allows override as a proposal naming no branch, decided on the performer's confirmation as a match is; the no-match is a result, so choosing a branch instead is an override, accepted only where `override_type` is `allowed`, or `allowed_with_reason` with the reason (column 7), and under `prohibited` or unset the only choice action is to confirm, the proposal pending until then, bounded by its own `timeout` and the global timeout (PROC `OVERRIDE_TYPE`, #112; own design, section 7.4); unknown, a condition before the first true one unknown on an absent input: never defaulted (never-list item 6), the group held undecided with nothing enabled and a worklist item asking a performer to choose a branch, none preselected, the choice through the API's choice of a branch (section 11.1) deciding whatever `override_type` says, since no result exists to override (named in patched §4.6.3), bounded by its own `timeout` and the global timeout (own design, sections 7.4 and 7.5) | a wait state (PROC `CHOICE_GROUP.override_type`): the evaluated branch is proposed, and the performer's confirmation or choice of another branch decides, its reason recorded (§6.7.1); a no-match is proposed as no branch, and the performer's confirmation or choice of a branch decides, with the reason for `allowed_with_reason`; after an unknown evaluation the group is held for a performer's choice as in the Evaluation column (own design, section 7.4) | on a pending decision (a patient-data proposal, an `override_type` wait or an unknown evaluation held for a performer's choice): decides for its branch in place of the evaluation (patched §4.6.3), a proposal when patient data can steer it (never-list item 7, section 7.8), and, where `override_type` allows override, when no human action fires it (column 7); a resume that passes the group before its evaluation: next column; decided: as `EVENT_GROUP` | left, never decided by the traversal (section 7.8): traversed when its evaluation is known, each condition it evaluates up to the first match true or false on the data committed before the resume's transaction ("the relevant conditions ... are known to be true", §7.2.4), as is its own `wait_spec`'s event if it has one, and the matched branch is never followed, a known no-match traversed the same way; otherwise, a condition evaluating unknown, the resume stops at it until the stop ends by section 7.8 ("The stop ends with its node"), a release resume hold (section 11.1) being no override, so `override_type` does not apply, the stop bounded by the global timeout (section 7.5); a condition that reads patient data makes the resume a proposal (section 7.8), evaluated in the confirmation's transaction; its tasks and arms as for `EVENT_GROUP` (own design within §7.2.4) | armed only while a decision is pending (a proposal, an `override_type` wait or an unknown evaluation held for a choice), since an evaluation on workflow facts that matches a branch or none decides at arrival and the timeout leaves scope with the group (Table A row 4): decides nothing, the first task not yet terminal of each branch abandoned by its state (section 7.5) (patched §4.6.3), and the task plan's end leaving the group undecided (as `EVENT_GROUP`, own design) | none before the decision: no branch is reached, so no branch wait is armed; after it, as for any task on the chosen branch | a pending decision, an unknown evaluation held for a choice included, decides nothing, as the group's own `timeout`: the first task not yet terminal of each branch abandoned by its state (section 7.5); decided: nothing | as `EVENT_GROUP` |
| `DECISION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP`, finding "the first branch whose `_value_constraint_` (a value range) contains the value" (§7.1.3) | as `CONDITION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP` | as `CONDITION_GROUP` |
| `or_first_completed` | no decision: "One or more branches may be commenced" (§6.3.2) | decides nothing; the other branches stay available; on a group a resume stops at, column 9 | decides nothing; on a group a resume stops at, column 9 | decides nothing; control flow goes on in its branch (§6.2.3.2, §4.6.4) | none | none: not a `CHOICE_GROUP` | no decision: every branch is on the execution path, so a resume there is a current-path or forward resume (section 7.8), which decides nothing; one that patient data can steer is a proposal and takes effect only when a performer confirms it (section 10.1, classified at load, section 7.8) | left (section 7.8): it has no condition or event of its own, so it is passed at once unless its own `wait_spec`'s event is not known, which stops the resume as for `EVENT_GROUP`; the tasks of every branch are cancelled or hold the resume by commencement, and its arms are disarmed, as for `EVENT_GROUP`; no branch completes it: its state is the OR-join over its commenced branches (§7.3.2), and with none commenced it takes cancelled once its tasks are terminal (section 7.4; own design within §7.2.4) | none: not a `CHOICE_GROUP` | abandons the task and its task plan (§7.3.1) in every case; the group's state: with the timed-out task's branch commenced, the OR-join over the commenced branches gives abandoned, since it treats "_any_ finishing branch (`abandoned` or `completed`) as finishing the group" (§7.3.2); with another branch commenced and the timed-out task's branch not, the OR-join reads only the commenced branches and ignores the abandoned task, so the group's state is theirs, closed by the task plan's end (Table A row 9); with no branch commenced, the §7.3.1 algorithm over all members gives abandoned (section 7.4, own design) | abandons its live waits (section 7.5); no group decision | the first branch to finish finishes the group, "treat _any_ finishing branch (`abandoned` or `completed`) as finishing the group" (§7.3.2): branch completions write the group's scope row with its row version compared, the first commits, and Table A row 5 closes the other branches; a later completion is recorded on its closed task (own design) |
| parallel (`and_all_paths`, `or_all_started`) | no decision: "All branches are followed" (`and_all_paths`), "One or more branches may be commence[d]" (`or_all_started`; §6.3.2) | decides nothing; in an `or_all_started` group the branch becomes one the group waits for ("complete when all branches commenced have completed", §6.3.2); on a group a resume stops at, column 9 | decides nothing, as the previous column; on a group a resume stops at, column 9 | decides nothing; control flow goes on in its branch (§6.2.3.2, §4.6.4) | none | none: not a `CHOICE_GROUP` | no decision, as `or_first_completed`, a proposal when patient data can steer it | as `or_first_completed`, its state the algorithm over every branch (`and_all_paths`) or over the commenced branches (`or_all_started`, §7.3.2), and an `or_all_started` group with none commenced cancelled once its tasks are terminal (section 7.4) | none: not a `CHOICE_GROUP` | abandons the task and its task plan (§7.3.1) | abandons its live waits (section 7.5) | nothing to decide; each transition serialises on its task row (section 8.2), and an `or_all_started` group's completion is evaluated at each branch completion (Table A row 6) |

The decision moments, the patient-data proposal, a resume onto a branch
as a proposal when patient data can steer it, a resume that passes a
group deciding nothing, the performer's choice under `override_type`,
the reading of "commencing", the hold on a branch whose task a performer
cancelled, a group timeout deciding nothing, the whole-branch scope, the
hold on automatic dispatch, the no-match decision, the hold on an unknown
evaluation and the state of a group with no chosen or commenced branch
are FerroTASK's own design within §6.3.2, §6.7, §6.7.1, §7.1.3, §7.2.4
and §7.3.2; the cancellation itself is one of the
engine's own moves the patched §4.6.3 names (section 7.3).

- **`TASK_GROUP.execution_rules`** (§6.3) is a list of `EXECUTION_RULE`,
  a class the published text leaves as "TODO: define detail" (§6.3.7.4)
  while §7.3.2 lets the rules affect a group's state (upstream report 17).
  #137 patches both: "No execution rule is defined by this specification,
  so `TASK_GROUP._execution_rules_` is always empty, and a Task Group that
  has an execution rule is not valid", and the list "does not affect the
  lifecycle state of a Task Group". A group with a non-empty
  `execution_rules` therefore refuses the artefact at load.
- **`CONDITION_GROUP`** is if, else-if, else, first match (§7.1.3); its
  branch conditions are EL. **`DECISION_GROUP`** is a case over
  `DECISION_GROUP.value` (the text's "DECISION_GROUP.test" in §7.1.3 is the
  attribute `value`, upstream report 2). Both are instantaneous in the
  text, which gives no outcome when no branch matches or the evaluation
  is unknown; FerroTASK's outcomes are above.
  Under the automation policy, a group whose conditions read patient data and
  whose branches remove tasks never selects unattended: removing tasks on a
  patient value is on the never-list (section 10.4), and no grant changes
  that. Its selection is always posted as a proposal the performer confirms
  (A2a, the group decision above), TP's "decision support" level, where "formal conditions are an
  attempt to provide support to users, but may be overridden" (§4.4.2.2).
  A group whose conditions read only workflow facts selects at once (A1),
  unless its `override_type` allows override (Table B).
- **`ADHOC_GROUP`** waits for a performer's choice and **`EVENT_GROUP`** for
  a branch event (above), each bounded by its own `timeout` or the global
  timeout (§7.1.3, section 7.5).
- **`override_type`** (`allowed`, `allowed_with_reason`, `prohibited`) is
  honoured for branch selection as Table B gives it: `allowed` and
  `allowed_with_reason` make the decision the performer's, and
  `prohibited` or an unset value refuse an override of the branch choice.
  The published `prohibited` conflicts with
  the advisory principle of §4.6.5 (upstream report 14); #112 patches it to
  "Override of the branch choice by user is prohibited. The performer may
  still cancel or abandon any Task on the chosen branch, so a Choice Group
  with this value has no Task on its branches that changes the care of the
  subject with no performer able to cancel or abandon it". FerroTASK keeps a
  performer's cancel and abandon, and refuses to load a `prohibited` group
  whose branches hold a care-changing task with no performer.

### 7.5 Waits, events, timers and callbacks

`TASK_WAIT`, `EVENT_WAIT`, `TIMER_WAIT`, `REMINDER` and `CALLBACK_WAIT` (§6.9)
become durable timers and event subscriptions in the store (section 8.3).
Events map as follows:

| TP event | Source in FerroTASK |
|---|---|
| `TIMER_EVENT`, `CALENDAR_EVENT`, `TIMELINE_MOMENT` | the durable timer table |
| `TASK_TRANSITION` | the engine's own transition records |
| `MANUAL_NOTIFICATION` | the API, from a performer |
| `SYSTEM_NOTIFICATION`, `CALLBACK_NOTIFICATION` | the callback endpoint, authenticated per system |
| `STATE_TRIGGER`, `EVENT_VARIABLE` and `CONTINUOUS_EVENT_VARIABLE` changes | CDR change detection (section 9.3) re-evaluating the bound expression |

**Scopes and arms.** Every wait, timer, timeout, event subscription,
callback expectation, pending proposal and claimable work item of an
instance is an *arm*, and each arm belongs to exactly one live execution
scope:

- **a task execution**, from the moment control flow reaches the task, or
  a `retry` or `redo` starts it again, until the task is terminal, a
  resume replaces the execution (section 7.8), or a scope enclosing it is
  left;
- **a branch** of a parallel group, from the group's arrival until the
  branch ends, a group decision leaves it unchosen, or the group's
  completion leaves it (Table A rows 5 and 6);
- **a group**, from its arrival until it ends, or, for a group with XOR
  logic, until its decision (section 7.4). An alternate-path resume that
  enters a decided group again opens a new group scope (section 7.8);
- **a task plan**, from activation, or for the linked task plan of a
  hand-off from the claim of its work item, until it ends (§8.1.3);
- **the work plan**, from activation until it ends.

Each kind of arm belongs to the scope this table gives:

| Arm | Its scope |
|---|---|
| a task's `TASK_WAIT` and the wait's timeout | the task's execution |
| a group's own `TASK_WAIT` and a choice group's own `timeout` | the group |
| a task's `REMINDER`s and other `TIMER_WAIT`s | the task's execution |
| the callback expectation and the callback timeout of a `wait = True` dispatch | the task's execution |
| the callback expectation and the callback timeout of a `wait = False` dispatch | the task plan holding the task: patched §6.9.5.2 processes their next state "_with respect to the Task Group enclosing the current point of execution_, which may be the top-level Group of the Task Plan", so the arm stays armed while the task plan has a current point of execution, whichever group encloses it, and its effect falls on that group when it fires (Table A row 19) |
| the work item a `wait = True` `HAND_OFF` posts, and the linked task plan, a scope inside the execution once a performer claims the item | the hand-off's execution |
| the work item a `wait = False` `HAND_OFF` posts, and its linked task plan | the work plan: the dispatch completes the hand-off and passes the work on as a context fork (§6.5, §6.9.5) |
| the worklist item of an available task, which a performer claims | the task's execution |
| an event subscription (a `STATE_TRIGGER`, an `EVENT_VARIABLE`) | the scope of the wait, precondition or condition that reads it |
| a pending proposal: an `enable`, a dispatch, a branch, a callback status mapped to cancelled, a resume's worklist item | the scope of the move it proposes: the task's execution, or the group for a branch |
| a held `EVENT_ACTION.system_call`, on which "the instance waits", and the confirmation proposal of a human-fired call to a deny-listed operation (section 7.6) | the innermost scope holding the event action that is live when its event fires: the execution or group whose wait or callback carries it, or the scope enclosing that task when the firing transition makes the task terminal |
| the global timeout | the work plan |

Leaving a scope leaves every scope inside it, recursively, and disarms
every arm in all of them, in the same transaction, whatever the cause
(Table A). An event, a timer or a callback that reaches a disarmed arm is
recorded in the history and does nothing. A disarmed proposal, work item
or held call is withdrawn from the worklist, and a held call is never
made. No arm outlives its scope and no scope outlives the scope that
encloses it: that is the one invariant every rule of sections 7.3 to 7.8
relies on, section 8.3 holds it in the store and section 16 tests it.

**A closed task.** A task whose execution is left while the task is not
terminal, and that no resume reaches again (section 7.8), is *closed*. The text gives such a task no transition: §8.1.3
ends a task plan "either due to finishing, or due to abandonment at an
intermediate Task", §7.3.1 has an abandoned task "cause the current run
of the enclosing Task Plan to be `abandoned`", the patched §6.3.2 has "no
more Tasks from other branches are available to perform", and the patched
§4.6.3 gives the engine no move for the tasks such an exit leaves open. A
closed task therefore keeps its lifecycle state, and its history records
the exit that closed it. The engine takes no move on it, makes no
dispatch for it and arms nothing in it. A performer's dispatch,
`override` or `commenced` on it is refused with the reason, so no order
is posted and no callback awaited in a scope that has ended. The
worklist withdraws its item, and for a task a performer is working on
(underway or suspended, or claimed while available) it raises a notice to
that performer naming the exit. For a dispatched task the notice says the
order is still out with the receiving system, which FerroTASK never
cancels itself (never-list item 8, section 10.4). The performer may still
record the task's outcome through a Figure 13 edge to a terminal state
that is no dispatch (`done`, `finished`, `not_needed`, `cant_do`,
`cant_complete`), or through `resume` then `finished` from suspended. The
move changes no control flow and arms nothing. In a task plan that is
still live, which holds closed tasks only after an `or_first_completed`
or `or_all_started` group completes, an abandonment still abandons the
task plan (§7.3.1); in a task plan that has ended it is recorded only. The
engine never cancels or completes a closed task (never-list items 3 and
7). The scopes, the arm table, the closed task and the invariant are
FerroTASK's own design; the text gives waits and timers but says nothing
on when they end.

What every cause that ends a scope does to each thing a scope can hold.
Every cell quotes the patched text that governs it or is labelled
FerroTASK's own design; "left" and "closed" are the two rules above, and
§16 tests each row.

**Table A: scope exits**

| # | Exit | Inner scopes | planned | available | underway | suspended | Arms | Claimable work items | In-flight external dispatch |
|---|---|---|---|---|---|---|---|---|---|
| 1 | a task completes: `done`, `finished`, a `wait = False` completion, a callback | its execution is left, with a `wait = True` hand-off's linked task plan if one still runs (row 16) | not affected; control flow goes on (§6.2.3.2) | not affected | not affected | not affected | its execution's: `REMINDER`s, `TIMER_WAIT`s, the callback expectation and timeout, its proposals and held calls; a `wait = False` callback stays armed in the task plan's scope (§6.9.5.2, row 19) | its own item withdrawn, and a `wait = True` hand-off's unclaimed item | a callback completes it; a performer's `finished` before the callback disarms the expectation, and a later callback "is recorded and changes nothing" (section 7.3, a task in a terminal state) |
| 2 | a task is cancelled: a performer's `not_needed`, a human-fired `TASK_WAIT.next_state`, a human-fired `REMINDER` whose handler names cancelled (§6.9.4.2), the XOR cancellation (row 4), a resume on any trigger on a task nobody commenced, a task of a group it passes included, and a human-fired resume on an underway one (rows 13 to 15) | as row 1 | not affected; a cancelled predecessor lets control flow go on (§6.2.3.2), except in an undecided group with XOR logic, where the branch holds (Table B) | not affected | not affected | not affected | as row 1 | as row 1 | an underway task's expectation is disarmed, with a notice that the order is still out; FerroTASK sends no cancel (never-list item 8) |
| 3 | a task is abandoned: a performer's `cant_do` or `cant_complete`, a `TASK_WAIT.next_state` of abandoned (§6.9.4.3), a timeout, a `REMINDER` or other `TIMER_WAIT` handler naming abandoned, fired by time or by a human action (§6.9.3.2, §6.9.4.2), a group's own timeout, the global timeout, a withheld dispatch, a callback | as row 1, then "the effect is to cause the current run of the enclosing Task Plan to be `abandoned`" (§7.3.1): row 9 | row 9 | row 9 | row 9 | row 9 | as row 1, then row 9 | as row 1, then row 9 | a timeout's abandonment leaves the order out, with a notice; then row 9 |
| 4 | a group with XOR logic is decided (Table B) | every unchosen branch is left, and the group's own scope, since it is "equivalent to a sequential Group, once a branch is chosen" (§6.3.2); the chosen branch runs on in the enclosing scope; a condition or decision group decided with no branch chosen, its evaluation matching none, leaves every branch as unchosen and its own scope, and control flow goes on after the group (FerroTASK's own design, section 7.4) | cancelled through `not_needed`, the XOR cancellation: "every Task of each remaining branch not yet in a terminal state is transitioned to `cancelled`" (patched §4.6.3) | cancelled the same way; no performer commenced it, since a commencement is itself the decision (Table B) | none on an unchosen branch: the first commencement of any task decides and a concurrent one is refused before it commences (Table B); a re-entering resume decides only once nothing it departs is open (row 15) | none, as underway | every arm of the unchosen branches and the group's own: their `TASK_WAIT`s and timeouts, the `CHOICE_GROUP.timeout`, their subscriptions, and the proposals of other branches, withdrawn | the unchosen branches' items withdrawn, a held automatic dispatch's included | none on an unchosen branch: no automatic dispatch before the decision (section 7.4), and a performer's dispatch is a commencement |
| 5 | an `or_first_completed` group completes: its first branch completes | the group's scope and every other branch are left: "as soon as one branch in the Group completes, the Group is considered `completed`, and no more Tasks from other branches are available to perform" (patched §6.3.2) | closed, never enabled | closed, no longer offered ("no more Tasks ... are available to perform") | closed, with a notice; never cancelled (never-list item 7) | closed, with a notice | every arm of the other branches | withdrawn | the expectation is disarmed, with a notice that the order is still out; a later callback is recorded and changes nothing |
| 6 | an `or_all_started` group completes: every commenced branch has completed, "equivalent to an AND consisting of all commenced branches" (§6.3.2) | the group's scope and every branch no performer or automatic dispatch commenced are left | closed, never enabled (own design: the text is silent on the branches not commenced) | closed: the first tasks of branches never commenced | none: a branch holding one is commenced, so the group is not complete | none, as underway | every arm of the branches not commenced | withdrawn | none: a dispatch commences its branch |
| 7 | a sequential or `and_all_paths` group, or a branch, ends | its scopes are left | none open: "a Task Group at runtime is in a terminal state only if all recursively contained Tasks and/or other Task Groups are in terminal states" (§7.3.1) | none open (§7.3.1) | none open (§7.3.1) | none open (§7.3.1) | what is still armed in it; a `wait = False` callback of a task in it stays armed in the task plan's scope (row 19) | none left | none: a `wait = False` callback stays armed in the task plan's scope |
| 8 | a task plan completes: its path completes "due to finishing" (§8.1.3) | its scope and every scope inside it are left | none open, except tasks rows 5 and 6 closed (§7.3.1) | as planned | as planned | as planned | what is still armed in it, a `wait = False` callback included; a `wait = True` hand-off waiting on it receives `success` (section 7.6) | none left | a `wait = False` callback reaches a disarmed arm and is recorded |
| 9 | a task plan is abandoned: "abandonment at an intermediate Task" (§8.1.3), through row 3 | its scope and every scope inside it are left, the linked task plans of its `wait = True` hand-offs included | closed, never enabled | closed; a claimant gets a notice | closed, with a notice; never cancelled or completed (never-list items 3 and 7) | closed, with a notice | every arm in it; held calls and confirmation proposals withdrawn and never made; a `wait = True` hand-off waiting on it receives `fail` (section 7.6) | withdrawn, hand-off items included | the expectation is disarmed, with a notice that the order is still out; a later callback is recorded and changes nothing |
| 10 | terminate, through the API (section 11.1) | the work plan and every scope inside it are left, the instance ending abandoned with the caller recorded (own design: the text names no terminate) | as row 9 | as row 9 | as row 9 | as row 9 | as row 9, the global timeout included | as row 9 | as row 9 |
| 11 | a version move: "the current version if already in use will be abandoned in favour of a newer version" (§8.1.4) | as row 10, the history naming the new instance (section 25.10) | as row 9 | as row 9 | as row 9 | as row 9 | as row 10 | as row 9 | as row 9 |
| 12 | the work plan ends: "A Work Plan terminates when all member Task Plans have terminated" (§8.1.3) | the work plan's scope, every task plan already left | none live: every task plan has ended | none live | none live | none live | the global timeout, and a `wait = False` hand-off fork still armed; every `wait = False` callback left with its task plan (rows 8 and 9) | none left | as row 8 |
| 13 | a current-path resume, its re-run replacing executions (section 7.8); one that patient data can steer is a proposal and moves nothing until a performer confirms it (section 7.8) | every execution on the path after the resume location that the first run reached is left: in the resume's transaction a finished one is replaced and one nobody commenced is cancelled, and a commenced one is left when a performer ends it; the re-run reaches each again | a reached one cancelled through `not_needed` in the resume's transaction, on any trigger, its arms disarmed: the resume "transitions to `cancelled` each Task that it leaves on the path it departs ... and that has not been commenced" (patched §4.6.3; FerroTASK's own correction, section 7.8); the re-run takes `retry` on it when control flow reaches it again; one never reached is untouched and takes `enable` when control flow reaches it | cancelled the same way, on any trigger, a claimant getting a notice; the re-run takes `retry` on it | cancelled through `not_needed` in the same transaction on a human-fired resume ("also cancels each Task it leaves or passes in the `underway` state", patched §4.6.3); on any other trigger it holds the resume ("holds, offering each Task ... to its performer"), with a worklist item, until it is terminal, ended by the performer through `not_needed`, `finished` or `cant_complete`, the last abandoning the task plan (§7.3.1), or by the callback it awaits; an `override` on it is refused, since Figure 13 has no `override` edge from underway | holds the resume on any trigger: Figure 13 has no suspended to cancelled edge; the performer resumes it and cancels or finishes it, or abandons it | the replaced and cancelled executions' arms disarmed at once, on any trigger; a held execution's arms stay until it ends | the replaced and cancelled executions' items withdrawn; a held task keeps its item beside the resume's | a held dispatch stays tracked until its task is cancelled, with a notice that the order is still out, or its callback ends it, which also lets the resume go on |
| 14 | a forward resume: the resume location is ahead of the current point (§7.2.4); one that patient data can steer, through its trigger, a condition it traverses or a wait it passes, is a proposal, as row 13 | the executions it departs, as row 13; each intermediate's execution is left when the intermediate is cancelled, and a group it passes is left whole, never decided (Table B); the resume runs on once no commenced task it departs or passes is open | a departed one as row 13; an intermediate nobody commenced cancelled through `not_needed` in the resume's transaction, on any trigger, its arms disarmed: one with no `wait_spec` ("may be automatically cancelled", §7.2.4), and one the resume traverses, a task with a `wait_spec` whose events "are known to have already been received", recorded in the history before the resume's transaction, the traversal's `not_needed` taking the place of any `TASK_WAIT.next_state`, and every task of a group the resume passes, left undecided (§7.2.4; Table B), all cancelled as "the above algorithm of cancellation with condition and event checks" (own design within §7.2.4); a task or group whose events or conditions are not known stops the resume there, planned with its wait armed, until its event arrives, after which the resume traverses and cancels it, or the stop ends by section 7.8 ("The stop ends with its node"), the node released (release resume hold, "manually overridden", §7.2.4, recorded, or a performer commencing a member) or terminal for any cause, the resume passing it in that transaction; an event on patient data releases a stop only through the performer, and an `override` releases nothing and disarms the task's own wait (own design); the resume location takes `enable` when §6.2.3.2's availability holds | a departed or intermediate one cancelled as planned, on any trigger, a claimant getting a notice | as row 13, for a departed and an intermediate one | as row 13 | as row 13; a group the resume passes has every arm disarmed; a stopped intermediate keeps its wait armed until an `override` disarms it, and its timeout or the global timeout bounds the stop (section 7.5) | as row 13; a stopped intermediate's worklist item asks the principal performer to release the resume hold on it, or to cancel or abandon a stopped task | as row 13 |
| 15 | an alternate-path resume: the resume location is on another branch (§7.2.4) | the executions on the current path after the most recent common location, as row 13: in the resume's transaction, on any trigger, each one nobody commenced is cancelled, and a commenced one is cancelled on a human-fired resume when underway and otherwise holds the resume with a worklist item; a decided group on the way is entered again as a new group scope, which the resume decides for its branch once nothing it departs is open (patched §4.6.3, Table B); a resume patient data can steer is a proposal on an undecided and on a decided group, and decides nothing until a performer confirms it, the confirmation a human action (never-list item 7, section 7.8) | a departed one cancelled in the resume's transaction as row 13, and one of the departed branch the first run never reached cancelled by the new decision's XOR cancellation; on the resume's branch, an intermediate cancelled by an earlier decision stays cancelled with no `wait_spec`, and with one is traversed if its events have been received, otherwise a performer's release of the resume hold is recorded and it stays cancelled (own design within §7.2.4); an intermediate still planned, on an undecided group's branch, as row 14; the resume location takes `retry` from cancelled (patched §4.6.3), and each later cancelled task of its branch `retry` when control flow reaches it (own design within §7.2.4); on an undecided group the resume decides the group, the XOR cancellation applies to the other branches, and the resume location takes `enable` | as row 14 | as row 13 | as row 13 | as row 14 | as row 13 | as row 13 |
| 16 | a hand-off is cancelled or replaced: a performer's `not_needed`, a human-fired resume, a re-run, an enclosing exit | a `wait = True` hand-off's linked task plan, once claimed, is left as in row 9, with the cause recorded and no termination status, since no hand-off waits for one (own design); a `wait = False` hand-off is completed on dispatch and cannot be cancelled, and a re-run's redo posts a new item while the first run's linked task plan, in the work plan's scope, runs on | the linked task plan's, as row 9 | as row 9 | as row 9 | as row 9 | the hand-off's callback expectation and timeout, and every arm of the linked task plan | the unclaimed work item withdrawn; a claim on it is refused | none: the dispatch is the work item, and FerroTASK produces the hand-off's callback itself, producing none once the hand-off's execution is left (section 7.6) |
| 17 | the global timeout fires (section 7.5) | none by itself: each task it abandons leaves its execution (row 3), and its task plan is abandoned (row 9) | `cant_do` on each planned task it unblocks, by the rule of section 7.5 (a timeout moves a task by its state), which names where such a task sits: "a Plan Item that a timeout unblocks is transitioned to ... the `abandoned` state, which is the state the Work Plan global timeout always gives" (patched §4.6.3); otherwise by row 9 if its task plan is abandoned, else untouched | `cant_complete` on each available task it unblocks, by the same rule (section 7.5), a task a performer's `override` made available included; otherwise untouched, a task that waits only for a performer (below) | `cant_complete` when it awaits a callback: "the Work Plan global timeout will be triggered to unblock the Task and transition it to the `abandoned` state" (§6.9.5.1); untouched when it awaits none | as underway | its own timer fires once; held calls and confirmation proposals are withdrawn and never made, so they stay bounded (patched §6.9.5; own design); the rest by rows 3 and 9 | by rows 3 and 9 | an abandoned dispatch's order is still out: a notice says so; a later callback is recorded and changes nothing |
| 18 | a wait that would begin, or a dispatch, after the due instant (below) | none by itself: rows 3 and 9 | a task reached then whose `TASK_WAIT` would begin takes `cant_do` as it is reached; a group whose decision would wait decides nothing, its first tasks abandoned as by row 17; a resume stop that would begin then is unblocked as it begins, its tasks abandoned by their state as by row 17 (own design) | a `wait = True` dispatch is withheld: `cant_complete` before anything is sent, a performer's request refused with the reason; a `wait = False` dispatch is sent (own design) | none newly: row 17 already abandoned those awaiting a callback | none newly | none is armed: the wait never begins | by rows 3 and 9 | none: nothing is sent |
| 19 | the callback or timeout of a `wait = False` dispatch names a next state (§6.9.5.2) | patched §6.9.5.2: "the next state processing, _if explicit next states are set_, is _with respect to the Task Group enclosing the current point of execution_, which may be the top-level Group of the Task Plan", and with `abandon` "the whole Plan abandoned": the task plan holding that point is abandoned, its history naming the callback or timeout as the cause, and its scope and every scope inside it are left as in row 9 (own design within §6.9.5.2: the text names no task that takes the abandonment); a `cancel` never loads, since neither a callback nor a timer is a human action (section 7.3, never-list item 7); with no next state set, "The default next-state processing is 'no change'" (§6.9.5.2): the callback is recorded and nothing moves | closed, never enabled, as row 9 | closed, as row 9; a claimant gets a notice | closed, with a notice; never cancelled or completed (never-list items 3 and 7) | closed, with a notice | the callback arm fires once and is spent; every other arm of the task plan as row 9, a `wait = True` hand-off waiting on it receiving `fail` (section 7.6) | as row 9 | as row 9; the source task stays completed, its dispatch recorded (patched §6.9.5), and FerroTASK sends no cancel to the remote task (never-list item 8) |

Clock times (`fixed_time`, `CALENDAR_EVENT`, `TIMELINE_MOMENT`) are read in
the deployment's time zone with the rules of section 25.3. A `CUSTOMARY_TIME`
term ("morning", "evening") has to be "resolved to computable intervals by
some means (e.g. a locale service API call), left up to the TP execution
system" (§6.9.2.1). FerroTASK resolves it through a deployment table that
maps each coded term to a local time interval. The table must map every
term an artefact uses, and an unmapped term refuses the artefact at
deployment. The event fires "at the earliest time of the interval" as
§6.9.2.1 says.
The table is FerroTASK's own design.

The global work plan timeout is "TBD" in the published text (§6.9.5). #60
patches it: "The Work Plan global timeout is a duration set when a Work Plan
definition is deployed for execution. It is mandatory and has no default
value, so that every wait state and every blocked Task of an execution is
bounded; a Work Plan definition deployed without a global timeout is not
executed." FerroTASK takes it from the deployment record of the artefact,
so a blocked task always has a bound. The duration runs from the
instance's activation, and its due instant is computed once at activation
and stored as a durable timer (section 8.3), an arm of the plan's scope.
When it fires, the engine abandons what it unblocks, as the patched
§4.6.3 says ("a Plan Item that a timeout unblocks is transitioned to ...
the `abandoned` state, which is the state the Work Plan global timeout
always gives") and §6.9.5.1 says of a blocked task ("the Work Plan global
timeout will be triggered to unblock the Task and transition it to the
`abandoned` state"). What it unblocks is every live wait of the instance:

- a planned task that control flow has reached and whose `TASK_WAIT`, or
  the `TASK_WAIT` of a group it opens, is armed and not exited, through
  `cant_do`;
- a blocking dispatchable task with an armed callback expectation, in
  underway or suspended, through `cant_complete`; the order is still out
  with the receiving system, so the worklist tells the principal
  performer, and FerroTASK sends no cancel (never-list item 8);
- an undecided group, which waits for its decision: an `EVENT_GROUP` for
  its events, an `ADHOC_GROUP` in its "implicit wait state", and a choice
  group whose decision waits for a performer to confirm a proposal, to
  choose under its `override_type`, or to choose a branch of a condition
  or decision group held after an unknown evaluation (section 7.4). The
  timeout decides
  nothing (section 7.4), and the first task not yet terminal of each
  branch is abandoned by its state (below). That breaks the group's wait state as §7.1.3 says ("a
  global timeout will break the wait state");
- a task or group a resume stops at (section 7.8), whose stop lasts
  until its event, a release or its node terminal, by section 7.8 ("The
  stop ends with its node"): a stopped task, and the first task not yet
  terminal of each branch of a stopped group of any kind, are abandoned
  by their state (below). No stop outlives the global timeout: the
  abandonment of a stopped task makes the node terminal, and on a group,
  which need not become terminal by it, the abandonment ends the task
  plan (§7.3.1) and the resume with it (Table A row 9). What a release leaves is a commenced task holding the
  resume, which waits for its performer as any task worked on does;
- a held `EVENT_ACTION.system_call` and a pending confirmation of a
  human-fired deny-listed call (section 7.6), each withdrawn with the call
  never made. They move no task.

Nothing else moves: an available task that waits only for a performer,
until that performer makes a dispatch whose wait would begin after the
due instant, which the next paragraph withholds; the first tasks of an
undecided `xor_one_path` group (the text gives that group no wait
state); and a task a performer works on that awaits no callback. A
disarmed arm is no wait. The plan's outcome follows by aggregation: an
abandoned task abandons its task plan (§7.3.1), which terminates with a
failure status (§4.6.3), and the task plan's end leaves every scope in it
(Table A row 9).

**A timeout moves a task by its state.** Every timeout that abandons a
task, a task's own `TASK_WAIT` timeout, a group's own `TASK_WAIT`
timeout on the first task not yet terminal of each of its branches, a
choice group's own `timeout` and the global timeout, moves the task by its current state through
Figure 13's abandon edges: `cant_do` from planned and `cant_complete`
from available. The rule holds wherever the task sits: a task reached
behind its wait, a task a resume stops at, the first task not yet
terminal of each branch of an undecided or stopped group of any kind,
and a task a performer's `override` made available, which Figure 13
gives no `cant_do`; a task's own `TASK_WAIT` timeout meets only a planned
task, since an `override` or a commencement disarms it (section 7.3). An
underway or suspended task moves only where its
own rule says so, on a callback it awaits (above) or a timeout armed on
it (section 7.3). The patched §4.6.3 names the target ("otherwise to the
`abandoned` state"); the edge chosen by state is FerroTASK's own design.

**After the due instant.** A wait that begins at or after the due instant
is unblocked as it begins, so every wait of the instance stays bounded as
§6.9.5 requires: a `TASK_WAIT` reached then takes `cant_do`, and a group
whose decision would wait, an `EVENT_GROUP`, an `ADHOC_GROUP`, a
proposed choice or an unknown evaluation, decides nothing and has its first tasks abandoned as the
global timeout would (section 7.4). A resume stop that would begin then
(section 7.8) is unblocked as it begins, its tasks abandoned by their
state as the global timeout would. A dispatch whose wait
would begin at or after the due instant is never sent, so no order is
left in flight with nothing tracking it. The engine does not make an
automatic dispatch, and a performer's dispatch is answered with the
refusal and its reason; in both cases the task goes from available to
abandoned through `cant_complete` in that transaction, before anything is
sent. A `wait = False` dispatch begins no wait and is sent. The activation
instant, the reading of an undecided group and of a stop as a wait, and
the rules after the due instant are FerroTASK's own design.

### 7.6 Dispatch: hand-offs, external and system requests

§7.2.1, §7.2.2 and §7.2.3 are each "TBD" in the published text. #61 patches
the three sections, and FerroTASK implements the patched text:

- **`HAND_OFF`**: "A Hand-off is dispatched by posting a work item for the
  linked Task Plan to the performer or role that Task Plan's
  `_principal_performer_` names; the performer who claims the item executes
  the linked Task Plan."
- **`EXTERNAL_REQUEST`**: "An External Request is dispatched by posting the
  request, with its `_request_id_` and `_other_details_`, to the service
  endpoint configured for the `_organisation_` it names. If the Task waits,
  its `_callback_` is triggered only by a `CALLBACK_NOTIFICATION` whose
  `_request_id_` is the request's `_request_id_`."
- **`SYSTEM_REQUEST`**: "A System Request is dispatched by invoking
  `SYSTEM_CALL._call_name_` on the system configured for
  `SYSTEM_CALL._system_id_`, with the arguments that `_bound_parameters_`
  fixes and that `_parameter_map_` reads from the Work Plan context
  variables." Which systems a deployment configures is FerroTASK's own design.
  Two systems are built in. `cdr.aql` runs a `QUERY_CALL` as a stored AQL
  query on the CDR (ITS-REST `POST /query/{qualified_query_name}`). A
  `QUERY_CALL` supplies a `query_id`, the qualified stored query name, or
  "instead" a `query_text` (PROC `QUERY_CALL`), and one with neither or
  both is refused at load. A `query_text` is parsed and checked with
  `openehr-query` at load, registered on the CDR as a stored query when the
  artefact is deployed (#314), and run only as that stored query, never as
  ad hoc text. `gdl2.evaluate` evaluates a
  deployed GDL2 guideline for the plan's subject and binds its outputs to the
  plan's context variables (section 6). Any other system is an entry of the
  `systems` runtime setting (section 25.11). The published
  `SYSTEM_CALL.definition` has the placeholder type `@@` (upstream report
  5); #103 removes it and says "The formal signature of the call is the one
  the system identified by `_system_id_` publishes for `_call_name_`", so
  the call's signature is the configured operation's. In `systems` an
  operation lists its parameters by name, each typed by the class name of
  an `EL_TYPE_DEF` descendant (`TYPE_DEF_STRING`, `TYPE_DEF_INTEGER` and
  the rest of LANG's set, the one type-definition class of #226), and
  every parameter is required unless the operation marks it optional. At
  load each name in `parameter_map` and `bound_parameters` must be a
  parameter of the operation, supplied once, a bound parameter's type must
  be the operation's, and every required parameter must be supplied, since
  "all required parameters are passed" (§5.3.1); a `QUERY_CALL` also takes
  a parameter from a context value of its name (§5.3.2). A call that
  disagrees is refused with the element's path. A configured system takes
  no built-in name, and the built-ins check a call against the stored
  query or guideline they run. FerroTASK's own design (#119).
- **`EVENT_ACTION.system_call`** runs a `SYSTEM_CALL` the same way when its
  event fires: a timer, a callback, a notification or a state trigger
  (TP §6.9).

**Automatic and manual dispatch.** The patched §6.9.5 says "the Task
dispatch operation is performed either automatically, or in the case of an
External Request, manually". FerroTASK follows it:

- **An `EXTERNAL_REQUEST` is always manual.** When the task becomes
  available, it is a worklist item for the task's performer, who carries
  it out under their own identity. The performer's dispatch is a worklist
  API call. Inside that request FerroTASK posts the request, with its
  `request_id` and `other_details`, to the endpoint configured for its
  `organisation` (patched §7.2.2), with the performer's exchanged token
  where the endpoint accepts it (section 9.5). The `systems` setting
  configures that endpoint for the `PARTY_PROXY.external_ref` of the
  organisation, matched on its namespace and id. An external request names
  no operation and carries no action class, since a person makes every
  one. An artefact whose `EXTERNAL_REQUEST` has no `external_ref`, or one
  no configured endpoint names, is refused at load with the element's
  path.
- **A `SYSTEM_REQUEST` and an `EVENT_ACTION.system_call` are automatic.**
  Each must name a built-in system or an operation the `systems` setting
  declares with its action class (below). An artefact that names an
  operation `systems` does not declare is refused at load with the
  element's path. The engine dispatches a `SYSTEM_REQUEST`, like a
  `HAND_OFF`, when its task becomes available in a live scope, except in
  a branch of an undecided group with XOR logic (section 7.4) and
  when its wait would begin at or after the global due instant
  (section 7.5).

**Every external operation is classified.** A configured system declares,
in `systems`, each operation FerroTASK may call on it: its name, its
endpoint and its signature, and exactly one action class from the closed
list of section 10.1, the list every output carries (`order`,
`order_cancel`, `discharge_transfer`, `dose_change`, `score`,
`observation_note`, `logistics`, `task_cancel` or `other_clinical`).
`worklist_priority` is FerroTASK's own worklist and is no class an
external operation can carry. `systems` is a security-class setting, so a
second administrator approves each declaration (section 25.11). The
artefact's approval also lists every operation the artefact calls with its
declared class, which the approver confirms (section 10.3). The two
built-in systems are internal read operations with no external effect:
`cdr.aql` reads the CDR and `gdl2.evaluate` evaluates a guideline into
the plan's context variables. Both are of class `logistics` (A1), and the
engine calls them automatically on whatever trigger reaches them, patient
data included, since a read changes nothing outside FerroTASK and commits
nothing (section 10.1). The context variables they bind are
patient-derived (section 10.1), so a move, a call or a commit that follows
from their result is checked by the automation policy where it is made,
committed or written, like any other (section 10.3). FerroTASK's own
design under owner decision 9.

**When the engine calls an operation unattended.** A `SYSTEM_REQUEST` the
engine reaches and an `EVENT_ACTION.system_call` fired by non-human input
(section 7.3) are unattended. Unattended, the engine calls a built-in
system on any trigger, and a configured operation only when it is of class
`logistics`, as A1, and nothing that fires the dispatch reads patient data
(a timer, a transition, plan state; section 10.1). Every other unattended
dispatch becomes a proposal on the worklist
(A2a): the operation, its arguments and the decision record that led to
it. The deny-list classes (`order`, `order_cancel`, `discharge_transfer`,
`dose_change`, `task_cancel`) are never called unattended, whatever a
grant or a setting says (never-list item 8, section 10.4). No grant covers
an external call: A2b is only the commit of a `score` output to the CDR
and `worklist_priority` (section 10.1).

**A `system_call` fired by a human action** (a performer's own transition
or a `MANUAL_NOTIFICATION` from a performer, section 7.3) is attended.
FerroTASK makes the call inside that performer's request, under the
performer's identity, and classifies it as no unattended dispatch. When the
operation's class is on the deny-list (`order`, `order_cancel`,
`discharge_transfer`, `dose_change`, `task_cancel`), the human action does
not make the call. It returns a proposal to that performer as an explicit
confirmation step: the operation, its arguments and the decision record
that led to it. The call runs only when the performer confirms it, in that
confirming request, as one action under their identity, the rule section
10.4 sets for an `INSTRUCTION`. The pending confirmation is an arm of the
scope section 7.5 gives it, withdrawn with the call never made when that
scope is left. FerroTASK's own design under owner decision 9.

**The task while a person dispatches.** An `EXTERNAL_REQUEST`, and a
dispatch held as a proposal, leave the task `available` on the worklist
until a performer acts. The performer dispatches, or cancels or abandons
the task through Figure 13. A performer's dispatch on a closed task, one
whose scope is left, is refused with the reason (section 7.5). A dispatch
held as a proposal is made inside the performer's own request under their
identity, with the performer's
exchanged token where the system accepts it (section 9.5). A task with
`wait = False` completes on the performer's dispatch, never when the
proposal is created (#113). A task with `wait = True` moves to underway on
the performer's dispatch and waits for the `CALLBACK_NOTIFICATION` that
matches it by its correlation id (below).

**Instance correlation.** `EXTERNAL_REQUEST.request_id` is a definition
attribute: "Request identifier for this type request. May be used in
callback notification. Other runtime instance-level identifiers may be
needed as well." (PROC `EXTERNAL_REQUEST`). Every instance of one artefact,
for every patient, sends the same value, and the definition's `TASK.uid` is
shared the same way. FerroTASK therefore correlates on its own ids,
FerroTASK's own design under that note:

- **A correlation id per dispatch.** Each dispatch of a task instance
  carries a correlation id that FerroTASK generates, a random UUID
  (version 4), recorded on the task's state row and in its history. It
  goes with the request in the callback address FerroTASK sends, so the
  callback names it although `CALLBACK_NOTIFICATION` has no field for it.
  A retry or redo (§7.2.4) dispatches with a new one, and the earlier
  dispatch's callback expectation left its scope with the execution it
  belonged to (section 7.5).
- **The instance-level task id.** The `task_id` FerroTASK sends, which
  `CALLBACK_NOTIFICATION.task_id` returns ("Identifier of originating
  Task", 1..1), is the id of the materialised task in the plan instance,
  never the definition's `TASK.uid`.
- **Matching.** A callback is matched on its correlation id. It is accepted
  only when its `task_id` is the instance-level task id that correlation id
  belongs to, it comes from the system or organisation endpoint the
  dispatch went to, and, for an `EXTERNAL_REQUEST`, its `request_id` is the
  request's `request_id`, as the patched §7.2.2 requires ("triggered only by
  a `CALLBACK_NOTIFICATION` whose `_request_id_` is the request's
  `_request_id_`"). `request_id` stays as the definition sets it, and
  FerroTASK never matches on it alone. The repeat rule of section 7.3 is
  keyed on the correlation id.

**The callback of a hand-off.** A `HAND_OFF` with `wait = True` waits in
underway for a `CALLBACK_NOTIFICATION` (§6.9.5). FerroTASK produces that
callback itself when the receiving performer completes the handed-off work
on the worklist: when the linked task plan ends completed, the callback
carries the standard status `success`, and when it ends abandoned, `fail`.
It carries the hand-off's correlation id and instance-level task id like
any callback, and the global timeout bounds the wait. A `wait = True`
`HAND_OFF` therefore uses the standard callback model of §6.9.5.1. One whose
`DISPATCHABLE_TASK` sets `order_tags` (the order-tracking model) or whose
`callback` sets `custom_actions` (the custom model) expects statuses
FerroTASK never produces for it, and is refused at load with the element's
path. FerroTASK's own design.

**Where a hand-off's work belongs.** The work item a `wait = True`
`HAND_OFF` posts is an arm of the hand-off's execution, and the linked
task plan a performer starts by claiming it is a scope inside that
execution (section 7.5). When the hand-off's execution is left, by a
performer's `not_needed`, a human-fired resume, a re-run replacing it or
an exit of a scope around it, the item is withdrawn, a claim on it is
refused, and a linked task plan already started is left as at the end of
a task plan: its open tasks are closed and its arms disarmed, with the
cause recorded (Table A row 16). FerroTASK then produces no callback for
the hand-off. A `wait = False` `HAND_OFF` completes on dispatch and hands
the work on as a context fork (§6.5), so its work item and linked task
plan belong to the work plan and run on whatever happens to the scopes
around the hand-off; a re-run that redoes the hand-off posts a new item.
FerroTASK's own design.

**The callback of a built-in call.** A `SYSTEM_REQUEST` to `cdr.aql` or
`gdl2.evaluate` with `wait = True` moves its task to underway on dispatch,
and the engine produces its `CALLBACK_NOTIFICATION` itself when the call
completes: `success` with the call's result bound to the plan's context
variables, or `fail` with a typed reason recorded in the history (the query
or evaluation refused, the CDR unreachable). It carries the dispatch's
correlation id and instance-level task id like any callback, and its
standard status takes the task to completed or abandoned through the
§6.9.5.1 table. FerroTASK's own design.

**An operation missing at dispatch.** An artefact that names an operation
or an organisation endpoint the `systems` setting does not configure is
refused at load. When the setting changes after load, the engine checks
again at every dispatch against the current `systems` snapshot. A missing
operation or endpoint, or an operation whose class or signature differs
from what the approval confirmed, refuses the dispatch: the task is held
in `available` with the refusal on its worklist item, and the refusal is
logged. The task stays held until the operation is configured again as
approved or the artefact is compiled and approved again. A performer may
still cancel or abandon it. An `EVENT_ACTION.system_call` has no task
dispatch to hold: when its event fires, the call is not executed, the
event action is held with the refusal on a worklist item, the instance
waits, and the refusal is logged. The task's lifecycle state does not
change. The held event action is an arm of the scope section 7.5 gives
it, withdrawn with the call never made when that scope is left or the
global timeout fires, so the wait stays bounded. These rules are FerroTASK's
own design under owner decision 9.

### 7.7 Allocation and the worklist

TP §8.2.1 assigns work to an actor or a worker pool, which a performer then
claims; §8.2.2 de-allocates on disconnect or inactivity; resource allocation
is "TBD" (§8.2.3) and is not built (section 23). The text says nothing on
how a performer's identity or role is established, a silence recorded on
#80: FerroTASK identifies performers by their SMART access
token's subject and matches `TASK_PARTICIPATION.role` against role claims
named in deployment configuration. A claim is a worklist API call; an
unclaimed or inactive claim is released after a configured time.

**Activation waits for the principal performer.** "Before a materialised
Work Plan can be executed, at least the principal_performer must be
allocated for Task Plans containing Tasks within the current runtime
window" (§8.2.1). The principal performer "is considered to have been
allocated when the work is claimed by the worker, and a live communication
channel has been established between the TP engine and the worker"
(§8.2.1). FerroTASK reads the live communication channel as the claim's
session: a claim is live while the claiming worklist client renews it
within the deployment's inactivity time, and a claim that lapses is a
§8.2.2 de-allocation. That reading is FerroTASK's own design. FerroTASK
therefore refuses to activate an instance until every task plan with a task
inside the first runtime window has a claimed principal performer. As the
window advances, it holds back the tasks of a task plan whose principal
performer is not claimed, and shows them on the worklist as awaiting a
claim.
A de-allocation (§8.2.2) puts the task plan back into that state. The
worklist shows the activation request to the role of each
`principal_performer`, so the claim is how the plan starts. The
holding-back mechanism is FerroTASK's own design.

Worker task lists are outside TP: it "does not cover the model of worker
task lists" (§2.2.1); the worklist is FerroTASK's own index
over runtime state (AQL over a definition cannot answer "open tasks", as the
TP-examples issue list found). An A2b grant may order the worklist by
`worklist_priority` (section 10.1). FerroTASK's own design.

### 7.8 Resume

Forward, alternate-path and current-path resume follow §7.2.4, and
`retry` and `redo` are used only here. The patched §4.6.3 names a
resume's moves among the engine's own (section 7.3): "a resume on any
input, a timer included, transitions to `cancelled` each Task that it
leaves on the path it departs, or passes on its way to a resume location
ahead or on an alternate path, as an intermediate Task or as a Task of a
Task Group it passes, which it leaves without choosing a branch, and
that has not been commenced, being in the `planned` or `available`
state, an intermediate Task with no `_wait_spec_`, which section 7.2.4
says may be automatically cancelled, and one it traverses included; a
resume that a performer's action fires also cancels each Task it leaves
or passes in the `underway` state; a resume on any input holds, offering
each Task it leaves or passes that is still in the `underway` or
`suspended` state to its performer, until each of them is in a terminal
state, brought there by its performer or by the callback notification
that a Dispatchable Task awaits (section 6.9.5); and a resume on any
input, including one that the `_resume_action_` of an Event Action fired
by a timer causes, puts the Task or Group at a resume location earlier
on the current path, or on a branch that the choice of another branch
has cancelled, back into the `available` state through `_retry_` from
`cancelled` or `_redo_` from `completed` (section 7.2.4)". §7.2.4
grounds the intermediates and the `retry` and `redo`. The cancellation
of a traversed intermediate, leaving a passed group undecided, the rule
for the path a resume departs and the split by commencement are
FerroTASK's own design, which #113 writes into §4.6.3 (below). Table A
rows 13 to 15 give each kind's effect on everything a scope holds, and
this section derives them.

**Commencement decides what a resume may cancel.** The never-list
protects clinical work a performer has started. A task nobody has
commenced, planned or available, is work offered and not taken up, and a
resume cancels it on any trigger, as the XOR cancellation cancels the
unchosen branches on a decision (section 7.4). A task a performer or an
automatic dispatch has commenced, underway or suspended, is cancelled
only by a resume a human action fires, and only from underway, since
Figure 13 has no edge from suspended to cancelled. On any other trigger
it holds the resume. FerroTASK's own design under owner decision 9.

**Every resume leaves the path it departs.** The path a resume departs is
every execution the current execution path holds, on every thread, after
the most recent common location (§7.2.4): after the resume location for
a current-path resume, at the current point for a forward resume, and on
the current branch for an alternate-path resume. When the resume takes
effect, on any trigger, every execution on that path is left in the
resume's transaction except a commenced one: a finished task is
replaced, and a planned or available task nobody commenced goes to
cancelled through `not_needed`, so every wait, timer, timeout, callback
expectation and work item armed in them is disarmed (section 7.5), and a
claimant of an available task gets a notice. A commenced task leaves its
scope when it is cancelled or ends: through `not_needed` in the same
transaction from underway on a resume a human action fires, and on any
other trigger when a performer ends it from the worklist item the resume
posts. Until then its own arms stay armed, and a callback that finishes
it also releases the resume. A suspended task holds the resume on any
trigger, and the worklist item asks the performer to resume it and
cancel or finish it, or to abandon it. A performer's `override` on a
held task is refused, since Figure 13 has no `override` edge from
underway or suspended (section 7.3). The resume runs on once nothing on
the path it departs is open. On a forward or alternate-path resume, a
group with XOR logic on that path that is still undecided is left
undecided, its tasks and arms handled as those of a group the resume
passes (below), and takes `cancelled` once its tasks are terminal
(section 7.4). §7.2.4 says nothing of the path a resume leaves, so this rule is FerroTASK's own correction, written into the
patched §4.6.3.

**Intermediates.** An intermediate is a node between the most recent
common location and the resume location that the resume reaches before
its location: a task, or a group the resume passes whole, the resume
location lying outside it. §7.2.4 names three cases at "each node along
this path", and calls a forward resume "the above algorithm of
cancellation with condition and event checks":

- one with no `wait_spec` "may be automatically cancelled, meaning 'not
  done, not needed'" (§7.2.4);
- one with a `wait_spec` "can be traversed if the relevant time-related
  or other events are known to have already been received" (§7.2.4);
- a conditional group "can be traversed if the relevant conditions
  and/or events are known to be true, or to have already been received"
  (§7.2.4).

The text gives a traversed node no state, and a task left planned would
keep its sequential group `Planned` (§7.3.1) and its task plan from
finishing (§8.1.3). FerroTASK therefore reads traversal as part of the
algorithm of cancellation: on any trigger, each intermediate task nobody
has commenced that the resume cancels or traverses goes to cancelled
through `not_needed` in the resume's transaction, with its arms
disarmed. On a task whose `TASK_WAIT` sets a `next_state`, the
traversal's `not_needed` takes precedence over the state the exit of its
wait would give. One already cancelled stays so, and §7.2.4's own
reading holds: "if the execution history shows that some Task Y was
performed, then it would normally be assumed that the preceding Task X
had also been performed (even if cancelled)". An intermediate a
performer commenced is handled as a commenced departed task (above).
FerroTASK's own design within §7.2.4.

**What the resume knows.** An event is "known to have already been
received" (§7.2.4) when the task plan's execution history, "a record of
all events that were made during the execution" (TP §5), records it in a
transaction committed before the resume's own. A condition is "known to
be true" when it evaluates true on the data committed before that
transaction, and an evaluation that is unknown (an absent input) is not
known. An intermediate of a forward resume has not been reached, so none
of its waits was armed, and the resume reads only that record and the
committed data. The text does not say how the knowledge is decided, so
this is FerroTASK's own design.

**A group the resume passes.** A group the resume passes as an
intermediate is left, never decided by the traversal: no branch is
chosen, nothing in it is enabled, and `override_type` plays no part.
Each of its tasks is handled by commencement as any intermediate task
is: one nobody commenced goes to cancelled through `not_needed`; one
underway is cancelled on a resume a human action fires and otherwise
holds the resume, as one suspended does on any trigger. Every arm in the
group is disarmed, its own `timeout`, its branch waits, its
subscriptions and its proposals included. Once its tasks are terminal
the group is terminal (§7.3.1, §7.3.2): `cancelled` where it has no
chosen or commenced branch, the state section 7.4 gives such a group,
and otherwise the state its chosen or commenced branches give. The
traversal checks the group as
one node, never the waits of its members: its own `wait_spec`, and the
branch events of an `EVENT_GROUP`, one received being enough, or the
evaluation of a `CONDITION_GROUP` or `DECISION_GROUP` (§7.2.4's third
case). An `ADHOC_GROUP` and an `xor_one_path`, `or_first_completed`,
`and_all_paths`, `or_all_started` or sequential group have no condition
or event of their own, so with no `wait_spec`, or one whose event is
known, they are passed at once, as a task with no `wait_spec` is. Table
B gives each kind in its column "A resume that passes the group".
FerroTASK's own design within §7.2.4: the text names no branch for a
traversed group, and checking member by member would stop a resume at
every branch whose event never comes.

**A stop and its release.** A node the resume cannot traverse, a task or
group whose events or evaluation are not known, stops the resume there.
The node stays planned with its own waits and timeouts armed, as when
control flow reaches it, so its event lets the resume traverse it, and a
timer whose instant has passed fires as any overdue timer does (section
8.3). The stop is a wait of the instance, bounded by those timeouts and
the global timeout (section 7.5), and its worklist item asks the
principal performer to release the resume hold on it, or to cancel or
abandon a stopped task. §7.2.4 says of such nodes that "The simplest
approach is that they are manually overridden", which "has the effect
that such overrides are at least recorded in the execution history".
FerroTASK reads that as its own performer action, release resume hold
(section 11.1): recorded in the history, it names the stopped node, and
the resume traverses the node in the release's transaction. It is
distinct from Figure 13's `override`: it moves no task to available and
decides no group, so `override_type` does not apply to it. An `override` of a stopped task makes it available and releases nothing.
It disarms the task's own `TASK_WAIT` and its timeout (section 7.3), so
the task's event no longer lets the resume traverse it, and in an
`EVENT_GROUP` an override of a branch's first task disarms that branch's
event the same way (section 7.4).

**The stop ends with its node.** A resume stop at a node (a task or a
group) ends as soon as the node is released (by release resume hold, or
by a performer commencing the stopped task or, on a group, a member) or reaches a terminal state for any
cause (a performer's cancellation, completion, a timeout). The resume
then passes the node and continues, in the same transaction. A release
disarms the node's own wait and its timeout, cancels each task of the
node nobody commenced, and leaves a commenced task holding the resume
until it ends. A node that is terminal is passed as it stands, and an
abandonment terminates the task plan and ends the resume with it
(§7.3.1). Every stop therefore ends: when nobody acts, a timeout makes
its node terminal (section 7.5). FerroTASK's own design within §7.2.4.

On a task an earlier group decision
cancelled, the release is recorded and the task stays cancelled. The
release is refused on every node that is not the stop of a live resume,
a commenced task a resume holds among them: that hold ends only when the
task is terminal, through its performer's action or the callback it
awaits (§6.9.5). An event that reads patient data never releases a stop
by itself: the worklist item shows it, and the stop waits for the
performer's release (below). FerroTASK's own design within §7.2.4.

**A forward resume** departs the current point and reaches the resume
location ahead on the same path through its intermediates. The resume
location is planned, since control flow has not reached it, and takes
`enable` when §6.2.3.2's availability holds. Every intermediate task
nobody commenced, a task of a group the resume passes included, is
cancelled in the resume's transaction or, behind a stop, in the
transaction that releases it (above), so no task stays planned behind
the resume location.

**An alternate-path resume** reaches a location on another branch of a
group with XOR logic, the only group whose branches are not all on the
execution path. When the group is undecided, the resume decides it for
the resume location's branch, and the XOR cancellation applies to the
other branches as at any decision (section 7.4); a resume patient data
can steer is a proposal that decides only on a performer's confirmation
(below). When the group is decided, the resume enters it again as a new
group scope (section 7.5) and decides it for its branch once nothing it
departs is open, so the new decision's XOR cancellation meets only
planned tasks, and cancelled and completed ones keep their state
(patched §4.6.3). On the resume's branch every task or group up to the
resume location is an intermediate (above). The task or group at the
resume location, which the earlier decision cancelled, is put back into
available through `retry` as a new execution (patched §4.6.3). Control
flow runs on from it as a re-run does: each later task of the branch it
reaches, which the same decision cancelled, takes `retry` as a new
execution in place of `enable`, under the availability rule of §6.2.3.2.
On an undecided group the resume location is planned and takes `enable`.
A dispatchable task dispatches with a new correlation id (section 7.6).
FerroTASK's own design within §7.2.4, which treats an alternate path "as
for the forward resume case".

**The current-path re-run.** For a resume location earlier on the current
path, patched §7.2.4 says it "implies the need to _retry_ Tasks already
performed, which must be in either the `cancelled` or `completed` state",
and that the Task or Group at that location "must be put back into the
`available` state" through "the special transitions `_retry_` from
`cancelled` to `available` and `_redo_` from or `completed` to
`available`". The text says nothing of the tasks between the resume
location and the current point, or of the members of a group at the
resume location. FerroTASK decides both, its own design within §7.2.4.
The path the resume departs is every execution the first run started
after the resume location, and the resume leaves those executions as
above: a finished one is replaced, and one nobody commenced is
cancelled. Then control flow runs again from the resume location. Each
task it reaches that is already finished, one the resume cancelled
included, becomes available again as a new
execution, through `redo` from completed or `retry` from cancelled, in
place of the `enable` it took the first time and under the same
availability rule (§6.2.3.2): its predecessors in the re-run finished, its
`TASK_WAIT`, armed afresh in the new execution when the task is reached,
exited, and its preconditions true. A task the first run never reached
takes `enable` as usual. A dispatchable task dispatches again with a new
correlation id (section 7.6). A group at the resume location is re-run
from its start by the same rule, as a new group scope: a choice group is
decided again and the XOR cancellation applies again (section 7.4), and a
task of a branch not followed this time keeps its finished state outside
the aggregate.

**No resume stalls.** No task a resume passes or departs is left closed
and planned, so every group it touches can still reach a terminal state
(§7.3.1). In the resume's own transaction, on any trigger, every task
nobody commenced on the path it departs, and every intermediate task it
cancels or traverses, a task of a group it passes included, goes to
cancelled; every finished one keeps its state, outside the first run's
aggregate once the re-run replaces it. What is then left open is
commenced, and each such task has a performer's way out: `not_needed`,
`finished` or `cant_complete` from underway, `resume` then `not_needed`,
`finished` or `cant_complete` from suspended, and a callback that ends a
dispatched one. Once the last of them is terminal the resume runs on. An
abandonment terminates the task plan (§7.3.1) and ends the resume with
it. A stop ends when its node's event lets the resume traverse and cancel
the node, or by the rule "The stop ends with its node" (above); its
timeouts and the global timeout bound it (section 7.5). A group the resume passes or
departs is terminal once its tasks are, `cancelled` where it has no
chosen or commenced branch (section 7.4), and none of them stays
planned. Every
task a resume then reaches has a way onward: the resume location takes
`enable` from planned, or `retry` or `redo` from cancelled or completed;
and control flow after it, on a re-run or on a branch an alternate-path
resume reopens, reaches only planned or finished tasks, each with its
edge to available (`enable`, `retry`, `redo`). Section 16 tests each
kind, an intermediate traversed on a timer resume, a group of each kind
passed, a stop released and a commenced task its performer or its
callback ends among them.

**A resume on non-human input.** `EVENT_ACTION.resume_action` can sit on
any event action (TP §6.9). A human action is a `MANUAL_NOTIFICATION`
from a performer or a performer's own transition, the definition section
7.3 uses. Every other event is non-human input: a timer, a `TASK_WAIT`
timeout, a calendar or timeline event, a transition the engine makes, a
`STATE_TRIGGER`, an `EVENT_VARIABLE`, a `SYSTEM_NOTIFICATION` or a
`CALLBACK_NOTIFICATION`. A resume on non-human input cancels only tasks
nobody commenced, and holds on every commenced one (above), so it
removes no clinical work in progress, and every `resume_action` loads on
any trigger, subject to the patient-data rule below. §7.2.4 notes that
the intermediate wait states and conditions "can be determined easily
enough", and the load computes, for each `resume_action`, every path its
resume can take to its location, with the intermediates, the conditions,
the waits and the departed path it can meet, which the classification
below reads.

**A resume patient data can steer is a proposal.** §10.1 puts "tasks
made available ... from patient data" in A2a, and a resume makes tasks
available: `enable` at a forward resume location, `retry` and `redo` on
a current-path re-run or on a reopened branch. It also cancels the tasks
it passes and departs, and a resume onto a branch of a group with XOR
logic decides the group (patched §4.6.3, section 7.4), its XOR
cancellation removing the other branches' tasks. Patient data can steer
a resume at three points: the event that fires it, the conditions of a
`CONDITION_GROUP` or `DECISION_GROUP` it traverses, which decide whether
it passes or stops, and the wait of an intermediate it passes, a
`STATE_TRIGGER` among them, whose event lets it pass or releases its
stop. The load therefore computes, for each `resume_action`, every path
its resume can take to its location, and classifies the resume as a
proposal when anything on any of them reads patient data: a trigger that
is a `STATE_TRIGGER` or an `EVENT_VARIABLE` reading a CDR-populated
variable, a condition with a patient-derived free variable (section
10.1), or a wait with such a `STATE_TRIGGER` or `EVENT_VARIABLE` among
its events, an `EVENT_GROUP`'s branch events included. The rule holds
whatever fires the resume, a human action and a timer included, whatever
its kind, current-path, forward or alternate-path, and wherever its
location, on the current path, ahead, or on a branch of an undecided or
a decided group. When its event fires, the engine changes nothing and
posts the resume to the principal performer as a worklist item (an A2a
proposal, section 10.1) naming its kind, its location, every task it
would cancel, every task it would make available and every stop it would
meet, as the plan and the committed data stand when the item is read.
The resume takes effect only when a performer confirms it, and traverses
on the data committed before the confirmation's transaction; a
confirmation whose resume would then cancel or make available other
tasks than the item showed is refused with the new set, which the
performer may confirm. The confirmation is a human action, so the
confirmed resume is one a human action fires, and it cancels an underway
task it leaves in the same transaction. An event that reads patient data
releases no stop of it by itself; only the performer's release does
(above). A performer may dismiss the proposal instead, and a proposal
whose scope is left is withdrawn (section 7.5). Never-list item 7
forbids "branching on patient values in a way that removes tasks
unattended". Where a choice group's `override_type` allows override, a
resume onto its branch that no human action fires is posted the same way
(Table B). A resume whose every path reads only workflow facts, fired by
a timer or other non-human input, is a workflow fact and takes effect
unattended (A1, section 10.1).

The split by commencement, the known-event rule, the group left whole,
the stop and its release, the load classification and the proposal are
FerroTASK's own design, grounded in owner decision 9, §7.2.4 and §10.1.

## 8. The execution store

No specification governs the store: FerroTASK's own design throughout, on PostgreSQL
18 or 19 (19 the default; an older server is refused at connect and at
migrate) with every connection over TLS 1.3 with the server certificate verified
(the family rule; no shipped configuration ever disables verification),
offering the hybrid key exchange X25519MLKEM768 first (section 26). The
client is `sqlx` from the workspace's pinned set, with queries checked at
build time. Until the first stable release, v0.1.0, the schema is a small
set of per-purpose files (roles, artefacts, runtime, history, erasure,
journal, settings, grants), each creating its objects in their final form
and edited in place; a database made before v0.1.0 is recreated, never
upgraded (owner decision, 2026-12-10). From v0.1.0 on, schema changes are
forward-only migrations. `ferrotask migrate` applies the files under the
schema owner's credential and an advisory lock, and `serve`, which never
holds that credential, only checks through readiness that every file of
its build is applied as its build carries it. `ferrotask migrate` also
seeds and migrates the runtime settings, each a control-plane change it
signs under the application journal key, which it is given as a `_file`
secret, and it publishes its own rows before it exits (sections 8.5 and
25.11).

### 8.1 What it holds

| Table | Holds | Mutability |
|---|---|---|
| `artefact` | kind (`gdl2`, `tp`), declared id and version label, SHA-256 content hash, canonical bytes (at most 1 MiB; a larger upload is refused), uploader, upload time | insert only; the hash is the key |
| `template` | each OPT an artefact compiled against: template id, SHA-256 content hash, bytes | insert only; the hash is the key |
| `compiled_program` | the compiled program of section 6.8, keyed by the artefact hash and its OPT hashes, with the engine version that compiled it | insert only |
| `approval` | artefact hash and the OPT hashes it covers, state (`draft`, `approved`, `retired`), approver, role, time, reason, the customer's risk assessment reference, the action class of every output (section 10.1) | append only; the current state is the latest row |
| `automation_grant` | artefact hash and the set of OPT hashes the grant was approved against, the A2b actions granted, approver, time, reason, risk reference, the controller's GDPR Art 22(2) and Art 9(2) grounds, the suitable-measures reference and the reference to the controller's Art 35 assessment | append only; lapses when the artefact hash or any OPT hash changes, and never revives (section 10.2) |
| `deployment` | which approved artefacts serve which hooks, guideline sets, triggers, timeouts and runtime windows | versioned rows |
| `plan_instance` | instance id (a FerroTASK UUID), artefact hash, the subject key id, the EHR id encrypted under that key with the seal's algorithm (8.5, 26), plan state, materialised plan | optimistic concurrency by row version |
| `task_state` | instance, task path, the instance-level task id (a FerroTASK UUID), lifecycle state, the correlation id of its open dispatch (section 7.6), claim, row version | changed only through the transition table |
| `scope` | each execution scope of section 7.5: scope id, instance, kind (task execution, branch, group, task plan, work plan), path, execution number, the enclosing scope, the decided branch of a group with XOR logic, live or left with the history sequence of the transaction that left it, row version | a scope is opened live and left once, never reopened; a re-run opens new scopes |
| `timer` | timer id, instance, the scope it is armed in, kind, due instant, the local rule of a clock time (section 25.3), idempotency key, claim, firing record, disarmed mark | section 8.3 |
| `history` | every event: transitions, evaluations, commits, overrides, feedback; ids and HMAC digests only, with every subject identifier pseudonymised (8.5) | insert only for the application role; whole segments deleted only by the retention role (8.5) |
| `history_anchor` | one signed checkpoint per deleted segment: instance, the range of deleted sequence numbers, the chain head hash at the cut with its hash algorithm, the signing key's fingerprint, the signature with its algorithm id (section 26) | insert only, by the signer role (8.5) |
| `head_checkpoint` | each signed aggregate head of 8.5: the time, every active chain's head as a leaf, the Merkle root, the previous root, the hash algorithm, the signing key's fingerprint, the signature with its algorithm id (section 26) | insert only, by the signer role (8.5) |
| `restore_epoch` | each signed restore epoch of 8.5: the restore point, the root of the restored heads, the checkpoint it falls behind, the checkpoints it supersedes, the previous published head it chains to, the lost window, the lost instances, the hash algorithm, the signing key's fingerprint, the signature with its algorithm id (section 26) | insert only, by the signer role (8.5) |
| `lookup_key` | one row: the id of the current lookup key (8.5) | changed only by `keys rotate-lookup`, under the subject-key lock in exclusive mode (8.5, 25.9) |
| `subject_key` | one pseudonymisation key per EHR: a random key id, an HMAC index of the EHR id under the lookup key with that lookup key's id, the EHR id encrypted under the row's own key, and the key wrapped under the key-encryption key held outside the store, each naming its algorithm (8.5, 26) | insert by the application role under its per-subject lock (8.5), after a search under every retained lookup key finds no row for the EHR; index re-written only by a lookup-key rotation (25.9); deleted only by the privacy role's erasure (8.5) |
| `erasure_request` | pending erasures: the random `subject_key` id of the EHR to erase, the origin (a privacy-role request, a confirmed candidate, or a CDR `erase` event), the time | insert by the application and privacy roles; drained by the privacy role (8.5) |
| `erase_event_pending` | CDR `erase` events the feed reader read while the sink could not be written (8.5): the random `subject_key` id of the event's EHR, the feed position of the event, the time | insert by the application role's feed reader; deleted by it in the transaction that journals the event's erasure request once the sink can be written; not a control-plane table |
| `erasure_candidate` | EHRs the daily reconciliation found `deleted` or `unknown` on the CDR's existence check: the random `subject_key` id of the EHR, the existence status read, the CDR's deletion time and audit reference where it gave them, the time, and the privacy role's decision (confirmed or dismissed, by whom, when, why, and the CDR reference a confirm cites) | insert and decision only by the privacy role (8.5) |
| `user_mapping` | the CDS Hooks user mapping of section 11.3: client `iss`, `context.userId`, CDR subject, who set the row and when | versioned rows; every change audited |
| `setting` | the runtime settings of section 25.11: one row per settings group and settings version, with the schema version, the value, its state (`proposed`, `approved`, `refused`, `withdrawn`), the proposer, the approver or the refuser, the times and the journal entry | append only; the current value is the latest approved row per group |
| `halt` | the per-artefact and global halt switches of section 25.10, with who set them, when and why | append only; the current state is the latest row |
| `safe_mode` | the safe mode of section 25.1: entered or lifted, the journal sequence of the entry that did it, for an entry the replay window (the store's `journal_head` and the sink's highest sequence when it was entered), who lifted it and when | append only; the current state is the latest row, and only a lift entry ends it |
| `journal_head` | one row: the sequence number and hash of the newest journal entry the store has committed with its hash algorithm (8.5, 26), and the store's cluster identity at that commit | updated in the same transaction as each control-plane change |
| `journal_outbox` | one row per control-plane journal entry (8.5): the gap-free sequence number, the previous entry's hash, the cluster identity, the entry signed by the acting role with the signing key's fingerprint, the signature's algorithm id and the hash algorithm (section 26), when the publisher appended it to the sink, and the superseded mark: the id of the fork record of the `journal resolve-fork` that superseded it, empty for a live row. A live row is unique by sequence and a superseded row by (sequence, fork record id), so a superseded row and the sink's entry replayed at the same sequence (8.5) are two rows, a second fork can supersede a row at a sequence that already holds a superseded row, and at most one row per sequence is live | insert by the role making the change, in the change's own transaction; the published mark set only by a publisher: the server's, or the one a CLI runs before it exits (8.5); the superseded mark set only by the signer's `journal resolve-fork` (8.5) |
| `journal_refused` | each sink entry of a safe mode's replay window that the replay refused (25.1): the safe mode it belongs to, the sequence, the entry hash and the reason (a signature under another role's key or of another algorithm, a broken chain, an entry type its role may not write, a frame that does not read); the restore report lists them, and the window is replayed once every sequence in it holds a live outbox row or a refusal | insert only, by the application role's replay |
| `commit_point` | the intent and outcome of each engine commit (section 9.4), its state (`intent`, `committed`, `commit pending`, `held`, `discarded`) and, for a refusal, the CDR status, the typed refusal class and the request id, never the CDR's error body | sections 9.4 and 25.10 |
| `worklist_item` | the worklist index of section 7.7: the item key (plan instance, task definition id), task path or decision record, role, state | rebuilt from runtime state, with each priority re-attached from `worklist_priority` |
| `worklist_priority` | each `worklist_priority` value of section 10.1: the item key, the value (none for a reset or a contest), whether the row pins the item (section 10.2), the artefact hash, the decision record id, `computed_at` | append only, by the application role: a value only under an A2b grant, and a reset, a contest, a reviewer's outcome or a pin clear with or without one; the current value is the latest row per item key |
| `subscription` | the AQL poll watermarks and the expressions each change re-evaluates, each with the scope it is armed in and its disarmed mark | moved by the scheduler; disarmed with its scope (8.3) |
| `feed_position` | FerroTASK's own position on the CDR's change feed, per feed domain: the last `seq` processed, the last `seq` acknowledged and, after a restore, the acknowledgement floor (section 9.3) | moved by the feed reader only after the events up to it are processed |

Every column in any table that resolves to the subject (the EHR id, a
composition version uid, a subject id from a hook) is stored encrypted under
that EHR's key from `subject_key`. The other operational tables reach the
EHR only through `plan_instance`. The engine decrypts the EHR id when a
running instance calls the CDR. These identifiers are pseudonymised personal
data (GDPR Art 4(5), Recital 26). No table holds a clinical value, name or
other direct identifier (section 8.4 for the one opt-in exception).

The control-plane tables are `artefact`, `approval`, `automation_grant`,
`deployment`, `user_mapping`, `setting`, `halt`, `safe_mode`,
`erasure_request`, the decisions on `erasure_candidate`, and the `worklist_priority` rows that are
no computed value (a reset, a contest, a reviewer's outcome, a pin clear).
Every change to them writes its entry of the control-plane journal of
section 8.5 into `journal_outbox` in the same transaction, and each row
names its journal entry.

**Retention.** Retention is configured per table group, and within the
history and decision records per artefact kind (GDL2 or TP) and per data
category the artefact's bindings read. That granularity follows EHDS Annex
II 3.4, which asks the harmonised components of an EHR system that store
health data to "support different retention periods and access rights that
take into account the origins and categories of electronic health data".
FerroTASK is not declared an EHR system (section 13.3), so this is a design
choice that keeps it able to meet that requirement. **Decision:** the
default period for history and decision records is three years from the
event, and the default floor is the same three years. The settings
validation refuses a shorter period unless the deployment lowers the floor
(the `floor` of the `retention` runtime setting, section 25.11). Lowering
it needs the reference of the controller's Art 5(1)(e) assessment that
calls for it, which the setting row holds and the change's access record
names.
A longer period needs nothing. No law sets a period for these records, so
the default period and the default floor are FerroTASK's own design under GDPR
Art 5(1)(e). The three years borrow the period EHDS Art 9(2)
sets for the access information a natural person can see ("available for
at least three years from each date of access"). A decision record is what
explains such an access, although Art 9(2) itself governs only that access
information. The access records of section 11.5 keep `ehds-logging`'s own
retention, which applies the Art 9(2) floor. A deployment that files
decision records with the medical record sets the period its own law asks
for, for example the Dutch WGBO period (Burgerlijk Wetboek Art 7:454(3)).
A history row's period is the longest of every `retention` entry whose
set table group (`history` or `decision_record`), artefact kind and data
category all match the row, or the default period when none matches. The
store's `history_expired` reads the approved setting each time the purge
or the signer's anchor check runs, so a changed period applies to the next
run with no restart, and value snapshots, which live in the decision
records, follow the same periods. Deletion past the period is the retention
role's job (8.5). The
out-of-store sink keeps its entries and published heads for the default
history period too, in segments that expire whole (8.5).

### 8.2 Transitions

A task transition is one database transaction: read the task row, check the
verb against the table of section 7.3, check the automation policy, write the
new state with the row version compared, and append the history record. A
concurrent transition on the same task loses the version check and is refused
with a conflict, so it is applied once.

### 8.3 Durable timers

A timer's due instant is computed once, when the timer is armed, and
stored. A timer is armed at activation (the global timeout of section
7.5), at window advance, or at the event a relative timer counts from (a
dispatch for a callback timeout, the moment a task is reached for its
`TASK_WAIT` timeout). Several server replicas share the store, and each scheduler loop
claims due timers with `SELECT ... FOR UPDATE SKIP LOCKED`. The timer's
effect (the transition, the evaluation, the history record, any commit-point
intent) and its `fired_at` mark are written in the same transaction as the
claim. A timer therefore takes effect exactly once, whichever replica claims
it, and a replica that dies mid-transaction leaves the timer unclaimed for the
next loop. After a restart, overdue timers fire in due order with their
original due instant in the history. The clock is a port (`jiff`), so tests
drive time explicitly. In production the port reads PostgreSQL's clock. A
timer is due when its instant is not after the database's
`clock_timestamp()` in the claiming statement. Every replica therefore
claims by the same clock, and no replica's skew can fire a timer early or
twice (section 25.4).

**Disarming.** A timer can be disarmed. Every arm of section 7.5 names
the scope it is armed in: a `timer` row and a `subscription` row by their
scope column, a callback expectation by the correlation id on the task
execution's `task_state` row, and a pending proposal, a work item or a
held call by its worklist item. The transaction that leaves a scope
writes that `scope` row and every live scope inside it, found through
the enclosing-scope column, as left with their row versions compared,
sets the disarmed mark on every timer and subscription of those scopes,
clears the expectations, withdraws the proposals, work items and held
calls, records each task it closes (section 7.5) and the disarming in the
history, and raises the notices Table A gives. The claiming statement selects only timers with no disarmed
mark, so a disarmed timer never fires. Leaving a scope and claiming one of
its timers both write the timer row, so they serialise on its row lock:
either the timer fires first and the leaving transaction finds it fired,
or the scope is left first and the timer is never claimed. An event or a
callback that reaches a disarmed arm is recorded and changes nothing. Ground in prior art: none of the FHIR reasoning engines
schedules anything after `$apply`; TP §8.1.2 asks for exactly this
conversion of plan time to clock time.

### 8.4 The history is the audit trail and the decision record

Every row in `history` is immutable and the store's application role holds no
`UPDATE` or `DELETE` privilege on it; only the retention role of 8.5 may
delete, and only whole segments behind a signed anchor. Each instance's rows
form a SHA-256 hash chain, each row naming its hash algorithm (section 26),
so an altered row, or a row removed from inside
the chain, breaks the chain. A row's chain hash is the hash, under the
algorithm it names, of one frame: the algorithm id, the instance id's 16
bytes, the sequence number, the previous row's chain hash (32 zero bytes at
sequence 0), the event kind, the recording instant in microseconds since the
Unix epoch, the artefact kind, the data category, the key id and seal
algorithm of a sealed body, and the body as stored, its ciphertext when
sealed. Integers are big-endian, strings carry a 32-bit length, the two seal
fields a presence byte and the body a 64-bit length, and
`ferrotask_store::chain` is the one implementation every writer and
verifier uses. Rows removed from the newest end leave a
shorter chain that still verifies, so the chain heads are also published
outside the store (8.5), and a chain whose head falls behind its last
published head is detected. A point-in-time restore is the one legitimate
way a chain falls behind or forks, and verification accepts it only at a
signed restore epoch (8.5). The
history holds no clinical value: only ids, references and HMAC digests, with
every subject identifier pseudonymised (8.5). The history's task rows
carry the fields of TP's `TASK_EVENT_RECORD` (§10.2: `task_id`,
`lifecycle_state`, `notifications_sent`, `entry_instances`,
`preconditions_satisfied`, `wait_conditions_satisfied`,
`lifecycle_transition_reason`) and its plan rows `TASK_PLAN_EVENT_RECORD`'s.
TP §10.1 lists, for "the Task Plan application persistence", the option to
"persist the full history, delete or archive once the Task Plan is fully
completed". FerroTASK takes it: it keeps the full history after the plan
completes, as its archive, and deletes it past the retention period of
8.1.

Each evaluation, of a GDL2 guideline or of a TP condition, writes one
**decision record**:

- the artefact id, version label and content hash, and the engine version;
- the evaluation instant passed in;
- each input as a reference: EHR id and composition version uid (both
  pseudonymised, 8.5), path, and an HMAC-SHA-256 digest of the canonical
  JSON of the value read. The digest is keyed with a deployment secret,
  since a plain digest of a low-entropy value such as a boolean could be
  reversed by trying every value. It records the id of the key that made
  it and its algorithm, `hmac-sha-256` (sections 25.9 and 26);
- the terminology versions used;
- each rule or condition with its outcome (fired, not fired, unknown,
  ambiguous) and the reason;
- the outputs, the automation class, and for A2b the grant that allowed it;
- the acting person, or the process and the approving person.

The record holds references, not values: an openEHR composition version is
immutable, so a version uid and a path reproduce the value as long as the CDR
keeps the version, and the digest proves what was read. **Decision:** value
snapshots are off by default and a deployment may turn them on with
`value_snapshots` in the `decision_record` runtime setting (section
25.11), a per-deployment opt-in. Turned on, each input's canonical JSON is stored beside its digest, encrypted under
the EHR's key of 8.5 so that an erasure removes it with the key. FerroTASK
then stores priority-category data, the server says so in its health
document (a `value_snapshots` readiness indicator, degraded and so
still ready), and the retention of section 8.1 applies to the snapshots
too. No specification governs this: FerroTASK's own design, under GDPR Art 25(2)
(only the data each purpose needs, by default). This record serves GDPR
Art 15(1)(h) ("meaningful information about the logic involved"), the
explanation endpoint (section 11.4) and the evidence a customer's device
file needs.

### 8.5 Retention, anchors and erasure

No specification governs this: FerroTASK's own design, under GDPR Art 4(5),
Art 5(1)(e) and Art 17.

**Four roles.** Each runs with its own database role and its own credential
(a `_file` secret through `ferrohealth-secret`). A compromise of one role
cannot do another's work:

| Role | Runs as | Holds |
|---|---|---|
| application | `ferrotask serve` and `ferrotask keys rotate-lookup` | exactly: `SELECT` and `INSERT` on `artefact`, `template`, `compiled_program`, `approval`, `automation_grant`, `deployment`, `user_mapping`, `setting`, `halt`, `safe_mode`, `history`, `subject_key` and `worklist_priority`; `UPDATE` of the index and lookup key id columns of `subject_key`, for a lookup-key rotation; `SELECT` and `UPDATE` on `journal_head` and `lookup_key`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published mark; `SELECT` and `INSERT` on `journal_refused`; `EXECUTE` on `pg_control_system()` and `journal_entry_superseded()`; `SELECT`, `INSERT` and `UPDATE` on `plan_instance`, `task_state`, `commit_point` and `feed_position`; `SELECT`, `INSERT`, `UPDATE` and `DELETE` on `timer`, `subscription` and `worklist_item`; `SELECT`, `INSERT` and `DELETE` on `erase_event_pending`; `SELECT` on `history_anchor`, `head_checkpoint` and `restore_epoch`; `INSERT` on `erasure_request`; nothing on `erasure_candidate`; the key-encryption key, the lookup keys, the digest keys of section 8.4, the user-assertion key of section 11.3 and the application journal key; append and read access to the published-head sink, and no delete |
| signer | `ferrotask anchor sign` (a scheduled job), `ferrotask restore-anchor`, `restore-anchor --lost-instances` and `journal resolve-fork` | the anchor signing key, outside the store; `SELECT` on `history`; `SELECT` on `approval`, `automation_grant`, `deployment`, `halt`, `setting` and `user_mapping`, for the state checkpoint; `SELECT` and `INSERT` on `history_anchor`, `head_checkpoint` and `restore_epoch`; `SELECT` and `INSERT` on `safe_mode`; `SELECT` and `UPDATE` on `journal_head`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published and superseded marks; `SELECT` on `journal_refused`; `EXECUTE` on `pg_control_system()` and `journal_entry_superseded()`; the signer journal key; append and read access to the published-head sink, and no delete; nothing else |
| retention | `ferrotask retention run`, a scheduled job | `SELECT` on `history_anchor` and `setting`, for the periods of section 8.1, and `EXECUTE` on `journal_entry_superseded()`, which tells a setting row a fork record superseded; `SELECT` and `DELETE` on `history` under the row-level policy below; no key and no `INSERT` on any anchor table |
| privacy | `ferrotask erasure run` (`--ehr <id>` and `--pending`), `erasure reconcile`, `erasure confirm`, `erasure dismiss` and `erasure replay`, run by the customer's privacy role | exactly: `SELECT` on `subject_key`, `plan_instance`, `history` and `setting` (the CDR's URL for `erasure reconcile`); `DELETE` on `subject_key`; `UPDATE` of the state column of `plan_instance`, to abandon instances; `DELETE` on `task_state`, `timer`, `commit_point`, `subscription`, `worklist_item` and `worklist_priority`, each limited by a row-level policy to the instances of the subject being erased; `SELECT`, `INSERT` and `DELETE` on `erasure_request`; `SELECT`, `INSERT` and `UPDATE` of the decision on `erasure_candidate`; `INSERT` on `history`; `SELECT` on `safe_mode`; `SELECT` and `UPDATE` on `journal_head`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published mark; `SELECT` on `journal_refused`; `EXECUTE` on `pg_control_system()` and `journal_entry_superseded()`; the lookup keys; the key-encryption key, used only by `erasure reconcile`; the privacy journal key; append and read access to the published-head sink, and no delete; and its own CDR client credentials holding only the CDR's existence-check scope |

`ferrotask migrate` runs under the schema owner's credential, which owns
every table, and takes the application journal key for the settings
entries it commits (section 25.11). It holds append and read access to the
sink, and no delete, for the publisher it runs before it exits.

The signer reads `history` because it builds each anchor and each checkpoint
from the chain rows, and because the row-level policy checks its inserts
against them. It reads `approval`, `automation_grant`, `deployment`,
`halt`, `setting` and `user_mapping` because the state checkpoint restates
every row of them in force, and it writes none of them. The application, privacy and signer roles read and update
`journal_head`, insert into `journal_outbox`, read `safe_mode` and execute
`pg_control_system()` because each commits journal entries and runs the
check below; none reads another role's tables for it. Each reads the
outbox, sets its published mark and appends to the sink because each runs
the publisher below. The signer inserts
into `safe_mode` because a restore epoch and a fork record enter safe mode
(below), and sets the superseded mark because it resolves a fork. The retention role reads `history_anchor` because its delete
policy tests each row against an anchor.

**Segments and signed anchors.** History is deleted in whole segments only.
A segment is, for one instance, the contiguous run of its oldest rows whose
events are all past their retention period. The signer writes one
`history_anchor` row per segment before it goes. The row holds the
instance, the range of sequence numbers, the chain hash of the last row in
the range (the chain head at the cut) and the time. It also holds an
OpenPGP v6 signature over those fields by the deployment's anchor key, the
composite ML-DSA-65+Ed25519 of RFC 9980 (algorithm ID 30) through
`ferrohealth-openpgp-pq`, with that key's fingerprint and the signature's
algorithm id (section 26). Every other signature of this section, on a
checkpoint, a restore epoch, a lost-instance record, a journal entry or a
fork record, is made the same way.

A row-level security policy, written by the migrations, limits the
retention role's `DELETE` to rows that meet three conditions:

- a signed anchor covers the row;
- its events are past the configured retention;
- the anchor's range starts at the instance's oldest remaining row, so
  deletion runs oldest first and never opens a gap.

The same policy's check on `INSERT` holds the signer to segments that meet
those conditions. A verifier starts the remaining chain from the newest
anchor and checks its signature, so the chain still verifies after a purge.
A deletion without an anchor, or one that does not match the anchor's
range, is detected. A compromised retention credential can delete only what
a valid anchor already covers, and a compromised signer can delete nothing.
Retired anchor keys stay for verification only (section 25.9).

**Published chain heads.** On each anchor, and at a configured interval
(hourly by default), the signer writes one `head_checkpoint`. It lists every
active chain's head (instance, sequence number, chain hash), sorted by
instance id, and the Merkle root over that list (SHA-256, RFC 6962 §2.1
tree hashing). The signer signs the root, the time, the leaf count and the
previous checkpoint's root, and publishes that signed aggregate head, one
per interval and not one per instance. The leaves stay in the store. A
leaf's bytes are the 16 bytes of the instance id, the sequence number as
eight big-endian bytes and the 32 bytes of the chain hash. The signed
fields of an anchor and of a checkpoint are one JSON object each, with
every hash in lower-case hexadecimal and every time in microseconds since
the Unix epoch. The signer commits a checkpoint, appends it to the sink
under the sink lock, and only then sets its published mark, once; a run
that cannot reach the sink leaves the checkpoint unpublished, and the next
run publishes it first. FerroTASK's own design.

The destination is a configured append-only sink outside the store: a file
on a file system that enforces append-only (for example `chattr +a` on
Linux), or an object store with object lock in compliance mode, written in
segments that expire with the sink's retention (below). The audit
lane of section 11.5 is no checkpoint sink: `ehds-logging` writes access
records and nothing else. A verifier checks the latest published root
against the stored leaves, and each leaf against the chain row at its
sequence number. Rows deleted from the newest end of a chain then fail the
leaf check, and a changed leaf list fails the root. Rows newer than the
latest checkpoint are covered at the next one, so the interval is the
detection window.

**The control-plane journal.** The same sink holds a journal of every
control-plane change (8.1). Each entry type is accepted only under the
journal key of the role allowed to make it:

| Role and key | Entry types |
|---|---|
| application | each artefact upload, with its canonical bytes and the hashes of the OPTs it compiled against; each approval and retirement; each grant enabled or withdrawn; each halt and its release, the global halt included; safe mode entered and its lift; each `deployment` change; each `user_mapping` proposal and approval; each runtime setting's proposal, approval, refusal and withdrawal, and each settings migration (25.11); each erasure request from a CDR `erase` event; each `worklist_priority` reset, pin clear, contest and reviewer's outcome, and each reviewer's outcome on a contested score |
| privacy | each privacy-role erasure request; each confirmation and dismissal of a candidate; the completion of `erasure replay` |
| signer | each restore epoch, which enters safe mode when it is not yet set, and its lost-instance record (below); each fork record of `journal resolve-fork` (below); each segment anchor and the state checkpoint after it (below) |

The three journal keys are ML-DSA-65+Ed25519 keys (RFC 9980 algorithm ID
30, section 26) distinct from each other and from the anchor key. A replay refuses an entry signed under any other role's
key, applies nothing from it and lists it in the restore report, so a
compromised privacy credential cannot inject a grant, an approval or a
halt release. An entry carries no EHR-derived value: no EHR id, no HMAC or
other digest of one and no clinical value. An entry about an erasure (a
request, a candidate's confirmation or dismissal) names the EHR's random
`subject_key` id, which resolves to nothing once the key is destroyed. A
replayed erasure entry whose key id the restored store does not hold is
listed in the restore report, so the privacy role can make the request
again by EHR id. The identities of the people who act (uploaders,
approvers, proposers, the clinicians of a `user_mapping` entry) stay in
their entries, since accountability for a control-plane change needs
them, and they are kept for the sink's retention period only (below). A contest entry carries the statement as ciphertext under the
EHR's key (below), so an erasure shreds it in the journal too.

**The outbox.** Every control-plane change, in every role and on every
replica, is one PostgreSQL transaction that writes the row change, a
`journal_outbox` row and the new `journal_head`. The outbox row carries the
next sequence number, the previous entry's hash, the store's cluster
identity and the entry, signed with the acting role's own journal key
inside that role's process before the commit. The sequence comes from one
transaction-level advisory lock (`pg_advisory_xact_lock`), taken before the
transaction reads `journal_head`. That lock is the sequence allocator and
nothing else, and the commit releases it. Sequence numbers are therefore
gap-free, and journal order is commit order. A transaction that fails
leaves no row and no entry, and a failed outbox write refuses the change.
The cluster identity is the `system_identifier` of `pg_control_system()`
and the timeline of the current WAL file
(`pg_split_walfile_name(pg_walfile_name(pg_current_wal_lsn()))`).

**The publisher.** Every server replica runs a publisher. It takes a
second advisory lock, the sink lock, so one replica appends at a time. It
reads the unpublished outbox rows in sequence order, appends each to the
sink and marks it published. It runs right after each control-plane commit
on its replica and every 2 seconds (the `publish_interval` of the `journal`
runtime setting, section 25.11). The sink
therefore holds only committed changes, and while a server runs and the
sink can be written it lags the store by at most that interval. Before
each append the publisher compares the row with the sink entry at the
row's own sequence:

- no entry at that sequence: the normal case. The publisher appends the
  row when the sink's entry one sequence below has the hash the row names
  as its previous; when it does not, the row is a fork (below);
- the same entry: an earlier publish ended before its mark, or a restore
  lost the mark, so the publisher marks the row and appends nothing;
- a different entry at that sequence: a fork (below).

A store restored to a point between a commit and its mark, or a standby
that lags by the mark, therefore holds rows the sink already has; the
publisher marks them one by one and moves on, so a restore that loses
published marks never wedges it. An entry that enters safe mode is
allocated above the sink's highest and names that entry's hash as its
previous, so it appends once the rows below it are marked. A replayed
change (section 25.1) is applied under its original sequence and its row
written already marked; it never writes a new journal entry, so the sink
holds each change once.

Every CLI that writes a control-plane change (`restore-anchor`,
`restore-anchor --lost-instances`, `journal resolve-fork` and the segment
anchor of `anchor sign`, the erasure commands, `keys rotate-lookup` and
`migrate`) commits its entry through the outbox and runs the
publisher before it exits, under the same sink lock. In sequence order that
publishes every unpublished row up to its own, other roles' rows included,
each already signed, so the loss bound holds while no server runs. While
the sink cannot be written, the server retries, reports the backlog in its
health document and refuses every control-plane change except a halt and a
safe mode entry, and a CLI refuses the same changes before it commits. A
command whose append fails after its commit exits with a typed error naming
its unpublished row, which the next publisher run appends. A CDR `erase`
event the feed reader reads during the outage goes to `erase_event_pending`
(8.1), which is no control-plane change, and the reader moves its position
past it and keeps going, so later clinical triggers are not held behind it.
Once the sink can be written, the server journals each pending event's
erasure request in feed order and deletes its pending row in the same
transaction. The unpublished backlog therefore stays within one interval
plus the halts made during the outage. No entry reaches the sink without
its store commit, so the journal has no orphan and needs no void. FerroTASK's own
design.

**Sink retention.** The sink holds personal data: the identities of the
people who act, in the journal entries, and the clinicians and CDR
subjects of the `user_mapping` entries (GDPR Art 4(1)). It holds no
EHR-derived value (above). Recovery needs only the entries above a
restored `journal_head` inside the backup horizon (section 25.1) and the
newest published heads, and accountability for a control-plane change
needs its entry, or a signed checkpoint that restates it, as long as the
change is in force. **Decision:**

the sink keeps each entry and each published head for the default history
period of the `retention` runtime setting, three years by default with the
same floor (section 8.1), and then deletes it. No specification governs
this: FerroTASK's own design under GDPR Art 5(1)(e).

- **Segments.** The sink is written in segments, one per
  `segment_interval` of the `journal` runtime setting (a calendar month by
  default). When the interval turns, `ferrotask anchor sign` commits a
  segment anchor through the outbox under the signer journal key,
  allocated in sequence like any entry. The publisher appends each row to
  the newest segment, and an anchor opens a new one. The anchor names the
  previous segment's sequence range, the hash of its last entry and the
  root of the newest published checkpoint, signed as every record of this
  section is.
- **State checkpoints.** Before a segment expires, the live control-plane
  state is written as a fresh signed checkpoint entry in the current
  segment: every approval, grant, deployment, halt, setting and
  `user_mapping` row in force, each with the sequence number of the entry
  that set it. `ferrotask anchor sign` commits it through the outbox under
  the signer journal key right after each segment anchor, so the newest
  segments always hold the current state and expiry never loses an entry
  that is still in force.
- **Expiry.** On an object store, every object of a segment is written
  with an object-lock retain-until date of the segment's opening time plus
  one segment interval plus the period, so every entry in it is kept at
  least the period, and a lifecycle rule deletes it once that date passes.
  Compliance mode lets no one delete it earlier. On a file system, each
  segment is one file, append-only while it is the newest (`chattr +a`)
  and immutable once closed (`chattr +i`), and the deployment's host job
  deletes a closed file whole once its newest entry is past the period.
  That deletion needs `CAP_LINUX_IMMUTABLE` on the host, which no FerroTASK
  role holds, and the deployment guide ships the job.
- **Verification.** Segments expire oldest first, since their dates follow
  their order. A verifier starts the journal chain and the head chain at
  the anchor that opens the oldest remaining segment and checks its
  signature, so the chains still verify after a segment goes. A segment
  missing out of order, or a remaining chain with no covering anchor,
  fails verification. The server's health document names the oldest
  remaining segment.
- **Changing the period.** A changed period applies to segments opened
  after the change, since a compliance lock cannot be shortened. The
  settings validation refuses a history period shorter than the backup
  horizon.

**A journal fork.** At a fork the replica enters safe mode (below), and
the publisher stops at the forked row, so no later row publishes. A fork
is never resolved automatically. It comes from a second writer, such as an
old primary left unfenced after a failover (section 25.1), or from a
compromised appender. After a human review of the store's rows and the
sink's entries from the fork point, the signer role runs `ferrotask
journal resolve-fork`:

- the signed out-of-store sink is authoritative. The command writes a
  `safe_mode` row whose replay window runs from the entry below the fork
  point to the sink's highest, so the server replays the sink's entries
  that the store lacks as step 2 of section 25.1 does, and `journal_head`
  takes the sink's highest entry;
- the store's forked row and every later unpublished row are marked
  superseded with the id of this fork record, each logged with its
  sequence, role and entry type. A row
  of a control-plane table that names a superseded entry no longer takes
  effect, and the publisher skips every superseded row. The sink's entry
  replayed at a superseded row's sequence is a row of its own beside it,
  under the outbox key of section 8.1, and a later fork that supersedes
  that row adds no duplicate key, since its own fork record id tells the
  two superseded rows apart;
- the command signs a fork record under the signer journal key, listing
  every superseded entry, and publishes it to the sink, allocated above
  the sink's highest. A superseded entry that entered safe mode is not
  needed: the fork record enters safe mode when the sink does not yet
  record it, as a restore epoch does.

The operator re-applies through the normal API any superseded change that
is still wanted, and the privacy role makes a superseded erasure request
again before the lift, as the restore report lists it. The publisher then
resumes, and the lift can be published. FerroTASK's own design.

**The check.** At every start, on every scheduler tick, and in the
transaction of every acting request (an evaluation, a timer claim, a
commit, an A2b application, a control-plane change, and each privacy or
signer command), the role compares two things:

- the store's current cluster identity with the identity `journal_head`
  recorded at the last control-plane commit;
- the store's `journal_head` with the sink's highest sequence. The start
  and the tick read the sink. A request compares with the highest sequence
  its replica last read, which the publisher and the tick refresh; the
  sink only grows, so a stale value never finds a false difference.

The start and the tick also check that the store holds every chain head of
the newest published checkpoint. The check reads the sink's highest
sequence first and `journal_head` after it, in a statement of its own, so
a change published between the two is already visible in the store and
never looks lost; it takes no lock. The same identity, with the
store at or ahead of the sink and no published head missing, means no
change was lost. Any difference is a restore:

- a new timeline: a point-in-time recovery, or the promotion of a standby,
  even after lossless synchronous replication;
- a new cluster, which a dump and restore into another cluster also gives;
- a store behind the sink, or a published head the store lacks: a
  file-system snapshot or a base backup recovered without archive
  recovery, which keep the identity.

The replica that finds a difference enters safe mode at once. From that
moment it refuses every acting request, and it commits a "safe mode
entered" entry with the `safe_mode` row, retrying until the row commits.
Every other replica reads the row in the transaction of its next acting
request and follows at its next tick at the latest. An entry that enters
safe mode, the server's or a restore epoch's, is allocated after the
higher of `journal_head` and the sink's highest sequence, read under the
allocator lock, and the `safe_mode` row records both as the replay window
of section 25.1. An automatic failover therefore lands in safe mode, and
stays there until an operator runs `restore-anchor` after the fact and
lifts safe mode (section 25.1). That is conservative by design, even for a
lossless synchronous failover: a false restore costs only a human lift. A
privacy or signer command that finds a restore, other than
`restore-anchor`, refuses to run until safe mode is set, and runs only its own recovery step until step 2 of
section 25.1 has replayed the journal. The one case the comparison cannot
see, a snapshot that kept the identity and left nothing behind the sink or
the published heads, is closed by the procedure: after every restore the
operator runs `restore-anchor` before the server serves, and its entry
enters safe mode. FerroTASK's own design.

**What a restore can lose.** A store restored behind the sink lacks only
committed changes, each of them in the sink, and section 25.1 replays
every sink entry above the store's `journal_head`. A change committed on
the lost store and not yet published when the store was lost is in
neither, and is gone: at most one publish interval of changes while a
server runs (a CLI publishes its own change before it exits), plus the
halts made while the sink could not be written. Safe mode covers that
window. Its global halt holds wherever a halt was lost, A2b stays
suspended, and the restore report states the window, from the newest
published entry to the loss. A lost approval, grant, upload or mapping
change is made again; a lost withdrawal or retirement is held by the
global halt until the operator makes it again before the lift. A CDR
`erase` event parked in `erase_event_pending` during a sink outage is in
neither the sink nor the journal. The reference CDR serves a feed read
from a named position (`?after=`, section 9.3), so the restored
`feed_position` lies below the event and the feed serves it again, and it
is not lost. On a CDR without a positioned feed, a store lost during a sink
outage loses that event until a reconciliation or a privacy-role request
finds the EHR again, so a production deployment needs a CDR with a
positioned feed (section 25.1).

**Restore epochs.** A point-in-time restore (section 25.1) brings back
chains whose heads lie behind the last published checkpoint, and new rows
then fork them. After the restore, the signer runs `ferrotask
restore-anchor`: before the server serves, or, when a running server found
the restore itself, once that server is in safe mode (section 25.1). Its
journal entry commits through the outbox like any other. Run before the
server, the entry enters safe mode as the server's would, with the same
allocation and replay window, so the server starts in safe mode even after
a snapshot that kept the cluster identity and left nothing behind the
sink. It reads the published-head sink, which is why
the signer holds read access to it, and finds two heads there: the last
checkpoint at or before the restore point, and the newest published head of
any kind. It then writes and publishes a signed `restore_epoch` with these
fields:

- the restore point;
- the Merkle root of the restored heads;
- the last published checkpoint the restore falls behind;
- every checkpoint published after that one, which the epoch supersedes;
- the previous head, the root of the newest published head, which the
  epoch chains to as a checkpoint chains to its predecessor;
- the lost window, from the restore point to the time of the restore.

Once the reconciliation of section 25.1 has found the lost instances, the
signer runs `ferrotask restore-anchor --lost-instances`. It appends a second
signed `restore_epoch` record that lists them by instance id, whose previous
head is the epoch's root. The published heads therefore
stay one chain: the checkpoints of the lost window, then the epoch that
supersedes them and its lost-instance record, then the first checkpoint
after the restore, whose previous root is the last of those. Verification accepts
a chain that falls behind or forks from a published checkpoint only at a
signed restore epoch that names that checkpoint and whose restored root
matches the restored heads. A checkpoint in a superseded window verifies as
published but is no longer compared with the store. Any other fork is
tampering. The history and decision records of the lost window are gone.
The explanation endpoint answers a decision id from that window with
"record lost in restore at T" (section 11.4). The audit lane keeps the
access records of that window, since a restore of the store does not roll
them back.

**Pseudonymised subject identifiers under a separate key.** Every
identifier that resolves to the subject (8.1) is stored encrypted under
that EHR's own key from `subject_key` (AES-256-GCM, a fresh 256-bit key per
EHR on first use, each sealed value naming its algorithm, section 26). The
key row is found by an HMAC of the EHR id under the lookup key, a
deployment secret, and records that lookup key's id. Before it
creates a row, the application role opens a short transaction of its
own, before the evaluation's CDR calls. In it the role takes the
subject-key lock in shared mode (`pg_advisory_xact_lock_shared`), reads
the current lookup key id from the `lookup_key` row, and takes a
per-subject advisory lock keyed by the first 64 bits of the EHR id's HMAC
under that key. It then searches under every retained lookup key, so one
EHR never gets two rows across key versions, and two evaluations of one
new EHR on two replicas create one row. A lookup-key rotation takes the
subject-key lock in exclusive mode (section 25.9), so the current key
never changes under an insert; a replica that does not hold the named key
refuses with a typed error. Two EHRs whose lock keys collide only wait for
each other. FerroTASK's own design. The row also holds
the EHR id encrypted under its own key. Every other row names the key by
its random key id.

The per-EHR keys are stored wrapped under a key-encryption key that is
never in the database or its backups. FerroTASK takes it through
`ferrohealth-secret`, as a `_file` secret or an environment value, so the
additional information that attributes the data "is kept separately", as
GDPR Art 4(5) requires. `ferrohealth-secret` has no KMS support today.
Holding the key in a KMS and wrapping there is FerroSYS #622, and FerroTASK
takes it when it ships (section 24.5). Reading the database, or a backup of
it, gives ciphertext and wrapped keys only. The hash chain is computed over
the stored ciphertext. A sealed value is the 12-byte nonce, the ciphertext
and the 16-byte tag, and its additional data is the key id and the
`table.column` the value belongs in, so a value moved to another row or
column does not open; a wrapped key is bound to its key id the same way.
The key-encryption key and the lookup keys are written as 64 hexadecimal
digits. The explanation endpoint (section 11.4) decrypts
with the EHR's key under the caller's access.

**Erasure (GDPR Art 17).** The privacy role runs every erasure. Each run is
logged in the history and through the audit lane. An erasure takes the EHR
id and decrypts nothing: it computes the id's HMAC under every retained
lookup key, finds the `subject_key` row by those indexes, and finds the
instances by the row's key id. A run that finds no row reports the typed
outcome `no_subject_key`, never a success. An erasure is queued only
by an explicit signal, and there are two:

- **A privacy-role request.** The controller's privacy officer runs
  `ferrotask erasure run --ehr <id>` for a controller's Art 17 request.
  Whether an exception of Art 17(3) applies, for example a legal obligation
  to keep the record (Art 17(3)(b)), is the controller's call, made before
  the run.
- **An erasure event on the CDR's change feed.** The reference CDR writes
  one `erase` event per EHR it deletes, in the deleting transaction, and
  carries it on the clinical domain of its feed (FerroEHR
  `app/ferroehr/src/service/admin/delete.rs`, `write_erase_tombstones`,
  which grounds it in GDPR Art 19; `app/ferroehr/src/extensions/outbox/mod.rs`,
  `OutboxDomain::Clinical`). FerroTASK's feed reader (section 9.3) finds
  the event's `subject_key` row by the EHR id's HMAC under every retained
  lookup key and turns the event into an `erasure_request` row naming that
  row's random key id. An event for an EHR with no key row has nothing to
  erase and queues nothing. `ferrotask erasure run --pending`, the privacy
  role's scheduled job, then
  drains the queue with the same erasure. ITS-REST 1.1.0 has no EHR
  deletion at all, and the CDR's delete is its own admin extension.

A `404` never queues an erasure, and it never raises a candidate. A CDR
answers `404` for an unknown EHR and for an EHDS Art 8 restriction or an
opt-out alike, with nothing in the body that tells them apart (FerroEHR
`app/ferroehr-rest/src/extensions/access/ehr_access.rs`). FerroTASK
therefore reconciles through a CDR existence check that tells a deleted EHR
from a restricted one. On the reference CDR that is
`GET /extensions/v1/admin/ehr-existence?ehr_id=…`, 1 to 100 ids a call,
which answers per id `exists`, `deleted` (with `deleted_at` and
`audit_reference`, the request id the deletion's access records carry) or
`unknown`; a restricted EHR answers `exists`, and no answer names a
restriction (FerroEHR `app/ferroehr-rest/src/api/admin/existence.rs`). The
reconciliation is the privacy role's daily job, `ferrotask erasure
reconcile`:

- It runs under the privacy role's own CDR client identity, never under the
  service identity of section 9.5. That identity takes a client-credentials
  token through `ferrohealth-smart`, authenticated by `private_key_jwt`, and
  holds only the CDR's dedicated existence-check scope,
  `__ferroehr.ehr_existence`, which reaches no other route. Under
  `[authz.rbac]` it also holds the CDR's admin role, as every `/admin`
  route asks. On a CDR with an assurance minimum it is listed in
  `[[authz.strong_clients]]` (section 11.3).
- It needs EHR ids, which the store holds only encrypted. `erasure
  reconcile` is the one privacy job that uses the key-encryption key. For
  each `subject_key` row it unwraps the per-EHR key and decrypts the EHR id
  the row holds, so a key made only by a CDS Hooks or API evaluation, with
  no `plan_instance`, is reconciled too. It logs each unwrap in the
  history. The id goes only to the existence check. The privacy role still
  cannot sign, delete history or write the application's tables, so the
  four roles stay separate.
- For each EHR with a key, a `deleted` or `unknown` answer writes an
  `erasure_candidate` row with that status. The instances keep running, and
  nothing is erased. An `exists` answer raises nothing.
- A dismissed candidate is never raised again for the same status. Only a
  change of status raises it anew: `unknown` turning `deleted`, or an EHR
  that answered `exists` and then `deleted` again.
- Any failure of the check is retried and raises nothing.

**What the privacy role sees before deciding.** For each candidate:

- the existence status, and the CDR's deletion time and audit reference
  where it gave them;
- when the check ran, and whether a feed `erase` event for that EHR was
  received;
- the number of FerroTASK instances linked to the key, running and
  finished, with their artefacts and states.

No clinical value is shown. The privacy role confirms with
`ferrotask erasure confirm --cdr-reference <ref>`, which queues the erasure
and records the reference, or dismisses with `ferrotask erasure dismiss
--reason`. Both are logged in the history and through the audit lane.

**A CDR without the check.** ITS-REST 1.1.0 has no existence check. On a
CDR that offers none, `erasure reconcile` raises no candidates at all, and
erasure comes only from the feed `erase` event or a privacy-role request.
On a CDR with neither a feed nor the check, every erasure is a
privacy-role request.

One erasure abandons the subject's running instances with a history
record. It deletes the operational rows (`task_state`, `timer`,
`commit_point`, `subscription`, `worklist_item`, `worklist_priority`) of
every instance of that EHR, finished ones included, and destroys the EHR's `subject_key` row (crypto-shredding).
The history keeps its rows, so every chain still verifies. What remains in
FerroTASK's store is:

- ciphertext under a destroyed key (the identifiers, the `plan_instance`
  link to the EHR, the opt-in value snapshots);
- keyed digests of values with no subject;
- random key and instance ids that resolve to nothing in the store.

The erasure record names only the destroyed key's random id. It opens a
history chain of its own whose instance id is that key id, so a key made
only by a CDS Hooks or API evaluation, with no instance, has its erasure
recorded too, and the id resolves to nothing. The privacy role reads none
of the operational tables, so its deletes carry no condition of their own
and the row-level policies alone hold them to the erased subject.
FerroTASK's own design.

**What FerroTASK's erasure does not reach.** Each entry FerroTASK committed
carries the instance id in its `ENTRY.workflow_id` (section 9.4). That entry
is the CDR's record, and while the CDR keeps it, the instance id still links
to the EHR there. The CDR's own erasure removes that link. FerroTASK never
updates or deletes a committed entry (the never-list, section 10.4).

**Backups.** A backup taken before an erasure still holds the wrapped key
(section 25.1). The key-encryption key is outside the backup, but a backup
together with it could still decrypt. An erasure is therefore complete in
FerroTASK's store when the oldest backup that holds the wrapped key
expires. The backup horizon is recorded in the `retention` runtime setting
(section 25.11) and defaults to 35 days, so
by default that is 35 days after the run. A restore within that horizon
replays the erasures made after the restore point before the server leaves
safe mode (section 25.1). For a CDR `erase` event parked in
`erase_event_pending` during a sink outage, that holds only on a CDR with a
positioned feed, as "What a restore can lose" above and section 25.1 say.

## 9. The CDR

### 9.1 One port

Every read and every commit goes through one port, a trait in the engine
core:

- resolve a subject to an EHR id (`GET /ehr?subject_id&subject_namespace`);
- run an AQL query, ad hoc or stored (`POST /query/aql`,
  `POST /query/{qualified_query_name}`);
- read a composition at a version (`GET /ehr/{ehr_id}/composition/...`);
- fetch an OPT (`GET /definition/template/adl1.4/{id}`,
  `GET /definition/template/adl2/{id}`);
- commit a contribution (`POST /ehr/{ehr_id}/contribution`).

The production adapter is the generated ITS-REST 1.1.0 client of
`openehr-its` (`rest-client`). The testkit's adapter answers from fixture
files with no server, so the GDL2 and TP corpora run in unit-test time. The
shape follows the CQF clinical-reasoning engine's single repository port,
which tests domain logic with in-memory repositories.

Every call carries the identity it acts for (9.5). Every failure (a refusal,
a timeout, a `4xx`) is a typed error with the upstream status, the typed
refusal class and the request id, never an empty result: an AQL failure is
not "no data". The adapter reads the CDR's error body only to choose the
typed class, then discards it. The body is never stored, logged or shown,
since a CDR's error body can carry an EHR id or a clinical value (FerroEHR's
`ehr_not_found` names the EHR, and an `openehr-sdt` validation message
quotes the value it refused). An operator follows the request id in the
CDR's own logs. The terminology port (section 5.4) treats the terminology
server's error bodies the same way. FerroTASK's own design.

**One exception: a `404` for the EHR during an evaluation means its inputs
are absent.** A `404` on subject resolution (`GET /ehr?subject_id`) or on a
read of the evaluated EHR's data covers both an EHR that does not exist and
an EHDS Art 8 restriction or opt-out. The reference CDR makes the two
indistinguishable on purpose (FerroEHR
`app/ferroehr-rest/src/extensions/access/ehr_access.rs`). The evaluation
then proceeds with those inputs absent (section 6.3) and completes. It is
never a `500`, and the trace says "not available" without saying why. Every
other `4xx` stays a typed error. FerroTASK's own design under EHDS Art 8.

### 9.2 Input bindings over AQL

A GDL2 `INPUT` binding (archetype, optional template, element paths,
predicates) compiles at load into one AQL query per binding, parameterised
by EHR id, selecting the composition version uid and the bound paths. The
query is built as an `openehr-query` syntax tree and printed by its
canonical printer with no string joining, and a stored query a deployment
registers is parsed by the same crate before FerroTASK relies on its select
clause. Predicates on paths compile into the `WHERE` clause; `max` and
`min` predicates compile into `ORDER BY` with the tie-break of 6.4. An
`is_a` predicate is never compiled into AQL: the query selects the
element it tests, coded or not, the engine tests each entry after the read (5.4), and
`max` or `min` then picks among the entries the test kept. TP
`QUERY_CALL`s run only stored queries, registered on the CDR through
`PUT /definition/query/...`: a `query_id` names one a deployment
registered, and a `query_text` is parsed with `openehr-query` at load and
registered as a stored query when the artefact is deployed (section 7.6,
#314). FerroTASK's own design (GDL2 §1.7 makes bindings "agnostic to EHR
data models" and names no query form).

### 9.3 Change detection

ITS-REST 1.1.0 defines no subscription or change feed. **Decision:** FerroTASK
reads the reference CDR's change feed where the deployment has one, and polls
with AQL where it does not. The change feed is the reference CDR's own design:
a `read_change_feed` grant names a reader whose cursor moves over the CDR's
event outbox. FerroTASK's adapter is labelled as an extension. AQL polling
over `commit_audit/time_committed` is the portable baseline every ITS-REST
CDR supports. A change event names an EHR and a composition; the
scheduler re-evaluates the subscriptions whose bindings it can affect. Our
own design, the same split FerroBRIDGE's ETL makes between its batch path
and its change-feed adapter.

**What the feed needs on the CDR.** The feed reader reads under FerroTASK's
service identity. On the reference CDR that identity's `AGENT`, which the
CDR finds by its issuer and client id, holds a `read_change_feed` grant
naming the reader, and `[authz.grants] allowed`
admits `read_change_feed`. Both feed routes
(`/extensions/v1/admin/outbox/{reader}` and its `ack`) need the scope
`__ferroehr.outbox`, which the product scope does not reach. With
`[authz.rbac]` on, the identity also needs the CDR's admin role, as every
`/admin` route does (FerroEHR book, `beyond-core/outbox-feed.md`).
FerroTASK reads and acknowledges both feed domains, since a reader that
never reads one holds that outbox's prune back. The party domain is
acknowledged without action.

**Withheld events.** The CDR withholds from the feed the events of an EHR
the evaluator does not let that reader read (FerroEHR
`app/ferroehr/src/extensions/outbox/judge.rs`). It writes no event at all
for a commit to an EHR under a GDPR Art 18 or Art 21(6) mark. The reference
CDR binds FerroTASK's service identity by every restriction on the EHR
(section 11.3), so the restricted data stays absent to it on the feed and
on every read, and a replay from a position is judged as any read, so a
withheld event stays withheld. The evaluation runs with those inputs
absent. A binding reads the EHR's whole state, so the EHR's next event or
timer re-evaluates over everything FerroTASK may then see. FerroTASK is
never told that a restriction was lifted.

**Deletions.** An EHR the CDR deleted reaches FerroTASK by the feed's
`erase` event, which queues an erasure (during a sink outage, once the
sink can be written, section 8.5), or as a candidate from the
reconciliation of section 8.5, which the privacy role confirms or
dismisses. The reference CDR serves the erasure tombstone to every reader a
grant names, whatever the erased EHR's settings were, as GDPR Art 19 asks
(FerroEHR `app/ferroehr-rest/src/api/admin/outbox.rs`). It is the only
event served regardless of a restriction. AQL polling over `commit_audit`
sees no deletion.

**FerroTASK's own position.** The CDR keeps a cursor per reader, moved only
by an acknowledgement, and serves the events after it. FerroTASK never
treats that cursor as its position. It stores its own in `feed_position`
(section 8.1), per feed domain, and moves it in the same transaction as the
effects of the events up to it. It acknowledges only events it has
processed. The CDR prunes a row once it is older than
`[record.change_feed] retention` and at or below every reader's cursor;
the reference CDR's default is `42d`, chosen to cover a 35-day backup
horizon plus the reader's lag and the time a restore takes. FerroTASK
cannot read that setting, so the deployment guide states it as a
deployment requirement: the retention is at least the store's backup
horizon (35 days by default, section 25.1) plus a week. Under that
requirement an acknowledgement never lets the CDR prune a row a restore
could need.

**After a restore.** FerroTASK's restored position lies below the CDR's
cursor. It reads with `GET
/extensions/v1/admin/outbox/{reader}?after=<seq>`, which serves the
retained events after that position, below the cursor included, and moves
no cursor. Before the replay it records as the acknowledgement floor the
first `seq` a read without `after` serves, which lies above the cursor
(while that read serves nothing, the first `seq` it serves later), and it
acknowledges nothing until its position reaches that floor. Every
acknowledgement is therefore at or above the cursor, so the `409` the CDR
answers to an acknowledgement below its cursor never occurs. A position
below the pruned horizon answers `410`, naming the highest pruned `seq` and
the oldest retained one. FerroTASK then runs the full AQL reconciliation of
section 25.1 from its position's time, and reports the gap in the health
document and to the operator. FerroTASK's own design.

### 9.4 Commit points

Results go to the CDR at named points:

- a task's capture data set at its `DATASET_COMMIT_GROUP` completion step
  (TP §6.6.3);
- a performed task's entries;
- a GDL2 output the automation policy lets through;
- a plan's termination record where the artefact asks for one.

Only the engine's own
commits are stored as commit points (below).

- **What is committed:** standard RM 1.1.0 compositions built from the
  customer's templates; no TP class is committed. A composition is built
  through the template's Web Template with `openehr-sdt` and checked as an
  RM instance before it is sent, so a malformed composition is refused in
  FerroTASK with its path, before the CDR sees it. Each entry carries
  `ENTRY.workflow_id` (an `OBJECT_REF` to the FerroTASK task, namespace
  `ferrotask`) for TP work, which TP §12.2 names for exactly this, and
  `CARE_ENTRY.guideline_id` (an `OBJECT_REF` to the artefact by id and hash)
  for GDL2 outputs. `TASK_EVENT_RECORD.entry_instances` records the
  committed versions forward (TP §12.2).
- **The artefact reference on an `ADMIN_ENTRY`.** In RM 1.1.0
  `guideline_id` is an attribute of `CARE_ENTRY` only; `ADMIN_ENTRY`
  inherits `ENTRY.workflow_id`, which carries the commit key below, and has
  no guideline attribute. **Decision:** for a GDL2 output committed as an
  `ADMIN_ENTRY`, the artefact reference goes in `LOCATABLE.feeder_audit`:
  `originating_system_audit.system_id` is `ferrotask` and
  `originating_system_item_ids` holds one `DV_IDENTIFIER` with issuer
  `ferrotask`, type `gdl2-artefact` and id `<artefact id>::<sha256>`.
  `FEEDER_AUDIT` is the RM's record of where data in an entry came from
  ("the origin of data that have been transformed into openEHR form", RM
  1.1.0 Common IM, `FEEDER_AUDIT`), and a rule output's origin is FerroTASK
  running that artefact. `LOCATABLE.links` was rejected because a `LINK`
  target is a `DV_EHR_URI`, which cannot name an artefact outside the EHR,
  and `ENTRY.other_participations` because a participation names a party,
  never an artefact. FerroTASK's own design.
- **Idempotence:** ITS-REST 1.1.0 defines no idempotency key. Every commit
  puts a deterministic key (instance, task path, commit point name,
  iteration) in the `workflow_id` it commits. For an engine commit, FerroTASK writes the commit
  point's intent with that key and then, before every write, the first
  included, asks the CDR by AQL whether a composition with that key exists.
  A found composition is adopted: its version is recorded as the outcome
  and nothing is written. This holds always, so a commit that a restore
  dropped from the store (section 25.1) is never written twice. A
  performer's commit asks the same question before it writes. No key
  produces two compositions. FerroTASK's own design. The `workflow_id` is part of
  the CDR's record from the moment of commit: it is erased by the CDR's own
  erasure (section 8.5).
- **Who commits.** An A1 `logistics` output, an A2b output, the output of
  a system task and a termination record are the engine's commits, made
  with no person's action. Each is a stored commit point and commits under
  the service identity (9.5). A task's capture data set and a performed
  task's entries are a performer's commits. Each is made only inside that
  performer's own request, under the performer's exchanged token, and is
  never stored for retry. The task's transition is recorded only after the
  CDR accepts the commit. If the commit fails, the performer gets the typed
  error and retries. A performer's commit therefore has no stored commit
  point, no operator retry and no restore re-commit. The halt of section
  25.10 holds only stored points. FerroTASK's own design.
- **Refusal:** a CDR refusal of the composition (a template violation, a
  `409`, a `412`) is a typed failure of the commit point, shown to the
  operator as the CDR status, the typed refusal class and the request id
  (9.1). The error body is discarded once mapped, and the operator follows
  the request id in the CDR's own logs. FerroTASK never reshapes the
  composition to get it accepted.
- **Never an update of someone else's entry:** FerroTASK only creates
  compositions. It never updates or deletes a composition another party
  committed (the never-list, section 10.4).

### 9.5 Identity on every call

A call made for a person carries that person's identity, so the CDR's own
logs and access control see the clinician:

- **An API call.** The caller's token, issued by the CDR's authorisation
  server, is exchanged for a CDR token by OAuth 2.0 Token Exchange (RFC 8693)
  with `ferrohealth-smart`'s onward exchange (`client::onward`), as
  FerroBRIDGE's CDR lane does. FerroSMART's exchange takes only access
  tokens it issued itself, so FerroTASK's API callers must hold tokens from
  the CDR's authorisation server, a deployment constraint (section 11.3).
- **A CDS Hooks call.** The CDS client holds no token for its user, so
  FerroTASK maps the asserted user to a CDR subject and presents a short
  user assertion it signs itself as the RFC 8693 `subject_token`, with no
  `actor_token`. The issued token names the user, its `act` claim names
  FerroTASK, and its scopes are the intersection of the user's own grant
  and FerroTASK's ceiling (section 11.3).
- **A background call with no user.** Timer-driven evaluations, TP
  `STATE_TRIGGER` evaluations, the change-feed reader and every engine
  commit (9.4) run under FerroTASK's service identity: an OAuth 2.0 client-credentials token
  from the CDR's authorisation server, obtained and renewed through
  `ferrohealth-smart`. The identity authenticates by strong client
  authentication: an RFC 7523 `private_key_jwt` assertion
  (`client::assertion`) signed with an ML-DSA-65 key (RFC 9964 §5, section
  26), with a certificate-bound token over mTLS (RFC 8705) where the
  deployment configures it, and never a shared client secret. The
  CDR reads it as a system caller. Section 11.3 says what that identity may
  see, how the CDR's assurance minimum treats it, and what its reads may
  lead to. The erasure reconciliation of section 8.5 runs under the privacy
  role's own CDR client identity, not this one.

A performer's commit names the performer as the committer in
`AUDIT_DETAILS`. Every engine commit runs under the service identity, and
the CDR names that identity's `AGENT` as the committer (FerroEHR
`app/ferroehr-rest/src/extensions/access/authn/party.rs`,
`committer_identity`: a system caller commits as its client's party). No
shared account and no person who did not act is named. A client-credentials
token carries no RFC 8693 `act` claim, so the audit description carries
that chain instead: the decision record id and the artefact hash, and for
an A2b commit the grant id and the approving person. Anyone reading the
record sees that a rule wrote it (section 10.5).

## 10. The automation policy

This section is the owner decision of 2026-12-09 (decision 9) as built. Its
ground has three parts:

- the TP text: "Tasks posted to be done by the system are always advisory"
  (§4.6.5);
- GDPR Art 22: a decision "based solely on automated processing" with legal
  or similarly significant effect is allowed only under Art 22(2). Under
  Art 22(4) it may not rest on health data unless Art 9(2)(a) or (g)
  applies "and suitable measures ... are in place";
- MDR Rules 11 and 22 as MDCG 2019-11 rev.1 explains them.

MDCG's Annex IV classifies software that "adapts treatment of depression
based on diagnostic feedback" in class III under Rule 22. That is the rule
for "Active therapeutic devices with an integrated or incorporated
diagnostic function which significantly determines the patient management"
(§4.2.5). The same software is in class IIa under Rule 11(a) "When a
specialist determines the necessary cognitive therapy based on the
outcome". That example concerns a closed therapeutic loop. An unattended
commit of a derived score is no such loop. What the example shows is that
taking the clinician out of the path can change the class. That is why A2b
needs the grant and the never-list keeps the therapeutic actions out of
every unattended path. How the engine
enforces it is FerroTASK's own design.

### 10.1 The classes

| Class | What | Default |
|---|---|---|
| **A0 bookkeeping** | materialising and activating plans on a person's request, transitions caused by performer input, timers, history, the worklist index | on |
| **A1 logistics** | notifications, reminders, worklist items, scheduling proposals, allocation, branching that only changes which advisory tasks are offered, a resume on a workflow trigger whose every path to its location reads no patient data, which cancels only tasks nobody commenced (section 7.8), `ADMIN_ENTRY` commits of an approved artefact whose output is classified `logistics`, and unattended `SYSTEM_REQUEST` and `EVENT_ACTION.system_call` dispatches of an operation classified `logistics` (section 7.6); triggered by time or a workflow event only, except the built-in internal reads `cdr.aql` and `gdl2.evaluate`, which run on any trigger (below) | on |
| **A2a proposals** | GDL2 outputs as cards and suggestions, proposed orders as drafts awaiting a clinician, proposed task cancellations and branch selections awaiting a performer, tasks made available and plans proposed for activation from patient data, every resume patient data can steer, through its trigger, a condition it traverses or a wait it passes, whatever fires it and of any kind (section 7.8), notifications and reminders triggered by patient data, proposals in the store | on |
| **A2b unattended derived scores and reprioritisation** | exactly the two actions owner decision 9 names: an unattended commit of a computed score (an output classified `score`, committed as `OBSERVATION` or `EVALUATION`), and reprioritising the worklist from patient values (an output classified `worklist_priority`, written to FerroTASK's own worklist and never to the CDR) | off; on only with a grant, the controller's recorded basis and the deployment switch (10.2) |
| **Never** | the list in 10.4, which includes cancelling tasks and branching that removes tasks unattended | refused in the engine |

An action is classified by three facts the engine checks without knowing any
clinical meaning:

- **The action class of each output, declared at upload and confirmed at
  approval.** Neither GDL2 nor TP carries an action class, so the uploader
  declares one per output in the artefact's upload manifest, and the
  non-author clinical approver (10.2) confirms or corrects it. Every output
  archetype or template an artefact can commit or write falls in one closed
  action class: `order`, `order_cancel`, `discharge_transfer` (admission,
  discharge and transfer events), `dose_change`, `score`, `worklist_priority`,
  `observation_note`, `logistics`, `task_cancel` or `other_clinical`. The list
  is closed: a new class is a FerroTASK release, not a configuration value.
  The classification is part of the approval row and lapses with the hash.
  Every external operation an artefact can call carries one of the same
  classes, declared in the `systems` runtime setting and confirmed at
  approval (section 7.6).
- **The RM class it commits.** `INSTRUCTION` and `ACTION` are orders and
  performed care; `OBSERVATION` and `EVALUATION` are derived clinical data;
  `ADMIN_ENTRY` is administrative. The class is read from the artefact's
  output (a GDL2 `OUTPUT` binding's `model_id`, a TP `DEFINED_ACTION.prototype`,
  a capture data set's template) and from the composition at commit. It is
  the second check, run beside the action class and never instead of it.
- **Its trigger.** Every expression's free variables are classified at
  load as patient-derived (populated from the CDR: a GDL2 `INPUT`
  binding, an `EXTERNAL_VARIABLE` with a `QUERY_CALL`, a context
  variable a built-in call binds) or workflow (a timer, a transition,
  plan state). An action that would be A1 but whose trigger reads
  patient data is A2a: it reaches a person as a proposal (a worklist
  item, a notification or a card) and changes nothing until that person
  acts. The same holds for the engine's own moves on patient data.
  Making a task available (`enable` on a precondition or a
  `STATE_TRIGGER` that reads patient data), a resume whose trigger, a
  condition it traverses or a wait it passes reads patient data,
  whatever fires it and whatever its kind and location, since it makes
  tasks available and may cancel some (section 7.8), or activating a
  plan from patient data is a proposal to a human. TP holds that "Tasks
  posted to be done by the system are always advisory" (§4.6.5), and the
  performer still decides whether the work is done. The one exception is
  reprioritising the worklist from patient values, which is A2b, as
  owner decision 9 names it. MDCG 2019-11 rev.1 Annex I f.1 qualifies
  "automatic reprioritisation of the order based on patient data" as
  medical device software. That example is from the laboratory
  information system context of Annex I f.1, and FerroTASK reads it as
  the closest guidance on reprioritising from patient values. A2b
  therefore stays exactly the two actions of the table.

**The built-in internal reads.** The built-in systems `cdr.aql` and
`gdl2.evaluate` (section 7.6) are internal reads. A call to either reads
the CDR or evaluates a guideline inside FerroTASK. It has no external
effect and never commits, and its result only binds the plan's context
variables. The engine calls them automatically on any trigger, patient
data included, and never makes a proposal for one: within A1 they are the
only exception to the trigger rule above. Every context variable a built-in
call binds is patient-derived, so what follows from the result goes
through the normal check where it happens. A task enabled on such a
variable, or a configured operation it fires, is a proposal (A2a), and an
entry committed from it is checked by its action class and RM class at
the commit point (10.3). FerroTASK's own design under owner decision 9.

**Reprioritisation is FerroTASK's own worklist ordering.** TP has no task
priority: PROC Release-1.7.0 defines no priority attribute on any TP class.
**Decision:** reprioritising means setting `worklist_priority`, an integer
FerroTASK attaches to a worklist item (section 7.7). It is on no TP class,
never appears in a TP history record and is never written to the CDR. It
is built from these parts, all FerroTASK's own design:

- **What it attaches to.** A worklist item's key is (plan instance, task
  definition id). An approved GDL2 artefact with an output classified
  `worklist_priority` declares in its upload manifest the items that output
  targets, as one or more (TP plan artefact id, task definition id) pairs.
  The approver confirms the targets with the classes (10.3). A GDL2 `OUTPUT`
  binding names an archetype element (GDL2 §5.2.2.4), so the target
  declaration is what binds the output to the worklist, and the output is
  never committed.
- **Which items get a value.** One evaluation runs for one EHR. Its value
  goes to every open worklist item of that EHR whose plan instance runs a
  targeted plan artefact and whose task definition id is a targeted one.
  No other item gets it.
- **The value.** The output's value must be a `DV_COUNT`, and its
  `magnitude` is the priority. The load refuses any other type, and a
  magnitude outside a signed 32-bit integer is a typed failure of the
  evaluation.
- **Storage.** Each value is a row of its own table, `worklist_priority`
  (section 8.1): the item key, the value, the artefact hash, the decision
  record id and `computed_at`. The table is append only, and the latest row
  per item key is the current value. A clinician's reset and a data
  subject's contest each append a row with no value that pins the item
  (10.2). Those rows, the pin clear and the reviewer's outcome are
  control-plane changes, written to the journal (8.5), so a restore keeps
  them.
- **Rebuilds.** `worklist_item` is rebuilt from runtime state, and a
  rebuild re-attaches to each item the current value from
  `worklist_priority` by item key. A rebuild never recomputes.
- **Recomputation.** The artefact is evaluated again for an EHR only on new
  inputs. One is a change event or a poll that touches one of its bindings
  for that EHR (section 9.3). The other is a new targeted item, whose
  creation is the input that gives it a value. A pinned item is never
  recomputed.
- **Applied at read time only while allowed.** A stored value orders a list
  only while its grant names `worklist_priority` and is enabled, its
  artefact is active and not halted, the deployment switch is on, and the
  CDR declares `ferroehr-restriction-binds-system` (section 11.3). Otherwise the list ignores
  the value and uses the default order below. The check runs on every
  read, so a withdrawal, a halt, a retirement or a lost declaration stops
  the ordering at once.
- **Ordering.** Within one caller's list, items with a value come first,
  higher values first. Items with no value follow them. Ties in either group
  are broken by due time, then creation time, then item key, so the order is
  deterministic.

The value is A2b: off by default, set only under a grant that names
`worklist_priority`, with the controller's basis and the deployment switch
(10.2). Each use writes a decision record and a history record naming the
grant and the item. Without the grant the derived value is shown to the
performer as a proposal (A2a) and the order is left as it was. A performer
may always reorder their own view, and the priority moves no task between
states and assigns no work. The tests of section 16 cover it with and
without each of the five conditions of the read-time check above.

**The never-list fails closed.** An unattended action is allowed only when
every check passes:

- the action class is one the action's automation class permits
  (`logistics` for A1; exactly `score` and `worklist_priority` for A2b,
  neither of which is an external call, so an unattended external call is
  `logistics` or nothing);
- the RM class matches it (`OBSERVATION` or `EVALUATION` for `score`; no RM
  class for `worklist_priority`, which commits nothing);
- the trigger fits the class; a call to a built-in internal read fits
  every trigger (above).

A built-in deny-list of action classes is refused for every unattended
commit whatever the RM class, and for every unattended external call:
`order`, `order_cancel`, `discharge_transfer`, `dose_change` and
`task_cancel`. An output with no classification is treated as
never-allowed for every unattended commit: it can still be proposed (A2a)
or committed by a clinician in one action under their own identity. An
external operation with no declaration cannot be called at all, and an
artefact that names one is refused at load (section 7.6). So an unattended discharge
written as an `ADMIN_ENTRY` is refused by its action class even though its
RM class alone would have passed as A1. FerroTASK's own design.

### 10.2 Turning A2b on

A2b runs only when all three hold:

1. **A grant on the artefact.** An `automation_grant` row keyed on the
   artefact's content hash and the set of OPT hashes it was approved
   against (section 6.8) names the A2b actions it covers. A person
   holding the customer's clinical-approver role who is not the artefact's
   author approves it, with the time, the reason and the customer's risk
   assessment reference. A new key has no grant: any change to the
   artefact, or to an OPT it compiled against, lapses it. A re-approval of
   the artefact after an OPT change never revives the old grant; A2b needs
   a new grant on the new key, decided afresh. FerroTASK's own design. **The author is whoever the artefact names as its author.**
   For GDL2 that is the `description` metadata of `AUTHORED_RESOURCE` (its
   original author and other contributors, GDL2 §2.3 example; `GUIDELINE`
   inherits it, §5.2.2.1). For TP it is the same `AUTHORED_RESOURCE`
   metadata, which `WORK_PLAN` inherits (TP §6.2.5.1). The store refuses an approver whose
   identity matches any of them, as recorded in the artefact as uploaded;
   an artefact that names no author cannot be granted. The
   uploader is recorded too and may be a different person from both; an
   approver equal to the uploader is refused as well, so one person never
   uploads and grants alone. Matching a token subject to an author named in
   free text uses a deployment table of author identities, FerroTASK's own design.
2. **The controller's recorded basis.** GDPR Art 22 allows a solely
   automated decision with legal or similarly significant effect only under
   Art 22(2), and Art 22(4) adds that one resting on health data needs "point
   (a) or (g) of Article 9(2)" and "suitable measures". A clinical grant is a
   safety control and no legal basis. The grant row therefore carries four
   facts the controller records. The first is the Art 22(2) ground: (a), a
   contract between the data subject and the controller, (b), Union or
   Member State law that lays down suitable measures, or (c), the data
   subject's explicit consent. The second is the Art 9(2) ground, (a) or
   (g), which Art 22(4) requires with any of the three. A contract ground
   therefore stands only with Art 9(2)(a) explicit consent or the
   Art 9(2)(g) substantial public interest. The third is a reference to the
   suitable measures, and the fourth a reference to the controller's Art 35
   assessment. Art 35(1) requires an impact assessment where processing "is
   likely to result in a high risk to the rights and freedoms of natural
   persons". Art 35(3)(a) names automated decisions with legal or similarly
   significant effect among the cases. Whether this processing needs one is
   the controller's finding, and FerroTASK records the reference to it. The engine refuses to enable a grant that lacks any of
   them. FerroTASK checks that the basis is
   recorded and keeps it with every use; it does not judge whether the basis
   holds, which is the controller's responsibility.
3. **The deployment switch.** `unattended_clinical` is `true` in the
   `automation` runtime setting (section 25.11); the default is `false`.
   Turning it on is a clinical-safety change that a clinical approver who
   is not its proposer approves, and turning it off takes effect on one
   person's act.

Cadasto never sets a grant, and no artefact ships with one. Every use of a
grant writes a history record naming it.

**The safeguards of Art 22(3).** They apply where the ground is
Art 22(2)(a) or (c). There the controller "shall implement suitable measures ..., at least the right
to obtain human intervention on the part of the controller, to express his
or her point of view and to contest the decision" (Art 22(3)). The measures
are the controller's. FerroTASK gives each one a hook for every A2b output,
and offers the same hooks under a ground (b):

- **Human intervention.** A clinician can override every A2b output. A
  committed score is superseded by an entry the clinician commits under
  their own identity, which FerroTASK never overwrites (10.4). A
  `worklist_priority` is reset by a clinician through the worklist API. The
  reset pins the item: no recomputation sets a value again until a
  clinician clears the pin through the same API. Setting and clearing a pin
  each write a history record. The approver can withdraw the grant, and the halt of section 25.10 stops the
  artefact at once.
- **Expressing a point of view.** The controller's staff record the data
  subject's statement against the decision record through the contest
  route of section 11.1. The statement is stored encrypted under the EHR's
  key (8.5) and joins the decision record.
- **Contesting.** The same route marks the decision contested. A contested
  `worklist_priority` falls back to the unprioritised order at once, is
  pinned the same way and goes to the worklist of the deployment's
  reviewing role. The reviewer upholds or rejects the contest, and the
  outcome, the reviewer and the reason are recorded. Either way the pin
  stays until a clinician clears it. A contested score is
  put on the same reviewing worklist, since FerroTASK never deletes a
  committed entry (10.4). The reviewer upholds it or commits a superseding
  entry, and the outcome, the reviewer and the reason are recorded.

Each step writes a history record and an access record. FerroTASK has no
patient-facing surface, so a data subject reaches these through the
controller. FerroTASK's own design under GDPR Art 22(3).

### 10.3 Where the engine checks

- **At artefact load:** each output must have a declared action class
  from the closed list of 10.1 that its path allows, and the load refuses
  any output that fails, with the output and its path. The load refuses an
  output with no declared class, a class outside the list, a deny-listed
  class on an unattended path, or an `INSTRUCTION` or `ACTION` on an
  unattended path. It refuses a `worklist_priority` output that declares
  no target, names a task definition id its plan artefact lacks, or is not
  a `DV_COUNT` (10.1). Load proves only what the declared class and the RM class show,
  and the commit check below catches the rest. An artefact that can produce
  A2b actions loads, and its load report lists them.
- **At artefact load, for dispatches:** every `SYSTEM_REQUEST` and
  `EVENT_ACTION.system_call` must name a built-in system or an operation
  the `systems` setting declares, and every `EXTERNAL_REQUEST` an
  organisation endpoint it configures; the load refuses one that does
  not, with the element's path. The load classifies each dispatch's
  trigger by the free variables of what fires it (10.1) and lists in its
  load report every manual dispatch, every attended `system_call`, every
  dispatch that runs unattended and every one that becomes a proposal
  (section 7.6).
- **At deployment and approval:** the approver confirms or corrects the
  declared action class of every output (10.1) and confirms the declared
  class of every external operation the artefact calls (7.6), and the
  approval records the confirmed classes and shows the A2b actions the
  grant would cover. Enabling
  a grant is refused without the controller's recorded basis and the reference
  to its Art 35 assessment (10.2).
- **At run time:** before an A2b action, the engine checks the grant for the
  current artefact hash and the current OPT hashes of its compiled program,
  its recorded basis and the deployment switch. Without all
  three, the action becomes an A2a proposal (a worklist item or a card for a
  clinician to confirm). The engine also checks that the CDR declared, on
  its last check, that it binds a system caller by every restriction
  (section 11.3).
- **Every bound input present.** An A2b output is committed or applied only
  when every input the artefact binds was read present, and none unknown
  (6.3), in that evaluation.
  The check runs on the evaluation's inputs, before and apart from the
  rules. If any bound input is absent, for whatever reason (no data, a
  restriction, a `404`), nothing is committed and no priority is set. The
  decision record names the absent binding. A rule's own logic can
  never satisfy it, so a derivation that tests `== null` (section 6.3) can
  never lead to an A2b commit. FerroTASK's own design.
- **At commit:** the commit point re-checks every entry in the composition
  against the policy, by its approved action class and by its RM class. So
  a template that differs from what the load saw cannot carry an
  `INSTRUCTION`, an unclassified output or a deny-listed class through.
- **At dispatch:** before every call, the engine reads the operation from
  the current `systems` snapshot. A missing operation or endpoint, or a
  class or signature that differs from what the approval confirmed,
  refuses the dispatch and holds the task (section 7.6). An unattended
  call of a class other than `logistics`, or on a trigger that reads
  patient data, becomes a proposal to a performer, and a deny-listed class
  is never called unattended. A call to the built-in `cdr.aql` or
  `gdl2.evaluate` is an internal read and runs on any trigger with no
  proposal (10.1); an entry committed from its result is checked at
  commit. A deny-listed `system_call` that a
  performer's own action fires runs only after that performer confirms it
  (section 7.6).

### 10.4 Never allowed

The engine refuses each of these with a typed refusal, whatever the
configuration:

1. an unattended order, cancellation, discharge or dose change. That is an
   unattended commit of an output whose action class is on the deny-list
   (`order`, `order_cancel`, `discharge_transfer`, `dose_change`,
   `task_cancel`) or that has no classification, whatever its RM class. The
   second check refuses any unattended commit of an `INSTRUCTION` or an
   `ACTION`;
2. a commit under another person's identity, or under an anonymous or shared
   account where a person triggered it;
3. completing a task by timeout;
4. overwriting, amending or deleting a human-authored entry;
5. a pre-approved grant: a grant set by anyone other than a non-author
   clinical approver of the customer, or shipped with an artefact, or a
   grant enabled without the controller's recorded basis (10.2);
6. hiding an automated output from the explanation endpoint, or defaulting a
   missing input to a value;
7. cancelling a task unattended, or branching on patient values in a way
   that removes tasks unattended (sections 7.3, 7.4 and 7.8); a performer
   confirms each such selection as a proposal. The XOR cancellation a
   group decision makes of the branches it leaves unchosen, none of whose
   tasks a performer has commenced, is part of that decision (§6.3.2,
   "effectively cancelling the non-chosen branches"; section 7.4), so it is
   unattended only when the decision is, on workflow facts, a decision
   that matches no branch included. A resume's
   cancellation of the tasks it passes or departs that no performer has
   commenced is part of the resume (§7.2.4, "the above algorithm of
   cancellation"; section 7.8), and is unattended only when the resume
   is: when neither its trigger nor any condition it can traverse or
   wait it can pass on any path to its location reads patient data
   (section 7.8, section 10.1 A1); a commenced task is cancelled only by
   a resume a human action fires. A task whose
   scope any other exit leaves is closed, never cancelled (section 7.5,
   Table A);
8. an unattended call to an external operation whose declared class is on
   the deny-list (`order`, `order_cancel`, `discharge_transfer`,
   `dose_change`, `task_cancel`), or of any class other than `logistics`
   (section 7.6). Such a dispatch reaches a performer as a proposal, and
   the performer carries it out under their own identity. A call to an
   operation the `systems` setting does not declare is never made: the
   artefact is refused at load, or the dispatch is refused and the task
   held when the setting changed after load (section 7.6).


A clinician may still commit an `INSTRUCTION` through FerroTASK in one action
under their own identity; what is refused is the unattended commit.

Each item has engine-level negative tests at load, at run time, at
commit and at dispatch (section 16), including an unattended discharge
written as an `ADMIN_ENTRY`, which the action class refuses although its RM
class alone would pass.

### 10.5 Recording

Every evaluation and transition writes its decision record with its
automation class (section 8.4). CDS Hooks feedback (accepted, overridden, the
override reason) joins the record of the card it answers. The console
shows acceptance and override rates per artefact. A rate near 100 % is the
rubber-stamping signal the EDPB-endorsed guidelines on automated
decision-making (WP251rev.01) warn about, for the customer to review.

## 11. The API surface

No openEHR specification publishes an API for a TP or GDL2 engine: ITS-REST
1.1.0 has no Task Planning, guideline or CDS endpoint, and TP §11's service
model is abstract with its interfaces "TBC". FerroTASK's REST API is its own
design; CDS Hooks is the one standard surface.

### 11.1 The REST API

Under `/api/v1`, JSON, described by an OpenAPI 3.1 document that CI checks
against the handlers:

| Resource | Operations |
|---|---|
| Artefacts | upload with its manifest of declared action classes (parse, validate, compile, report), read, list, the load report, retire (section 25.10) |
| Approvals and grants | approve, retire, grant A2b, list; each a separate person from the uploader where section 10.2 says so |
| Deployments | bind approved artefacts to hooks, guideline sets, triggers, timeouts and windows |
| Plan instances | materialise for an EHR, change before activation, activate, terminate, read state and history |
| Tasks | the Figure 13 verbs of section 7.3 that a performer may cause, with `If-Match` on the task's row version, a commencement on a branch of an undecided group with XOR logic also checking the group's scope row version; on a closed task only the outcome edges of section 7.5, never a dispatch; the choice of a branch of an undecided group with XOR logic, whose available task is an automatic dispatch the engine holds, or which a patient-data proposal or an `override_type` that allows override leaves to the performer, or which a condition or decision group held after an unknown evaluation leaves to the performer whatever its `override_type` says, since no evaluation result exists to override, with `If-Match` on the group's scope row version and a justification, required where `override_type` is `allowed_with_reason` and the choice overrides a proposed branch or no-match, and optional on a group held after an unknown evaluation (section 7.4, Table B); on a patient-data proposal under an `override_type` of `prohibited` or unset, only the confirmation of the proposed branch or no-match, the choice of another refused (section 7.4); release resume hold on a task or group a live resume stops at (section 7.8), with `If-Match` on the task's row version or the group's scope row version, recorded in the history, distinct from `override` so that `override_type` does not apply to it, and refused on any other node, a commenced task a resume holds included; claim and release |
| Worklist | the caller's open items, filtered by role and re-checked under the caller's own token at list time (11.3), ordered by `worklist_priority` where an A2b value applies at read time (10.1); claim, release, a clinician's reset of a priority and the clearing of its pin |
| Explanations | one decision record by reference (11.4) |
| Contests | record a data subject's point of view on an A2b output, mark it contested, record the reviewer's outcome (section 10.2, GDPR Art 22(3)); by the controller's staff under their roles |
| User mapping | the CDS Hooks `user_mapping` rows of section 11.3: propose, approve, retire, list. A change takes effect only when a second administrator, who is not its proposer, approves it, and every step is audited |
| Settings | the runtime settings of section 25.11: read each group with its version, propose a change with `If-Match` on that version, approve, refuse or withdraw a proposal, list the pending ones. An invalid value is refused with `422` and every failing field path before it is stored; who may approve which group is section 25.11's table, and every step is audited |
| Halts | set and release the per-artefact and global halts of section 25.10, and release or discard the commit points a halt holds, and lift safe mode after a restore (section 25.1); by the clinical approver or administrator role |
| Callbacks | `SYSTEM_NOTIFICATION` and `CALLBACK_NOTIFICATION` from configured systems, each authenticated as that system; a `CALLBACK_NOTIFICATION` arrives at the callback address its dispatch sent, which names the dispatch's correlation id (7.6) |
| Evaluations | evaluate a deployed guideline or set for an EHR, returning outputs and the decision record id |

The operator API, which the console reads, is a separate route group that
returns no EHR id, no clinical value and no CDR or terminology error body.
A failed call appears there as the upstream status, the typed refusal class
and the request id only (sections 9.1 and 12).

### 11.2 CDS Hooks 2.0.1

FerroTASK is a CDS Service (CDS Hooks 2.0.1):

- **Discovery** (`GET {base}/cds-services`) lists one service per deployment
  binding of a hook (`patient-view`, `order-select`, `order-sign`,
  `encounter-start`, `encounter-discharge`, or any hook a deployment names)
  to a GDL2 guideline or guideline set with a card output template.
- **A service call** resolves the hook's `context.patientId` to an EHR id
  through `GET /ehr?subject_id&subject_namespace` with a configured namespace,
  evaluates, and answers cards. FerroTASK reads the CDR directly and asks for
  no FHIR `prefetch`: GDL2 bindings are archetype paths, and no specification
  maps a hook's FHIR context to them.
- **Cards** come from the artefact's output templates (GDL2 §4.4, whose own
  example fills `card.summary`). `summary` and `detail` are as the artefact
  wrote them, `uuid` equals the decision record id, and `overrideReasons`
  come from the artefact. `suggestions` are only proposals a user accepts,
  and a `links` entry leads to the explanation (a SMART launch where the
  EPD supports one).
- **No `systemActions`.** CDS Hooks 2.0.1 defines them as "Actions that the
  CDS Service proposes to auto-apply", each following "the schema of a
  card-based suggestion.action", which can create, update or delete a FHIR
  resource with no user in the path. The checks of section 10.1 see only
  openEHR outputs, so FerroTASK returns no `systemActions` array at all, and
  an artefact whose output template would need one is refused at load.
  Every suggestion stays one a user accepts. FerroTASK's own design.
- **`source.label`.** CDS Hooks 2.0.1 makes it "A short, human-readable label
  to display for the source of the information displayed on this card".
  Where the artefact's template sets `source` (the GDL2 §4.4 example names a
  NICE guideline and its URL), the template's `label` and `url` win, since
  the artefact's author knows the source of the content. Where it sets none,
  FerroTASK fills `label` with the customer's artefact id and version label.
  Neither path ever names FerroTASK as the source. FerroTASK's own design.
- **Language.** CDS Hooks 2.0.1 carries no locale in a request, and GDL2
  requires translations (§3.2). The card text comes from the guideline's
  term definitions in the language configured for the calling CDS client
  (its `iss`), falling back to the deployment's default language and then
  to the guideline's `original_language`. FerroTASK's own design (section 25.5).
- **Feedback** (`POST {base}/cds-services/{id}/feedback`) records accepted
  and overridden outcomes, with the override reason, into the card's
  decision record.
- **Trust:** every call's bearer JWT is checked as §Trusting CDS Clients
  sets out:
  - `alg`, `kid` and `typ` in the header, the `alg` one of the configured
    list: ES384 and RS384, the two CDS Hooks 2.0.1 recommends, and
    ML-DSA-44, ML-DSA-65 and ML-DSA-87 (RFC 9964 §5) by default (section
    26);
  - `iss` on a configured allow-list ("CDS Services SHOULD limit the CDS
    Clients they trust by maintaining an allowlist of iss and jku urls");
  - the key from the JWK Set at a `jku` on that allow-list, or from the
    client's configured key set when the JWT names no `jku`;
  - `aud` equal to the URL of the endpoint being invoked;
  - `exp` and `iat` within a bounded clock tolerance;
  - `jti` unseen within the JWT's lifetime on every replica.

  `ferrohealth-smart` carries this check as its CDS client profile
  (`resource::cds_hooks`). FerroSMART PR #1189, which closed #1187, merged
  on 2026-12-09 and is not yet in a released crate (the newest release is
  `ferrohealth-smart` 0.41.3 of 2026-12-07). It fetches a key set only from
  an allow-listed `jku`. It records each `jti` until `exp` plus the skew in
  a `ReplayStore` that replicas share through a store FerroTASK supplies.
  It answers each refusal as a typed `CdsRefusal`. FerroTASK takes it at the next release
  (section 24.5) and does not write its own.
- **Errors.** CDS Hooks 2.0.1 says "If your CDS Service has no decision
  support for the user, your service should return a 200 HTTP response with
  an empty array of cards". It adds that "CDS Services MAY return other HTTP
  statuses, specifically 4xx and 5xx HTTP error codes". FerroTASK answers
  `200` with an empty card list only when the evaluation completed and
  nothing fired. Data the user may not see is absent to the evaluation
  (11.3), so an evaluation over it still completes. A CDR `404` for the
  hook's patient, on subject resolution or on a read of that EHR's data, is
  such absence and never a failure (section 9.1). A patient with no EHR and
  a patient whose restriction excludes the user give the same completed
  evaluation. Every failure answers with an HTTP error and a log line
  carrying the typed reason, never with an empty card list:
  - `503` with `Retry-After` for an outage: the CDR, the terminology server
    or the user's authorisation server unreachable, a timeout, or the client
    over its concurrency limit (sections 25.6 and 25.8);
  - `503` with `Retry-After` when the CDS client's key set at its `jku` or
    its configured key set cannot be fetched, or the shared `jti` replay
    store cannot answer, so the JWT cannot be checked (FerroSMART #1189);
  - `503` with no `Retry-After` when the service's artefact, or every
    artefact, is halted (section 25.10), since no retry helps until an
    operator releases it;
  - `401` when the CDS client's JWT fails a check of the trust rules above;
  - `403` when the user cannot act: no `context.userId`, a user with no
    mapping, or a token exchange the authorisation server refuses (11.3);
  - `403` when the CDR answers `401` or `403` to a read made with the
    exchanged token, for example the RFC 9470 §3 step-up challenge
    (`insufficient_user_authentication`) of an assurance minimum the
    clinician's own login does not meet (11.3). The CDR's challenge is
    logged with the request id and is not passed on, since the CDS client
    cannot step up a token it never held;
  - `500` for any other failure, a terminology failure that is no outage
    among them (section 5.4).

  CDS Hooks 2.0.1 requires `412` when "the CDS Service is unable to obtain
  required data because it cannot access the FHIR server and the request
  did not contain the necessary prefetch keys". FerroTASK asks for no
  prefetch and reads no FHIR server, so `412` never applies, and a missing
  openEHR input is absence (section 6.3). The status table is FerroTASK's own
  design.
- **Latency budget.** CDS Hooks 2.0.1 says "CDS Services SHOULD respond
  quickly (on the order of 500 ms.)". FerroTASK's budget is p99 400 ms at
  the service, from the request's arrival to the response's last byte,
  token exchange, AQL and terminology calls included, measured on the perf
  gate's reference setup and held by the perf gate (section 16). The
  exchanged CDR token is cached in memory only, never in the store, until
  its `exp` minus the configured clock skew. The cache key is (CDS client
  `iss`, CDR subject, scope set). A token minted for one client is
  therefore never used for a call through another. A change
  to a subject's `user_mapping` drops that subject's entries at once.
  `Onward::assert_user` signs a new assertion on every call, a local
  signature with no network round trip, since the authorisation server
  accepts each `jti` once (FerroSMART #1191); only the exchange is cached.
  An exchanged token lives at most as long as its assertion, 60 s by
  default, so a user's calls through one client within that window pay one
  exchange, and a call after it pays a cold exchange. A cold exchange plus
  an evaluation must stay within the p99 400 ms budget, which section 16
  tests. Where it cannot, the trade-off is the configurable assertion
  lifetime, at most 5 minutes: a longer lifetime means fewer cold
  exchanges and a longer-lived token after a grant ends. Whatever the cache serves, FerroTASK's
  access record for each call (section 11.5) names the CDS client that
  actually called and the hook instance. FerroTASK's own design.

### 11.3 Acting for the user, and EHDS Art 8

The worklist, the explanation and every CDS Hooks evaluation run on behalf of
the user, under that user's access. "The fact that a natural person has
restricted access … shall not be visible to healthcare providers" (EHDS
Art 8). **FerroTASK's own design** for meeting it rests on one property: the CDR
enforces every restriction on the identity each read is made under. A read
for a user is made with a token issued for that user, so FerroTASK can
never show a user more than the user could see. A read with no user is made
under FerroTASK's service identity, which must be bound by every
restriction on the EHR (below). Data the reader may not see is absent to the evaluation, and
the trace says "not available" without saying why (section 6.3).

**API calls.** The caller's SMART token is exchanged for a CDR token (RFC
8693) through `client::onward`, and every read the evaluation makes uses
it. FerroSMART's exchange takes as its subject only an access token it
issued itself, so a deployment's API callers must hold tokens from the CDR's
authorisation server; a token from another issuer cannot be exchanged, and
the call is refused.

**CDS Hooks calls.** A CDS client holds no token for its user.
`fhirAuthorization` carries none. Its `access_token` is "the OAuth 2.0
access token that provides access to the FHIR server", and its `subject` is
"The OAuth 2.0 client identifier of the CDS Service". Its audience is the
client's FHIR server, and it is optional ("If the CDS Client chooses not to
pass along an access token, the fhirAuthorization parameter is omitted").
FerroTASK never uses it to read the CDR. The client's own JWT cannot be
forwarded either. Its `aud` "MUST be the URL of the CDS Service endpoint
being invoked" (§Trusting CDS Clients). RFC 7519 §4.1.3 says a JWT whose
`aud` does not identify the processing party "MUST be rejected". RFC 8693
§2.1 makes `subject_token` "REQUIRED", "A security token that represents
the identity of the party on behalf of whom the request is being made". So
FerroTASK builds that token itself, in six steps:

1. **Verify the client.** The CDS client's JWT is checked as 11.2 says:
   `iss` on the allow-list, the key from its allow-listed `jku` or from
   configuration, `aud` equal to FerroTASK's own endpoint URL, `exp`, `iat`
   and `jti`.
2. **Map the user.** `context.userId` is a FHIR reference on the EPD's FHIR
   server (for example `Practitioner/123`), unknown to the CDR's
   authorisation server, and it sits in the request body, which the client's
   JWT does not sign. FerroTASK maps the pair (`iss`, `context.userId`) to a
   CDR subject through the `user_mapping` table (section 8.1). One
   administrator proposes a change and a second administrator, who is not
   the proposer, approves it before it takes effect, so no single person
   can map an EPD user to a CDR subject alone; every step is audited
   (section 11.1). A call with no
   `context.userId`, or with a pair the table does not map, is not
   evaluated and answers `403` (11.2). The mapping trusts the client's
   assertion of its user, on the strength of its verified JWT and TLS, and
   the table bounds which subjects each client may name.
3. **Mint a user assertion.** FerroTASK signs a short JWT of its own with
   its ML-DSA-65 user-assertion key (`alg` `ML-DSA-65`, RFC 9964 §5,
   section 26) and the header `typ` `user-assertion+jwt`, so it can never
   be read as a client assertion (RFC 8725 §3.11, explicit typing). Its
   claims are:
   - `iss`, FerroTASK's client id at the authorisation server;
   - `sub`, the mapped CDR subject;
   - `aud`, the authorisation server's token endpoint URL, which RFC 7523
     §3 admits as the value that identifies the authorisation server;
   - a fresh `jti`, `iat`, and an `exp` 60 seconds later, the default
     lifetime of `ferrohealth-smart`'s `client::onward::AssertedUser`,
     which never allows more than 5 minutes.

   Its one extra claim is `cds_client`, the CDS client's `iss`, which stays
   the same for one user through one client. The assertion carries no
   `acr`, since FerroTASK never sees the EPD's login. The hook
   instance stays out of the assertion and goes in FerroTASK's own access
   record (section 11.5). `Onward::assert_user` caches the exchanged token
   under the user and the extra claims (FerroSMART #1191), so a per-call
   claim would force a fresh exchange on every call and break the 400 ms
   budget of 11.2, while `cds_client` keeps one client's token from serving
   another. The assertion is single-use, and the client's raw JWT is never
   forwarded. These values match FerroSMART #1188 and #1190.
4. **Exchange it.** FerroTASK presents the assertion to the CDR's
   authorisation server as the RFC 8693 `subject_token`, with
   `subject_token_type` `urn:ietf:params:oauth:token-type:jwt` (RFC 8693
   §3) and no `actor_token`. FerroTASK authenticates as itself by an RFC
   7523 `private_key_jwt` client assertion (`ferrohealth-smart`'s
   `client::assertion`) signed with ML-DSA-65, never by a client secret.
5. **What the issued token may carry.** It names the mapped subject, and an
   RFC 8693 §4.1 `act` claim names FerroTASK's client, so the CDR's EHDS
   Annex II access record names both the user and FerroTASK as the system
   acting for them. The reference CDR records that chain today only for a
   user bound to a party; recording it for every user is FerroEHR #7364.
   The token carries `acr` as RFC 9068 §2.2.1 allows. FerroSMART #1192
   takes it only from the clinician's own live grant at the authorisation
   server (`app/ferrosmart/src/token/asserted.rs`,
   `Authentication::of(&grant)`), so the issued `acr` is the assurance of
   the login the clinician made there. Its scopes are the intersection of the user's own grant and
   FerroTASK's configured ceiling, read-only by default for CDS evaluation.
   It never carries a purpose-of-use override or break-glass access, no
   refresh token is issued with it, and its lifetime is at most the
   assertion's.
6. **What the authorisation server must support.** It must be configured to
   accept FerroTASK as a trusted assertion issuer for token exchange, scoped
   per issuer by the set of subjects it may name, the audience and the
   scopes. For FerroSMART that is a `[[ferrosmart.assertion_issuer]]`
   entry (FerroSMART #1192), off unless configured, which leaves the
   existing SMART flows as they are (section 24.5). FerroSMART exchanges an
   assertion only for a professional, a subject with a live grant of their
   own and a `Practitioner` or `PractitionerRole` `fhirUser`, and no
   configuration widens that. A CDS evaluation therefore needs the
   clinician to hold a live FerroSMART grant, made through the EPD's SMART
   launch or single sign-on.

**The assurance level.** The reference CDR can require an authentication
assurance level on every patient-data request (`[authz.assurance]`
`minimum`, under EHDS Annex II 3.1's "reliable mechanisms for the
identification and authentication of health professionals"). It refuses a
token below it with the RFC 9470 §3 step-up challenge. FerroTASK never sees
the EPD's login, so it vouches for no level and declares none per client.
**Decision:** the exchanged token's `acr` comes only from the clinician's
own live grant at FerroSMART (FerroSMART #1192), the eIDAS level of the
login the clinician made there (Regulation (EU) No 910/2014 Art 8(2)), as
the `acr` URI `http://eidas.europa.eu/LoA/<level>` the FerroSMART server
issues for each level (FerroSMART `app/ferrosmart/src/assurance.rs`,
`URIS`). That is the scale the CDR's `[authz.assurance]` reads, through the
`ferrohealth_smart::assurance` module's `AssuranceLevel` and configurable
`AssuranceSection`. The clinician's login meets the CDR's minimum or it
does not; when it does not, the CDR refuses the read and FerroTASK answers
the `403` of 11.2 and logs it. FerroTASK's own design.

**Failing closed.** An authorisation server without that capability gives no
cards: the exchange is refused, and FerroTASK answers `403` and logs the
refusal. A CDR that answers `401` or `403` to a read under the exchanged
token, a step-up challenge among them, gives `403` to the CDS client, and
FerroTASK logs it with the request id (11.2). An outage of the authorisation
server answers `503` with `Retry-After` (11.2). FerroTASK never reads the CDR
under its own identity for a user-facing evaluation. A clinician with no
live FerroSMART grant gets no cards: the authorisation server refuses the
exchange, and FerroTASK answers `403` and logs the refusal. The cost is
interoperability: most third-party authorisation servers will not accept
FerroTASK's assertion, and an EPD whose clinicians do not sign in to
FerroSMART through a SMART launch or single sign-on holds no live grant for
them, so those EPDs get no cards from FerroTASK, and that is the intended
outcome.

**Background reads under FerroTASK's service identity.** Timer-driven and
`STATE_TRIGGER` evaluations, the change-feed reader and every engine commit
(section 9.4) have no user, and they read under FerroTASK's service identity (section 9.5). A
background output can reach many people: an A2b score lands in an entry
every professional reads, and a `worklist_priority` orders the worklists
of everyone the item is offered to. **Decision:** FerroTASK's service
identity must be bound by every active EHDS Art 8 restriction on an EHR,
whoever the restriction names. For a system caller, any data restricted
from anyone is absent. Nothing restricted from anyone can then reach an
A2b score or a `worklist_priority`. FerroTASK's own design under EHDS Art 8, which
lets a natural person restrict access by "health professionals" to "all or
part" of their data and requires that the restriction "shall not be
visible" to healthcare providers.

**What the reference CDR binds.** It binds a client-credentials caller's
reads, queries and exports by every restriction directive in force on the
EHR, on the restriction's conditions alone (in force, operation, purpose),
whoever its `applies_to` names (FerroEHR
`app/ferroehr/src/access_eval/directive.rs`, `binds`). A system's commit
discloses nothing, so for a write the restriction's scope still decides.
The CDR declares the behaviour: its SMART discovery document always
carries the capability `ferroehr-restriction-binds-system` (FerroEHR
`app/ferroehr-rest/src/smart/discovery.rs`). No SMART or openEHR
specification defines that capability; it is FerroEHR's own extension.

**A2b needs the declaration.** The engine reads the CDR's discovery
document once it reaches the CDR, and again at a configured interval.
Start never waits on the CDR: the server serves at once, with A2b suspended
until the capability is read. The settings validation refuses turning
`unattended_clinical` on against a CDR whose discovery document lacks
`ferroehr-restriction-binds-system`, so A2b is unavailable on a CDR that
does not declare it. While the declaration is unread or missing, every A2b
action becomes an A2a proposal, and the health document reports the reason.
A2a proposals and every other background output stay available, under the
worklist rule below. Two rules hold for every background output:

- **Worklist items** written by a background evaluation are shown to a user
  only after a re-check under that user's exchanged token at list time: the
  item's EHR is read and its output evaluated again under that token. An
  item that fails is filtered silently, and no count, page size or ordering
  reveals it, so the filter reveals no restriction.
- **A2b outputs** are evaluated only on inputs read under the service
  identity, with restricted inputs absent, and are committed or applied
  only when every input the artefact binds was read present (section
  10.3). On a CDR that declares the capability, a committed score or a
  `worklist_priority` therefore never carries data restricted from anyone.

The residual risk is jurisdictional: a Member State rule may scope
restrictions in a way no CDR declaration captures, and owner call OC3
checks this design against those rules.

**The service identity and the assurance minimum.** EHDS Annex II 3.1 asks
for "reliable mechanisms for the identification and authentication of
health professionals", an assurance level of a natural person's
authentication. The service identity is no natural person and cannot step
up. It authenticates by strong client authentication instead (section
9.5). **Decision:** the service identity is outside the person-assurance
minimum, on a CDR that requires its strong client authentication. The
reference CDR exempts a client listed in `[[authz.strong_clients]]` by
`issuer` and `client_id`, with its `authentication` (`private_key_jwt` for
FerroTASK) and `certificate_bound = true` where the deployment uses mTLS,
in which case the token must carry its `cnf` `x5t#S256` (RFC 8705 §3). Its
access record names the exemption in `assurance_value`, for example
`client-auth:private_key_jwt+mtls` (FerroEHR
`app/ferroehr-rest/src/extensions/access/authn/assurance.rs`, `judge`). The
deployment guide lists FerroTASK's service identity and the privacy role's
CDR identity there.

A CDR with a minimum that does not exempt the identity, a CDR without such
a list or a deployment that left it out, answers every background read
`401`:

- the evaluation or the feed read fails as a typed `cdr_assurance_refused`
  failure, and no task changes state;
- it is retried on the timer's schedule with the backoff of section 25.8,
  never in a tight loop, and the feed reader resumes from its own position
  (section 9.3);
- the health document and the console report the background lane as
  refused, with the CDR status and the request id.

FerroTASK's own design.

This identification of the user is FerroTASK's own design, and the EHDS Art 8 argument of this section rests
on it. The restriction mechanisms are Member State rules (Art 8, fourth
paragraph), so this design is checked per jurisdiction (owner call OC3).

### 11.4 The explanation endpoint

`GET /api/v1/explanations/{decision_id}` returns the decision record of
section 8.4 under the caller's access. It holds the artefact and its hash,
the engine version, the instant, and each input as EHR id, composition
version uid, path and digest. It holds each rule with its outcome and
reason, and the outputs. It names each entry a data-binding predicate
dropped as uncoded or absent, counted per binding (for example "1 uncoded
entry excluded", section 6.4). It returns
references and no values: the EPD resolves the values under its own access
control. A decision id from the lost window of a point-in-time restore answers
"record lost in restore at T", with T the restore point the signed restore
epoch names (section 8.5). It serves GDPR Art 15(1)(h) as the CJEU read it in
C-203/22 *Dun & Bradstreet Austria* (an explanation of "the procedure and
principles actually applied").

### 11.5 Authentication and access logging

The API is a SMART App Launch 2.x resource server through `ferrohealth-smart`,
as the family's other servers are: every token checked, each route mapped to
the scope it needs, refusals as typed errors. An access token verifies with
ML-DSA alone by default (`[auth] post_quantum_only = true`, section 26). Every access to patient data
through FerroTASK, attended or unattended, writes one EHDS Annex II §3.2
access record through `ehds-logging`. It holds the provider, the
natural person or the process and its approving person, the data
categories, the time and the origin, and for a CDS Hooks call the CDS
client and the hook instance (11.3). It also sends the BALP `AuditEvent`
through `ihe-atna` to the deployment's audit record repository, as
FerroBRIDGE's audit lane does. The same record carries
the content of a logged event NEN 7513:2024 §5 asks for (who, which patient,
what action, when, from where). NEN 7513 is a sold standard that FerroTASK
holds no copy of, so the clause reference comes from the research pass's
reading and is checked against a licensed copy before the access record
lane ships. Request logs carry the route template and no body.

## 12. The operator console

`app/ferrotask-console` is its own binary and image, a client of the operator
API only, drawn on its server with FerroUI (`ferrohealth-ui`, pinned exactly),
in the console discipline of FerroBRIDGE's console:

- each request read once, and the page its path names drawn whole from
  FerroUI components;
- forms posting to their own page;
- no WebAssembly, no npm, no authored script or inline style;
- the CSP `script-src 'self'; style-src 'self'`;
- sign-in through `ferrohealth-session`.
 A missing component is a FerroUI issue, with no local
copy. A boundary test holds which workspace crates it links.

**It shows no patient's identity and no clinical data.** No patient name,
identifier, EHR id or clinical value appears on any page, and the console
has no way to resolve an instance to a patient. What it shows about running
instances is still personal data. An instance id with its plan, task states
and history is pseudonymised data about one person, which "should be
considered to be information on an identifiable natural person" (GDPR
Recital 26). The controller can attribute it with information held
elsewhere (the CDR's `workflow_id`, FerroTASK's encrypted link of section
8.5). The console therefore treats it as personal data: each page is open
only to the operator role the deployment names, and every view of an
instance writes an operator audit record. It shows:

- artefacts with their state, hash, author, approver and grants, and the load
  report of each;
- deployments and the automation policy in force, including the deployment
  switch;
- the plan definition graph, drawn with TP-VML's iconography where its
  palette's terms allow (open question Q12);
- running instances by FerroTASK instance id, with the materialised graph,
  task states, timers and the history;
- queues, commit points in the `commit pending` and `held` states
  (sections 25.8 and 25.10) with the CDR status, the typed refusal class
  and the request id only, timers overdue and scheduler health. The console
  never shows a CDR or terminology error body, which FerroTASK discards
  once mapped (section 9.1), and the operator follows the request id in the
  CDR's own logs;
- acceptance and override rates per artefact (section 10.5);
- the halt switches of section 25.10;
- the runtime settings of section 25.11, each group with its version and
  whether it still holds its default, with the forms that propose,
  approve, refuse and withdraw a change;
- the audit of operator actions.

The console offers no action that opens the patient behind an instance. A
support case that needs the patient goes through the customer's EHR or CDR,
where the person handling it searches under their own access control and
that system's logging, for example by the instance id in a committed entry's
`workflow_id`.

Ground: owner decision 8 (2026-12-09), worded as what the console holds:
no direct identifier and no clinical value, with the pseudonymised instance
data handled as personal data. The EHDS reading is in section 13.3.

## 13. The regulatory frame

### 13.1 Intended purpose

Owner decision 1 (2026-12-09): FerroTASK is a generic engine; Cadasto ships no
clinical content and makes no medical claim. The intended purpose, in the
draft wording of the research pass, for a regulatory professional to review
(owner call OC1):

> FerroTASK is a general-purpose workflow and rule execution server for
> openEHR. It executes openEHR Task Planning work plans and GDL2 rule sets that
> the deploying organisation authors, validates and approves. It reads the
> data those artefacts bind from an openEHR CDR, records task state and rule
> results, and writes them back to the CDR. FerroTASK contains no clinical
> knowledge and makes no diagnostic, therapeutic, monitoring or prognostic
> claim. Any clinical purpose is given by the artefacts the deploying
> organisation loads, and that organisation is responsible for qualifying,
> classifying and validating them under Regulation (EU) 2017/745 where they
> have a medical purpose.

Every README, book page, release note and talk keeps to it. The words FerroTASK
uses for its outputs are "rule output", "card" and "worklist item", never
"alert", "warning" or "recommendation" as its own words, and never "decision
support", "patient safety" or "improves outcomes".

### 13.2 MDR

The ground is MDCG 2019-11 rev.1 §3.1 and §7. Its §3.1 says "Software must have
a medical purpose on its own to be qualified as a MDSW" and "the intended
purpose, as described by the manufacturer of the software is relevant for
the qualification". §7 says of modules: "It is the responsibility of the
manufacturer to clearly delineate the boundaries and interfaces of the
various modules". FerroTASK publishes
the module boundary statement §7 asks for. The engine has no medical purpose,
and an artefact with a medical purpose is the deploying organisation's device.
§7 also says non-medical functions "should not be excluded from the MDSW
description if they are necessary for the operation of the MDSW". A
customer building a device on FerroTASK therefore treats it as SOUP under
IEC 62304. FerroTASK supports that with a manufacturer pack: the SOUP
description, this architecture, verification reports, known anomalies, the
changelog with semver discipline, the SBOM and the security advisories. The automation policy's
never-list (section 10.4) is the inherent-safety control (EN ISO 14971:2019
clause 7.1) a customer's risk file can cite.

### 13.3 EHDS

An EHR system is software that lets priority-category data "be stored,
intermediated, exported, imported, converted, edited or viewed", intended for
healthcare providers in patient care (Art 2(2)(k)). Plan state and rule
outputs can themselves be category (a) data: Annex I lists "Medical alerts"
and "Plan of care" among patient summary contents, and Recital 25 applies the
rules to individual entries processed apart from the summary. **Design:**
clinicians see FerroTASK's outputs in their own EPD, and the console is built
to fall outside Art 2(2)(k) on its intended-purpose limb. The definition
covers software that lets priority-category data be "viewed" and that is
"intended by the manufacturer to be used by healthcare providers when
providing patient care or by patients when accessing their electronic health
data". The console is intended for operators running the service, and its
intended purpose (13.1) and documentation say so. That is the ground FerroTASK
rests on. The "viewed" limb does not carry it alone: the task states of a plan
are pseudonymised plan-of-care data even with no identifier beside them. What
the design adds is that nobody can use the console for patient care. It shows
no direct identifier, no clinical value and no CDR or terminology error body.
It has no way to resolve an instance to a patient (section 12), so nobody
can use it to see a known patient's plan of care. A support case that needs
the patient goes through the customer's EHR or CDR. The instance data is still
personal data under the GDPR (Recital 26) and is handled as such (section 12).
The engine API's exposure under "intermediated", which the Regulation does not
define, remains (owner call OC2).

Art 25(2) bears on that question: "This Chapter shall not apply to general
purpose software used in a healthcare environment." Chapter III holds the
EHR system obligations (the harmonised components, self-certification).
Recital 38 names "general-purpose middleware" among the software that
"should not be considered to be an EHR system, even when used in a
healthcare setting". Recital 38 also says EHR systems are those
"specifically intended by the manufacturer to be used for processing one or
more specific categories of electronic health data". FerroTASK's intended
purpose (13.1) is a general-purpose workflow and rule engine with no
clinical content, which supports reading it as general-purpose software
under Art 25(2). Against that reading, FerroTASK is built for openEHR
health data and its outputs can be category (a) data, so a reader may find
it intended for health data in the Recital 38 sense. The research pass
gives the Art 25(2) reading weight without settling it; it is part of OC2.
The fallback keeps the engine able to adopt the
family's two harmonised components without redesign. One `ehds-logging`
record per access is already built in (section 11.5). An export of the
outputs FerroTASK holds in the European exchange format through `eehrxf`
would follow.

### 13.4 AI Act

Owner decision 2 (2026-12-09): FerroTASK contains no AI. Rules are written by
people and executed deterministically, which AI Act Recital 12 excludes from
the definition of an AI system ("systems that are based on the rules defined
solely by natural persons to automatically execute operations"). The research
pass recorded the opposing reading (the Commission's guidelines C(2025) 5053
§39 name knowledge-based inference engines and medical expert systems) for the
file. The decision is reopened the day any learned or statistical component
is proposed; none is planned.

### 13.5 GDPR

- **Art 22:** outputs are proposals until a person acts, A2b is off by
  default and per artefact, and the never-list refuses the rest (section
  10). Where a controller enables A2b, the legal basis is the
  controller's. FerroTASK enforces that it is recorded before the grant can
  be enabled, and keeps it with every use. The record is an Art 22(2)(a),
  (b) or (c) ground, an Art 9(2)(a) or (g) ground as Art 22(4) requires,
  the suitable measures and the reference to the controller's Art 35
  assessment. FerroTASK does not hold or judge that basis (section 10.2).
  Art 22(3) asks, under grounds (a) and (c), for "at least the right to
  obtain human intervention on the part of the controller, to express his
  or her point of view and to contest the decision". FerroTASK gives the
  controller a hook for each (section 10.2):
  - a clinician's override of every A2b output;
  - a recorded statement of the data subject's point of view;
  - a contest that reverts a `worklist_priority` and sends a score to
    review.

  The measures themselves are the controller's.
- **Art 4(5) and Recital 26:** subject identifiers are pseudonymised under
  per-EHR keys wrapped by a key held outside the store (section 8.5), and
  the console's instance data is handled as the pseudonymised personal data
  it is (section 12).
- **Art 25:** FerroTASK reads only the paths an artefact binds, keeps no
  clinical value in its store by default, and logs no clinical payload.
- **Art 15(1)(h):** the explanation endpoint (section 11.4).
- **Art 35:** the impact assessment is the controller's; FerroTASK ships a
  DPIA input pack (data flows, categories, roles, retention, safeguards).
  Before A2b is enabled, the grant records the reference to the
  controller's Art 35 assessment, and FerroTASK does not judge whether the
  processing needs one (section 10.2).
- **Art 17:** erasure by crypto-shredding the per-EHR key, run by the
  privacy role, with the hash chain left verifiable (section 8.5). It is
  complete in FerroTASK's store, backups included, once the oldest backup
  holding the wrapped key expires (35 days by default). It does not reach
  the CDR. Each entry FerroTASK committed carries the instance id in its
  `workflow_id`, so the instance stays linkable to the EHR through the CDR
  for as long as the CDR keeps that entry. The CDR's own erasure removes
  it.
- **Art 28:** where Cadasto hosts FerroTASK it is a processor (owner call
  OC7).

### 13.6 CRA and the Dutch standards

The CRA applies while FerroTASK is not a medical device (CRA Art 2(2)(a)).
BUSL-1.1 is not free and open-source software in the CRA's sense, so Cadasto
is the manufacturer of every release. FerroTASK is a default-category product
(self-assessment, module A). It adopts FerroBRIDGE's CRA lane unchanged
(section 17) and adds the support-period statement (Art 13(8)), the Annex VII
technical documentation and the Annex V declaration by 11 December 2027. Art
14 reporting has applied since 11 September 2026.

**Decision:** the support period follows the family's policy, as
FerroBRIDGE's `SECURITY.md` states it: at least five years of security fixes
after each release, shipped in the newest release only (Art 13(10)). The
end month is printed in each release's notes (Art 13(19)). Each security
update stays available after it is issued "for a minimum of 10 years or for
the remainder of the support period, whichever is longer" (Art 13(9)), so
released versions and their artefacts are never withdrawn.

NEN 7510, 7512 and 7513 (the current editions, NEN 7510-1:2024 and NEN
7513:2024) bind the hospital (Besluit elektronische gegevensverwerking door
zorgaanbieders); FerroTASK supports them through the access record of
section 11.5 and verified TLS on every connection.

## 14. Examples and conformance corpora

Owner decision 7 (2026-12-09): examples ship for development, testing and
demonstration only, and not for production. Each corpus is vendored verbatim by
a committed `scripts/vendor/<corpus>.sh`, with a `PROVENANCE.md` recording its
source, commit, licence statements and the "not for clinical use" status. The
server binary carries no example; only the testkit loads them.

**Licences of example content (owner decision 14, 2026-12-09; OC6
closed).** The industry standard applies:

- Third-party archetypes and templates keep their upstream licence
  verbatim. openEHR CKM content is CC BY-SA 3.0. An artefact's own
  `description.licence` item is its upstream licence: the 25 Task Planning
  artefacts of `openEHR/adl-archetypes` each state CC BY 4.0 there, though
  the repository states none, so they are vendored under CC BY 4.0 with
  each file's copyright and original author in the provenance (#374), and
  the script takes only files that carry the statement.
- Content with no stated licence is never committed. Its vendor script
  fetches it at build time into an ignored directory and writes its
  provenance beside it there.
- FerroTASK's own example archetypes, templates, task plans and guidelines
  are CC BY-SA 4.0.
- The code stays BUSL-1.1.

`openEHR/TP-examples` states CC BY-SA 3.0 in its `LICENSE` at the pin, so it
is vendored with that licence kept verbatim.

| Corpus | Pin | Licence | Use |
|---|---|---|---|
| `openEHR/gdl-guideline-models` | `f11cfd534d6fb4bd5def85b0c96d6ed17a5defe0` | Apache-2.0; README: "demonstration purposes only and should NOT be used to make medical decisions" | the main GDL2 corpus: 1151 guideline files in the git tree (1149 on a case-insensitive checkout, section 6.2.1), 694 `*.test.yml`, 88 fixture files (89 files under `fixtures/` with its `.gitkeep`), archetypes and OPTs |
| `bjornna/gdl2` test resources (the preserved Cambio GDL2 interpreter) | `139ce841b15cd9547737dc203ded3d2cf50cea2f` | Apache-2.0 | 29 language-feature cases |
| `openEHR/specifications-CDS`, `docs/GDL2/` | `99f5bb102e31d5ec76f041c9cac7930e21232d84` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the GDL2 text oracle and its four examples |
| `openEHR/specifications-PROC`, `docs/` | `4b367a8f305169b4477beb2d037c6b63c75f19ab` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the TP text oracle, the class tables for the diff test, the process examples |
| `openEHR/specifications-LANG` | `46406fe57c606aba7c0c7a9fd60a31bc7749c175` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the EL text |
| `openEHR/openEHR-antlr4`, `reader_common/src/main/antlr/` | `767ce2137eef5fbf4e74251280244a831c2c874c`, the commit `openehr-lang` 0.10.0 parses (section 3) | Apache-2.0 | not vendored by FerroTASK: the grammar lives in `openehr-lang`, which vendors it, and FerroTASK records only the pin, which moves with `openehr-lang` |
| `openEHR/specifications-ITS-REST` | `24058992d5fa96e8dfbd855d9c133f328387fc09` | CC BY-ND 3.0 (documents' `info.license`), Apache-2.0 (repository `LICENSE`) | the CDR wire, as FerroBRIDGE vendors it |
| `openEHR/adl-archetypes`, `Example/openEHR/task_planning/` and `ADL2-reference/validity/templates/openehr-TASK_PLANNING-*` | `093c77ea003742b9540e3dd377d615e2b26f2996` | CC BY 4.0, stated in each artefact's own `description.licence` item; none stated in the repository; kept verbatim with each file's attribution | vendored at `docs/specs/adl-archetypes/` (#374): the conformance corpus of the ADL2 TP definition library (section 4.3, #375) |
| `openEHR/TP-examples` | `74a458e8573ced3301a02a7a9e939697994ddd9b` | CC BY-SA 3.0 (its `LICENSE` at the pin), kept verbatim | scenario input; its JSON does not conform to the TP model (upstream report 13), so #111 patches the four task plans to the patched model; FerroTASK writes its own TP cases from these scenarios, and the vendored files stay unedited |

The corpus `PROVENANCE.md` counts 1151 guideline files in the git tree at
the pin and 1149 vendored, the count a case-insensitive file system
leaves. The counts of this record are those of section 6.2.1, over the
1151.

The GDL2 files of the corpus and of the specification's example directory
are not the class model's canonical JSON: they write expressions as
strings and carry no `_type`. FerroTASK
reads them through its own mapping onto `openehr-cds`'s generated types
(section 4.3), never through the generated codec.

**The corpus runner's terminology mapping.** Ten corpus guidelines bind
NPU, which the FHIR R4 registry does not name, and strict load refuses an
`is_a` that reaches an unmapped id (5.4). The corpus runner therefore
sets a test-only `terminology` runtime setting whose `systems` map NPU and any
other id of the corpora that an `is_a` reaches and the shipped defaults do
not name, with the URI its terminology server under test serves. That
mapping lives in the testkit's conformance tree and is never a shipped
default. FerroTASK's own design.

**Expected outputs are judged, never trusted.** The `*.test.yml` format is a
Cambio tooling convention defined in no openEHR specification, and its
expected outputs were produced by Cambio's engine, which is closed. Each case
FerroTASK fails is adjudicated against the GDL2 text and the semantics of
section 6. Where the corpus is right, FerroTASK is fixed. Where the corpus
encodes behaviour the text does not support, or section 6 decides
otherwise, the case is recorded with its citation in the pass list's
exceptions. If the text is at fault, it is also an upstream report. The pass list is held by
`scripts/checks/conformance.sh` (a regression fails, a new pass asks for the
list), and its count is a badge.

**Clock sidecars.** 64 corpus guidelines read `$currentDateTime`, so a case
gives a stable result only at a pinned instant. The `*.test.yml` format has
no clock of its own: 43 of the 694 test files carry a top-level
`current_datetime`, a Cambio convention, with an offset and, in one file, a
zone. FerroTASK pins the clock in a sidecar per case in the testkit's
conformance tree, `tools/ferrotask-testkit/conformance/<corpus>/clock/<case>.toml`,
outside the vendored files. A sidecar holds `instant`, an RFC 3339
date-time, and `zone`, an IANA time zone read from the time zone database
bundled with `jiff`. A numeric offset in `instant` must be the zone's offset
then. Each of the 43 test files has a sidecar with its instant and the zone
its offset or annotation names (`Etc/GMT-1` for `+01:00`), and a test holds
the two equal. A case with no sidecar runs at `2020-01-01T00:00:00Z` in
`UTC`, never at the wall clock, and the runner passes the case's clock to
the engine's injected clock (6.6). FerroTASK's own design.

### 14.1 Errata and patches

The vendored corpora stay verbatim under `docs/specs/<corpus>/`, fetched and
sha256-pinned as before (the vendored-inputs rule). **Decision (owner,
2026-12-09):** the FerroTASK issues labelled `errata` are the one record of
every defect, contradiction and silence FerroTASK meets in a specification,
and of its decision on each. No errata or profile file is kept beside them,
because a second record goes stale. Each `errata` issue holds, under an
"Errata record" heading per point and in FerroTASK's words with no copied
specification text:

- the corpus and its pin (section 3);
- the section anchor;
- the defect kind: `typo`, `missing`, `contradiction`, `silent` or
  `broken-link`;
- the defect, described;
- FerroTASK's behaviour at that point;
- the tests that pin that behaviour, or the open issue they land with;
- the implementing issue, where it is another issue;
- the patch, for a point that corrects text.

A defect in a published text is an `upstream-report` issue (section 21); a
decision on a silence is recorded on the issue that implements it.

**Patches correct text; a silence stays an issue.** Where a specification is
wrong, missing or self-contradictory (a typo, a wrong attribute name, a
broken include path, a member or class its own examples use and its tables
lack, two statements that disagree), FerroTASK
keeps a patch in its own repository, at
`docs/specs/<corpus>/patches/<issue>-<slug>.patch`, named by the `errata`
issue that records the defect, one defect per patch; no other name is
accepted. Each is a unified diff with zero context (`-U0`), so it carries
only the lines it changes, and every hunk applies at the line its header
names in the text the earlier patches leave, with no offset. Each starts with a header naming that issue
(`Issue: #<issue>`), and an attribution line: the text is © openEHR
Foundation under CC BY-ND 3.0, and the patch is a FerroTASK correction, not
an openEHR publication. A patch to the `openEHR/TP-examples` corpus attributes
that corpus's contributors under its CC BY-SA 3.0 instead, and shares the
patch under the same licence. A patch to the gdl-guideline-models or the
bjornna/gdl2 test resources attributes that corpus's contributors under the
Apache License 2.0 and shares the patch under the same licence.
Where a specification is silent, so that the text
says nothing and nothing in it disagrees, there is nothing to correct, and
the issue stands alone with no patch. The code implements the patched text
exactly: no class, member or refusal of FerroTASK's comes from a point the
text gets wrong without a patch for it.

**One name, never an alias.** Once a patch corrects a name, FerroTASK reads
and writes the corrected name only and refuses the published misspelling as
an unknown member. No alias, dual reading or rename layer is kept around a
specification mistake (owner decision of 2026-12-09, the family rule that
keeps no legacy support). A naming mistake is a `typo` with a patch.
FerroTASK does not send
these patches upstream for now; the `upstream-report` issues stay the
record.

**Applying them.** `scripts/vendor/apply-patches.sh` applies a corpus's
patches in the order of their issue numbers to a copy in an ignored build
directory,
`target/specs-patched/<corpus>/`; a patch that needs another applied first
says so in its header. The patched text is never committed and
never put in a release artefact, image, crate or book. The model diff tests,
the corpus runners and the grammar-derived tests read the patched tree;
everything else reads the verbatim one.

**The licence reasoning**, FerroTASK's own design. The verbatim text is
redistributed unchanged, as the vendored-inputs rule requires. A patch holds
only the changed lines, with attribution, and says it is not an openEHR
publication. The patched text is never redistributed, since CC BY-ND 3.0
allows no adaptation to be shared.

**The risk that remains, recorded under owner decision 12.** The repository
is public, so every patch file is shared. A zero-context hunk replaces whole
lines, and in the AsciiDoc sources one line is often a whole paragraph, so a
patch that corrects one word on such a line carries the whole paragraph in
its modified form. A reader of CC BY-ND 3.0 may count that as sharing an
Adaptation of the text, which the licence does not permit. Owner decision
12 sets the zero-context patch format, so the format stays and the risk is
stated here. FerroTASK keeps each patch to the fewest lines that fix its
defect, and the owner revisits the format once the Task Planning licence
decision is published (section 2.1, OC8).

**How the code uses the errata.** The model diff tests of section 4.1
declare their exceptions in the test, each citing its `errata` issue. A
difference between the class tables and the Rust model that no exception
declares fails, and so does an exception that no longer matches a real
difference. Engine code that applies a correction cites its issue in a
`// NOTE: FerroTASK #<n>`. The issue list under the `errata` label is the
implementation profile of section 2.1. No specification governs this: our
own design.

## 15. Workspace layout

`[workspace] resolver = "3"` with the family's lint tables and release
profile copied from FerroPIX. The members today are `crates/*`, which
matches one crate, `crates/ferrotask-engine`. Cargo refuses a member glob
that matches no folder, so `app/*` and `tools/*` join the member list with
the first crate in each folder, and each crate in the table below joins
through its own issue. The table is the layout the workspace grows into.
**Decision:** the reusable library crates are published on crates.io as the
family publishes its crates, through Trusted Publishing from the release
lane, each holding its crates.io name at 0.0.0 until its first publish:
`ferrotask-tp`, `ferrotask-gdl2`, `ferrotask-engine`, `ferrotask-cds-hooks`
and `ferrotask-operator-api`. The store, the CDR adapter, the binaries and
the testkit are not published. FerroTASK's own design, the family's practice.

| Path | Role | Layer |
|---|---|---|
| `crates/ferrotask-tp` | TP definition validation over `openehr-proc`'s generated model, the materialised runtime model (section 4.1), and the diff test against the patched class tables | hand-written over a generated model |
| `crates/ferrotask-gdl2` | GDL2 reading onto `openehr-cds`'s generated model (JSON and ODIN), the expression grammar of section 5.2, the structural validation of the reader, and the diff test against the patched class tables | hand-written over a generated model |
| `crates/ferrotask-engine` | the core with no I/O: the GDL2 compiler of section 6.8, which takes the `openehr-cds` model the reader fills and the terminology classification of section 5.4, and its compiled program, the GDL2 evaluator, the TP materialiser and executor, the EL type and value environments FerroTASK gives `openehr-lang` and the free-variable walk over its `ast::Expr`, the transition table, the automation policy, decision records as values, and the port traits (CDR, terminology, clock) | hand-written |
| `crates/ferrotask-store` | the PostgreSQL store (18 or 19): migrations, artefacts, approvals, grants, instances, transitions, durable timers, history with its hash chain, commit points | hand-written |
| `crates/ferrotask-cdr` | the CDR port's ITS-REST adapter over `openehr-its` `rest-client`, the AQL compilation of bindings into `openehr-query` trees, composition building through `openehr-sdt`, the change-feed reader and the AQL poller, commit points with reconciliation | hand-written |
| `crates/ferrotask-cds-hooks` | CDS Hooks 2.0.1 discovery, request, response, card and feedback types and the service surface | hand-written |
| `crates/ferrotask-operator-api` | the operator documents as serde types, shared by the server and the console | hand-written |
| `app/ferrotask-server` | the binary `ferrotask`: `serve`, `config check`, `healthcheck`, `artefact check`, `migrate` (the store schema, then the runtime settings of section 25.11), and the separately credentialled jobs of section 8.5: `retention run` (retention role), `anchor sign`, `restore-anchor`, `restore-anchor --lost-instances` and `journal resolve-fork` (signer role), and `erasure run --ehr <id>`, `erasure run --pending`, `erasure reconcile`, `erasure confirm`, `erasure dismiss` and `erasure replay` (privacy role); the REST API, CDS Hooks, the scheduler, the SMART resource server, the audit lane, the terminology port's adapter over `ferrobridge-term`, on the family crates of section 24 | hand-written |
| `app/ferrotask-console` | the operator console of section 12 | hand-written |
| `tools/ferrotask-testkit` | the fixture CDR adapter, the fixture terminology adapter, the corpus runners, the clock sidecars, containers (PostgreSQL 19 or 18 and the reference CDR, each image by digest) behind an end-to-end gate | test support |
| `docs/specs/` | the vendored corpora of section 14, and FerroTASK's own patches beside each (section 14.1) | vendored; patches hand-written |

No FerroTASK crate is generated: the generated TP and GDL2 models come from
FerroEHR's `openehr-proc` and `openehr-cds` (section 4.1). The engine core
depends on no async runtime, database
client or HTTP crate; a boundary test holds that. The family crates FerroTASK
takes are listed in section 24.

## 16. Verification

- **Unit and property tests** per crate. The transition table is tested
  exhaustively: every state and verb pair, allowed or refused. GDL2 evaluation
  is property-tested for determinism (the same inputs in any read order give
  the same trace).
- **The model diff tests** of section 4.1, with the exceptions they declare,
  each citing its `errata` issue (section 14.1), as their only exception
  table.
- **The patch guard**, `scripts/checks/errata.sh` in CI:
  - every patch file name starts with the number of an existing FerroTASK
    issue labelled `errata`, and its header names that same issue;
  - every patch is zero-context;
  - every `upstream-report` issue carries the `errata` label;
  - each patch applies cleanly to the pinned verbatim text. A patch that no
    longer applies, or is already present, fails with "drop or rebase this
    patch", so an upstream fix is noticed.
- **The GDL2 load refusals** each have an asserted negative test:
  - a `when` that reads a variable nothing earlier assigns
    (`WhenReadsUnassigned`), and a `then` or `default_actions` statement
    that assigns an input variable (`ThenAssignsInput`) (6.2.1);
  - a `fired()` operand that names no rule of the guideline (6.7);
  - an `is_a` over a binding of no kind section 5.4 answers, over a
    terminology id the mapping does not name, and over a value set URI
    the server does not know;
  - a `FOR_ALL` over two bindings, and a group with `execution_rules`;
  - a next state Figure 13 cannot reach, on a callback, a `TASK_WAIT`
    timeout or a `REMINDER`, and a timeout handler that names completed;
  - a `CHOICE_GROUP.timeout` whose `success_action` names a
    `receiver_thread_next_state` other than abandoned, available,
    cancelled and suspended each refused (7.3);
  - a callback handler or a `SYSTEM_NOTIFICATION` handler that names
    cancelled (7.3);
  - a `QUERY_CALL` with neither `query_id` nor `query_text`, or with both,
    and a `query_text` that `openehr-query` refuses (7.6);
  - a `wait = True` `HAND_OFF` that sets `order_tags` or
    `callback.custom_actions` (7.6);
  - an output that would need a CDS Hooks `systemActions` entry (11.2).
- **GDL2 evaluation points:** a real literal, the exponent form
  `2.72399E-4` included, evaluates as the nearest binary64 to its exact
  decimal and prints back as written; a rule with no
  `when` fires; a false assertion fires nothing and raises nothing;
  `fired` of the rule itself or of a later rule gives false and `!fired`
  of it true, and the five files of 6.7 that write them load; two
  `use_template` statements of one template give two renderings in
  execution order; `is_a`
  over a code asks `$subsumes`, over a ref-set, a value set or an
  expression asks `$validate-code`, and a server that lacks the operation
  or the value set gives a typed failure, never false. A code URI under a
  configured prefix asks `$subsumes` with the code the prefix leaves. A
  gt-code bound to several codes is true when any one answers true, and a
  value is asked only against the bindings in its own system. A LOINC
  value against an NPU-only gt-code gives unknown, `!is_a` of it unknown
  too, with no terminology call and no failure, and asks `$translate` only
  when the deployment configures it. In `CKID_U25_EGFR.v0.1.0`, with NPU's
  URI configured, the analyte binding's AQL carries no `is_a`; an entry
  coded with the creatinine NPU code is kept, an NPU entry for another
  analyte is dropped, a LOINC-coded analyte entry makes the creatinine
  variable unknown, `== null` of it included, so the rule reading it does
  not fire and the decision record names the entry and LOINC, and a failed
  `$subsumes` call fails the evaluation with a typed error. An analyte
  entry whose `at0024` is a plain `DV_TEXT` "Creatinine" with no
  `defining_code`, and one with no `at0024`, are each dropped with no
  terminology call, leave the variable known, are named in the decision
  record as uncoded or absent and are counted in the uncoded `is_a`
  metric, and a `!is_a` predicate drops them the same way. A rule whose
  `when` is `$gt0010|Current medication| !is_a local::gt0020|Anticoagulant|`
  does not fire on a free-text "warfarin" medication entry with no
  `defining_code`, nor on an absent one: the assertion is unknown, with no
  terminology call, recorded and counted, and an `is_a` pre-condition on
  the same entry leaves the guideline not applying. A `max` over that binding picks among the kept entries only.
  With an unknown member, `count`, `sum`, `max` and `min` give unknown,
  and so do `count` and `sum` over a binding whose only entry is the
  LOINC-coded analyte. Over a binding that selected no entry, `count` and
  `sum` give 0, so a `when` of `count($gt0010) == 0` fires, and `max`
  and `min` give absent, so a comparison on them is unknown. An empty
  `sum` over a `DV_QUANTITY` binding compares in the binding's declared
  unit, and as unknown when the binding declares none. With the
  free-text "Creatinine" entry the only candidate, `count` gives 0 and
  the decision record and the explanation endpoint say "1 uncoded entry
  excluded". `1 g` against `500 mg` compares by UCUM conversion, and
  `mg/dL` against `umol/L`, which are not commensurable, compares as
  unknown with no error. Arithmetic on unknown gives unknown, `FOR_ALL` takes it under Kleene
  logic, and a `then` that assigns from it leaves an unknown output that
  is never committed. A CDR value under a
  terminology id the mapping does not name gives unknown with no call, is
  counted in the metric per id and is named in the decision record.
  `SNOMED-CT`, `SNOMED CT` and `SNOMED_CT` all resolve to
  `http://snomed.info/sct`, `ICD10` and `ICD-10` to
  `http://hl7.org/fhir/sid/icd-10`, and the GDL2 QRISK2 example's
  `SNOMED-CT` and `ICD-10` bindings resolve under the shipped defaults.
- **The corpus pass lists** of section 14: GDL2 guidelines, the GDL2
  interpreter's language cases, the EL examples, and FerroTASK's own TP cases.
- **The automation policy** has engine-level negative tests per
  never-list item, at load, at run time and at commit. Among them are an
  unattended discharge through an `ADMIN_ENTRY`, an unclassified output,
  each deny-listed action class, and a grant without a recorded basis or
  Art 35 assessment reference. Further tests run A2b with and without
  the grant, the basis and the switch. For dispatches (never-list item
  8), each deny-listed class on a `SYSTEM_REQUEST` fired by a timer, by
  a state trigger and by a callback, and on an
  `EVENT_ACTION.system_call` of a timeout, becomes a proposal and makes
  no call; a `score` operation run unattended becomes a proposal, with
  or without an A2b grant; a `logistics` operation fired by patient data
  becomes a proposal; an `EXTERNAL_REQUEST` is always a worklist item
  and posts only inside the performer's dispatch; a `system_call` fired
  by a `MANUAL_NOTIFICATION` calls inside that performer's request; an
  artefact that names an operation `systems` does not declare, or an
  organisation with no endpoint, is refused at load; an operation
  removed, or its class changed, after approval refuses the dispatch and
  holds the task available; a task whose dispatch is a proposal stays
  available, a `wait = False` task completes only on the performer's
  dispatch and a `wait = True` task leaves underway only on the matching
  callback; and a proposal taken by a performer calls only inside that
  performer's request under their identity. An unattended `logistics`
  `SYSTEM_REQUEST` moves its task to underway with `wait = True` and to
  completed with `wait = False` through the engine's edges of section
  7.3, and a `HAND_OFF` the same, while an `EXTERNAL_REQUEST` takes
  neither edge until the performer dispatches; a deny-listed
  `system_call` fired by a performer's transition makes no call until
  that performer confirms it; a `system_call` refused at dispatch holds
  its event action and leaves the task's state unchanged; and a `wait =
  True` hand-off receives `success` when its linked task plan completes
  and `fail` when it is abandoned. A `SYSTEM_REQUEST` to `cdr.aql` and
  one to `gdl2.evaluate`, each fired by a timer and by a `STATE_TRIGGER`
  on patient data, is called with no proposal; with `wait = True` it
  moves its task to underway, and the engine's callback takes it to
  completed with the result bound on success and to abandoned with the
  typed reason recorded on failure; with `wait = False` it moves its
  task to completed. A context variable a built-in call binds is
  patient-derived: a task whose precondition reads it is enabled only as
  a proposal, and a `logistics` operation it fires becomes a proposal.
  For correlation, two instances of one artefact dispatching the same
  `EXTERNAL_REQUEST` get distinct correlation ids and each callback
  reaches its own task; a callback with the right `request_id` but
  another instance's correlation id or `task_id` is refused; a repeated
  status under one correlation id applies once while a new status
  applies; a status that maps to the task's current state, ISM
  `scheduled` then `active` on an underway task, is recorded, leaves the
  task underway and posts no worklist item; and a callback for a
  dispatch superseded by a retry changes nothing. For cancellation
  (never-list item 7), a callback whose status maps to cancelled leaves
  the task where it is and posts a proposal, and a `SYSTEM_NOTIFICATION`
  cancels nothing. For resumes, every `resume_action` loads on a
  timeout, a `STATE_TRIGGER`, a `SYSTEM_NOTIFICATION`, a
  `CALLBACK_NOTIFICATION` and a `MANUAL_NOTIFICATION`; a current-path, a
  forward and an alternate-path resume on a `STATE_TRIGGER` or an
  `EVENT_VARIABLE` over a CDR-populated variable each load as a
  proposal, and when fired post a worklist item naming every task the
  resume would cancel and make available, moving nothing until a
  performer confirms it; so does a timer-fired forward resume whose path
  traverses a `CONDITION_GROUP` with a condition on a CDR-populated
  variable, one whose path passes an intermediate with a `STATE_TRIGGER`
  on patient data, and a `MANUAL_NOTIFICATION`-fired resume of each
  shape; a confirmation whose resume would move other tasks than its
  item showed is refused with the new set; a resume fired by non-human
  input cancels the planned and available tasks it departs and the
  intermediates it passes, cancels no underway or suspended task, and
  stops at an intermediate it cannot traverse until its event arrives or
  the stop ends by section 7.8 ("The stop ends with its node"), an `override` there
  releasing nothing. The global timeout fires at activation plus its duration and
  abandons only what it unblocks: a reached task whose `TASK_WAIT` is
  armed and not exited, a `wait = True` task in underway and in
  suspended awaiting its callback, and the first tasks of an undecided
  `EVENT_GROUP` and `ADHOC_GROUP` and of a condition or decision group
  with a pending proposal, an `override_type` wait or a hold after an
  unknown evaluation, a task a resume stops at and the first tasks of a
  group a resume stops at, each by its state, an overridden one through
  `cant_complete`; in the same instance an available task with no wait, the
  first tasks of an undecided `xor_one_path` group, a task a performer
  commenced with no callback awaited, and a decided group's disarmed
  branches stay where they are, and the plan's state follows by
  aggregation. After the due instant, a `TASK_WAIT` reached is abandoned
  as it is reached, and a resume stop at a task or group abandons the
  stopped task, or the stopped group's first tasks, as it begins; an automatic `wait = True` dispatch is not made and
  a performer's `wait = True` dispatch, an `EXTERNAL_REQUEST` included,
  is refused, each task going to abandoned through `cant_complete` with
  no request sent and no call made; and a `wait = False` dispatch is
  sent.
- **The engine's own moves** (section 7.3) each have a test, one per move
  the patched §4.6.3 names:
  - `enable` at activation for the initial tasks, on control flow after a
    completed and after a cancelled predecessor, for the first task of
    every branch of a parallel group, and on a `TASK_WAIT` event; `enable`
    on a precondition or a `STATE_TRIGGER` that reads patient data posts a
    proposal and leaves the task planned;
  - a `TASK_WAIT.next_state` of abandoned fired by a timer, and of
    cancelled fired by a `MANUAL_NOTIFICATION`;
  - `done` on an automatic `wait = False` dispatch and on a performer's
    `wait = False` dispatch, each recording the dispatch only and
    committing nothing;
  - `commenced` on an automatic `wait = True` dispatch;
  - a timeout with no handler abandoning a planned task (a `TASK_WAIT`
    timeout) and an underway and a suspended task (a callback timeout); a
    callback timeout whose handler names suspended suspending an underway
    task; the global timeout abandoning the items it unblocks whatever
    handlers say;
  - a `REMINDER` fired by time whose handler names abandoned, on a planned
    and on an available task; a `REMINDER` fired by a
    `MANUAL_NOTIFICATION` whose handler names cancelled, on each; another
    `TIMER_WAIT` fired by time whose handler names abandoned;
  - the group decision and the XOR cancellation: in an `xor_one_path`
    group and an `ADHOC_GROUP`, a performer's `commenced` and a
    performer's `done` on a task of one branch, its first task and a later
    one an override made available, each deciding the group and, in the same transaction, cancelling every open task of every
    other branch and disarming its arms, the second task of a cancelled
    branch never becoming available; two performers commencing two
    branches at once, one decision committing and the other refused with
    a conflict and then by the table; in an `EVENT_GROUP`, the first
    branch event deciding the group, a second branch's event and a second
    branch's `TASK_WAIT` timeout arriving after it, and a timer claimed
    after the decision committed, each recorded with no effect, the plan
    neither enabling a task nor abandoning; a group's own `timeout` after
    the group is decided never firing; a patient-data branch event, and a
    `CONDITION_GROUP` on patient data, posting a proposal and deciding the
    group only on the performer's confirmation, a proposal of another
    branch withdrawn at the decision; a `CONDITION_GROUP` on workflow
    facts deciding at once, its unfollowed branches arming nothing;
  - no automatic dispatch before the decision: an `ADHOC_GROUP` whose
    branches open with `HAND_OFF`s and an `xor_one_path` group whose
    branches open with unattended `logistics` `SYSTEM_REQUEST`s make every
    first task available and dispatch none of them until a performer
    chooses a branch, then dispatch only the chosen branch's; the global
    timeout after such a choice abandoning only the chosen task awaiting
    its callback;
  - a forward and an alternate-path resume fired by a
    `MANUAL_NOTIFICATION` cancelling each intermediate task with no
    `wait_spec`, a planned, an available and an underway one; the same
    resumes fired by a timer cancelling the planned and available ones
    in the resume's transaction and holding on the underway one with a
    worklist item; a forward resume fired by a timer traversing an
    intermediate with a `wait_spec` whose event was received, and every
    member of a condition group whose condition is true, each cancelled
    through `not_needed` in the resume's transaction with its arms
    disarmed, its group reaching a terminal state and the task plan
    completing; the same resume traversing an intermediate whose event a
    transaction committed before it recorded and stopping at one whose
    event its own transaction records; a traversed intermediate whose
    `TASK_WAIT.next_state` names abandoned going to cancelled; a
    current-path resume fired by a timer taking `retry` on a cancelled
    task and `redo` on a completed one, the redone dispatch carrying a
    new correlation id;
  - the current-path re-run: a resume fired by a `MANUAL_NOTIFICATION`
    cancelling the open current task first, then taking `redo` on each
    completed and `retry` on each cancelled successor control flow reaches
    again, and running the plan to completion; the same resume fired by a
    timer cancelling the departed planned and available tasks in its
    transaction and no underway one, holding with a worklist item on the
    underway current task, a performer's `override` on it refused, until
    the performer ends it through `not_needed` and, in a second run,
    through `finished`, then running to completion each time; a
    suspended task on the path holding the resume on any trigger; a group
    at the resume location re-run from its start, a choice group decided
    again; a first-run `TASK_WAIT` timeout on a planned task the first run
    reached, and a first-run callback timeout of a dispatch the resume
    replaced, each due while the re-run holds or runs, disarmed when the
    resume takes effect and never firing; on every test plan, no task the
    re-run reaches is left without an edge to available;
  - no other move: every transition the engine makes records its cause,
    and a test over every engine path asserts the cause is one of the
    moves above or a callback.
- **Scope exits** (section 7.5, Table A): one test per row, each driving
  a plan with a task in each of planned (reached and not), available
  (claimed and not), underway with a callback awaited and suspended in
  the scope that ends, and asserting every column of the row:
  1. a task completing by `done`, by `finished`, by a `wait = False`
     completion and by a callback disarms its own arms only, a callback
     after a performer's `finished` being recorded with no effect, and a
     `wait = True` hand-off finished by its performer leaving its linked
     task plan;
  2. a task cancelled by a performer, by a human-fired `TASK_WAIT` next
     state, by a human-fired `REMINDER`, by a timer-fired resume on a
     task nobody commenced and by a human-fired resume on an underway
     one disarms its arms, its successor
     enabled outside an XOR group and held inside an undecided one, and
     an underway cancellation raising the order-still-out notice;
  3. a task abandoned by each cause, a `TASK_WAIT.next_state` of
     abandoned and a `REMINDER` and another `TIMER_WAIT` naming abandoned
     included, abandons its task plan, then row 9;
  4. a group decision of each kind cancels every planned and available
     task of the unchosen branches and disarms their arms and the group's
     `timeout`, and no unchosen branch ever holds an underway or
     suspended task;
  5. an `or_first_completed` group's first completion closes the other
     branches' planned, available, underway and suspended tasks without
     cancelling any, raises notices for the underway and suspended ones
     and the order-still-out notice for a dispatched one, refuses a
     performer's dispatch and `commenced` on a closed task, records a
     later `finished` on one with no change, and abandons the task plan on
     a later `cant_complete`;
  6. an `or_all_started` group completing closes the first tasks of the
     branches never commenced;
  7. a sequential and an `and_all_paths` group ending leave no open task,
     and a `wait = False` callback of a task in it that arrives after the
     group ended, its handler naming abandoned, still abandons the task
     plan (row 19);
  8. a task plan completing sends `success` to its `wait = True` hand-off
     and disarms a `wait = False` callback, a later one recorded with no
     effect;
  9. a task plan abandoned closes its tasks in every state, withdraws
     every work item, held call and confirmation proposal, leaves a
     `wait = True` hand-off's linked task plan, sends `fail` to the
     hand-off waiting on it, and refuses a performer's `EXTERNAL_REQUEST`
     dispatch on a closed available task, so no order is posted and no
     callback is awaited;
  10. terminate closes every task of the instance as in row 9, cancels
     and completes none, and disarms the global timeout;
  11. a version move does the same, its history naming the new instance;
  12. the work plan ending disarms the global timeout and any `wait =
     False` hand-off fork;
  13. a current-path resume, fired by a `MANUAL_NOTIFICATION` and by a
      timer, cancels the reached planned and the available tasks it
      departs in its transaction, the claimant notified, and the re-run
      takes `retry` on each; fired by a timer it holds on an underway
      task until the performer ends it, as below, and in another run
      until the task's callback finishes it; fired by a `STATE_TRIGGER`
      on patient data it posts a proposal and moves nothing until a
      performer confirms it;
  14. a forward resume fired by a `MANUAL_NOTIFICATION` departs an
      underway current task with its callback awaited, cancelling it
      with the order-still-out notice, disarms a planned successor's
      armed `TASK_WAIT` timeout so that it never fires, cancels its
      intermediates with no `wait_spec`, stops at one with an
      unsatisfied `wait_spec` until its event arrives or a performer
      releases the resume hold, the release recorded and the task
      cancelled in the release's transaction, a performer's `override`
      of the stopped task releasing nothing, and enables the resume
      location; the same resume fired by a timer cancels the departed
      planned and available tasks and the intermediates nobody
      commenced, and holds on the underway task until the performer
      cancels it; fired by a timer over an intermediate with a
      `wait_spec` whose event was received, it traverses that task and
      cancels it in its transaction, so no task the resume passes stays
      planned, the enclosing sequential group reaches a terminal state
      and the task plan completes; fired by a `STATE_TRIGGER` on patient
      data it posts a proposal and moves nothing until a performer
      confirms it; fired by a timer over a `CONDITION_GROUP` whose
      condition reads patient data, or over an intermediate whose
      `STATE_TRIGGER` reads patient data, it posts a proposal, and once
      confirmed the patient-data event at its stop releases nothing
      until the performer releases the hold;
  15. an alternate-path resume onto a branch an `xor_one_path`, an
      `EVENT_GROUP` and a `CONDITION_GROUP` decision cancelled departs
      the chosen branch: fired by a `MANUAL_NOTIFICATION`, it cancels an
      underway task there in the same transaction with the
      order-still-out notice; fired by a timer, it cancels the departed
      branch's planned and available tasks in its transaction and holds
      while the underway task is underway, with a worklist item, until
      the performer cancels it or the task's callback finishes it;
      either way it then enters the group again as a new scope, cancels
      the departed branch's planned tasks, records a release of the
      resume hold on a cancelled intermediate with a `wait_spec`, takes
      `retry` at the resume location with a new correlation id and on
      each later task of the branch, and runs the plan to completion;
      onto an undecided `EVENT_GROUP` it decides the group and enables
      the resume location; fired by a `STATE_TRIGGER` on patient data,
      onto an undecided and a decided group, it posts a proposal, moves
      and cancels nothing, and decides the group only on a performer's
      confirmation, a dismissed proposal leaving the plan as it was;
  16. a `wait = True` hand-off cancelled by its performer, by a
     human-fired resume and by a re-run, before and after its work item is
     claimed, withdraws the item, refuses a later claim, leaves the
     started linked task plan with its tasks closed, and produces no
     callback; a `wait = False` hand-off's linked task plan runs on through
     a re-run that redoes the hand-off;
  17. the global timeout abandons a reached task with an armed wait, a
     task awaiting its callback with the order-still-out notice, and the
     first tasks of an undecided `EVENT_GROUP`, `ADHOC_GROUP`, proposed
     condition group, condition and decision group held after an unknown
     evaluation and `override_type` wait, a planned task a resume stops
     at, the first tasks of a group a resume stops at and a stopped task a performer's `override` made available, each by its state, withdraws a held call and a
     pending confirmation, and leaves an available task with no wait, an
     undecided `xor_one_path` group's first tasks and a performer's
     underway task with no callback;
  18. after the due instant a reached `TASK_WAIT` is abandoned as reached,
     a resume stop at a task or a group abandons the stopped task or the
     group's first tasks as it begins, a `wait = True` dispatch, automatic and a performer's, is withheld
     with its task abandoned and nothing sent, and a `wait = False`
     dispatch is sent;
  19. a `wait = False` dispatch's callback whose handler names abandoned,
     arriving while the current point is in the source task's group, in a
     later group and in the top-level group, abandons the task plan and
     closes its tasks in every state as in row 9, cancelling and
     completing none, the source task staying completed; its timeout
     fired by time does the same; with no next state set the callback is
     recorded and nothing moves; after the task plan has ended it is
     recorded with no effect; and a handler naming cancelled is refused at
     load.
- **Group decisions** (section 7.4, Table B): one test per row, each
  asserting every column of it:
  - `EVENT_GROUP`: the first event deciding; a patient-data event
    proposing and deciding on confirmation; a commencement after an
    `override` deciding where `override_type` is `allowed` and
    `allowed_with_reason` (with and without a reason, the second refused)
    and the `override` refused where it is `prohibited` and unset; a
    cancelled first task deciding nothing and holding its branch; with
    `override_type` `allowed`, the first event proposing and the
    performer's choice of another branch deciding; a branch's `TASK_WAIT`
    timeout before any event abandoning the task plan with no decision,
    and one after the decision recorded with no effect; the global timeout
    on the undecided group; an event racing an event, an event racing a
    commencement and two commencements, each committing one decision with
    a losing event recorded and a losing performer refused before the
    task commences; a resume onto a branch fired by a
    `MANUAL_NOTIFICATION` and by a timer deciding the group, one fired by
    a `STATE_TRIGGER` on patient data proposing and deciding only on the
    performer's confirmation, and with `override_type` `allowed` one
    fired by a timer proposing; the group's own `timeout` before any
    event deciding nothing, abandoning each branch's first task and the
    task plan, and after the decision never firing; its handler naming
    available refused at load;
  - `ADHOC_GROUP`: a commencement of a first task, a commencement of a
    later task after an override, and the choice of a branch whose first
    task is a held automatic dispatch each deciding; a cancellation
    deciding nothing and holding its branch; an `override_type` of
    `prohibited` changing nothing; a first task's `TASK_WAIT` timeout
    abandoning the task plan; the global timeout on the undecided group
    with no held dispatch sent; two concurrent commencements; a resume
    onto a branch fired by a timer deciding and one fired by patient data
    proposing; the group's own `timeout` deciding nothing, abandoning the
    available first tasks and the task plan, with no held dispatch sent;
    the undecided group shown as available while it waits, never
    `Initial`, and a group whose single-task branches a performer all
    cancels taking cancelled with no decision, control flow going on
    after it;
  - `xor_one_path`: the same as `ADHOC_GROUP`, except that the global
    timeout leaves the undecided group's available first tasks and the
    group has no own `timeout`;
  - `CONDITION_GROUP` and `DECISION_GROUP`: evaluation on workflow facts
    with `override_type` unset and `prohibited` deciding at once with no
    branch armed; evaluation on patient data proposing; with
    `override_type` `allowed`, the evaluated branch proposed, the
    performer's choice of another branch deciding, and `allowed_with_reason`
    refusing it without a reason; an override then commencement on the
    proposed branch deciding and on another branch refused unless
    `override_type` allows it; a cancellation on a pending decision
    deciding nothing; the global timeout on a pending decision; two
    concurrent choices; a resume onto a branch on a pending decision
    deciding it, and one fired by patient data proposing; the group's own
    `timeout` on a pending decision deciding nothing and abandoning the
    task plan, and on workflow facts never armed past the evaluation;
    an evaluation matching no branch, with no else branch, on workflow
    facts deciding at once with no branch chosen, every task of every
    branch cancelled through `not_needed` in the decision's transaction
    and no dispatch sent, the group shown as cancelled and the next
    member of its parent enabled; on patient data with `override_type`
    `prohibited` and unset proposing no branch, the performer's
    confirmation deciding and a choice of a branch, and an override of
    a task on a branch, refused; with `override_type` `allowed`
    proposing no branch, the performer's confirmation and, in another
    run, choice of a branch deciding, and `allowed_with_reason` refusing
    the choice without a reason; a
    condition evaluating unknown before the first true one, and an
    unknown `DECISION_GROUP.value`, holding the group undecided with
    nothing enabled and an item asking the performer to choose a branch
    with none preselected, the API's choice of a branch deciding where
    `override_type` is `prohibited`, unset and `allowed`, with no reason
    required under `allowed_with_reason`, an override then commencement
    on a branch accepted and deciding under `prohibited`, the XOR
    cancellation of the other branches following in the decision's
    transaction, a later change of the data
    deciding nothing, and the group's own `timeout` and the global
    timeout each abandoning its first tasks and the task plan; on a
    group held after an unknown evaluation, an override on one
    branch's first task and then the group's own `timeout`, that task
    abandoned through `cant_complete` from available, the other
    branches' first tasks through `cant_do`, and the task plan
    abandoned; a
    condition false, then one true, then one unknown deciding for the
    true one;
  - `or_first_completed`: commencements and cancellations deciding
    nothing; two branches completing at once, one completing the group and
    the other recorded on its closed task; a branch timeout abandoning the
    task plan and the group; a resume onto a branch deciding nothing,
    and one fired by patient data proposing; the group at arrival, no
    branch commenced, shown as available, never `Initial`;
  - `and_all_paths` and `or_all_started`: nothing deciding, a resume
    onto a branch included, one fired by patient data proposing; an
    `or_all_started` group completing when its commenced branches have,
    with an uncommenced branch's first task closed;
  - every kind passed as an intermediate by a forward resume fired by a
    timer and by a `MANUAL_NOTIFICATION`: the group left and never
    decided, each task nobody commenced cancelled in the resume's
    transaction, a commenced task cancelled on the human-fired resume
    and holding the timer-fired one, every arm disarmed, and the group,
    once its tasks are terminal, shown as cancelled where no branch was
    chosen or commenced, never `Initial`, the next member of its parent
    enabled; an `or_first_completed` group passed with a held underway
    task that its performer finishes ending completed; an undecided
    `ADHOC_GROUP` a timer-fired resume departs ending cancelled; a
    `CONDITION_GROUP` whose known evaluation matches no branch
    traversed; an `EVENT_GROUP` with a branch event recorded
    before the resume traversed, and one with none stopping the resume
    until a branch event releases it with no decision or a performer
    releases the hold, an `override` of its first task refused where
    `override_type` is `prohibited` while the release is accepted; a
    `CONDITION_GROUP` with a condition evaluating unknown stopping the
    resume until the release, and the global timeout abandoning the
    stopped group's first tasks; a one-branch `and_all_paths` group
    a resume stops at whose first task a performer overrode, then the
    global timeout: that task abandoned through `cant_complete` from
    available, the task plan abandoned and the stop and the resume
    ended with it; the same group whose overridden first task a
    performer then commences: the commencement releases the stop, the
    group's own wait and timeout disarmed in its transaction, the
    group's other uncommenced tasks cancelled, then the global timeout
    leaving the underway task alone with no live stop, and its
    `finished` letting the resume run on; a timer-fired forward resume
    stopped at a one-task sequential group whose own `wait_spec` event is
    not known, whose only task a performer cancels through `not_needed`:
    the group goes to cancelled and the resume passes it and runs on in
    that transaction, the global timeout later finding no live stop; a
    stopped task a performer overrides: its later event is recorded and
    releases nothing, and the stop ends by the release, by the task's
    commencement or by its end; an `EVENT_GROUP` whose `override_type` is
    `allowed` and a branch's first task a performer overrides: a later
    event on that branch is recorded and decides nothing; a task a
    performer overrode whose own `TASK_WAIT` timeout instant then passes:
    the timeout reaches a disarmed arm and does nothing; the release refused on a node no resume
    stops at and on a held underway task.
- **No arm outlives its scope** (section 7.5): a property test generates
  plans with nested sequential, parallel and choice groups of every kind,
  waits, reminders, timeouts and blocking and non-blocking dispatches,
  drives each through random interleavings of events, performer actions,
  callbacks, resumes, group decisions and moves of the injected clock past
  every due instant, and after every transaction asserts that every armed
  timer, open subscription, open callback expectation and pending proposal
  names a live scope, that every scope inside a left scope is left, that
  no closed task took an engine move or a dispatch, that no task of an
  unchosen branch of a group with XOR logic is underway or suspended, and
  that no event, timer or callback that reached a left scope changed a
  task.
- **Sink retention:** a sink segment past the period expires whole, oldest
  first, and the journal chain and the head chain still verify from the
  anchor that opens the oldest remaining segment; a segment missing out of
  order fails verification; each segment holds a signed state checkpoint,
  so the current control-plane state rebuilds from the remaining segments
  alone after the oldest expires, an approval older than the period
  included; no journal entry carries an EHR id or a digest

  of one, and an erasure entry names only the `subject_key` id; a changed
  period applies to segments opened after it; a history period shorter
  than the backup horizon is refused.
- **Retention and erasure:** the application role cannot delete history,
  and a purge leaves a chain that verifies from its signed anchor. A
  deletion without an anchor is detected. The row-level policy refuses a
  delete that no anchor covers, that is not past retention or that is not
  oldest first. The retention role cannot write an anchor and the signer
  cannot delete. Rows deleted from the newest end are detected against the
  published heads. The store and its backups hold no unwrapped subject key.
  After an erasure no row for that EHR decrypts, the operational rows of
  its finished instances are gone, and every chain still verifies. A CDR
  `erase` event on the change feed queues the erasure. A `404` under any
  identity raises no candidate and erases nothing. The reconciliation
  raises a candidate only for a `deleted` or `unknown` existence answer. A
  restricted EHR's `exists` raises nothing, and against a CDR with no
  existence check it raises none at all. A dismissed candidate erases
  nothing and is not raised again for the same status, and a change of
  status raises it anew. A confirm without a CDR reference is refused, and
  a failure of the check raises nothing. An erasure from an EHR id
  decrypts nothing, and only `erasure reconcile` unwraps a key, each unwrap
  logged. A subject key made by a CDS Hooks evaluation alone is
  reconciled. After a lookup-key rotation, an erasure finds the rows of
  both key versions, a known EHR gets no second key row, and a run that
  finds no row reports `no_subject_key`. Each published aggregate head
  verifies against its stored leaves, and a changed leaf list or a
  truncated chain fails it. After a restore, verification accepts the fork
  at the signed restore epoch and refuses any fork without one. The epoch
  chains to the newest published head, and the first checkpoint after it
  chains to the epoch. The explanation endpoint answers "record lost in
  restore at T" for the lost window. The application, signer, retention
  and privacy roles each hold exactly the grants of section 8.5, and the
  store tests refuse every other statement. Two replicas inserting the same
  EHR during a lookup-key rotation create one `subject_key` row, indexed
  under the key the `lookup_key` row names.
- **Restore:** a store behind the sink starts in safe mode, with the global
  halt on, A2b suspended and no timer firing. The journal replay re-applies
  every halt, withdrawal, retirement and mapping change of the lost window,
  so none is undone. A control-plane change whose outbox write fails is
  refused and leaves nothing in the sink. Erasures are replayed from the journal and the feed before any
  commit point is reconciled, and a subject erased in the lost window is
  never committed again. A missing engine commit point is held, never
  committed by the restore. A CDR entry whose `workflow_id` names an
  instance the store does not hold is listed in the signed lost-instance
  record and shown to the operator. Only a lift by the clinical approver or
  administrator role ends safe mode, and a halt the journal re-applied
  stays on after it. A restart before the lift, and a second replica,
  stay in safe mode. Two replicas making a concurrent halt and lift leave
  the journal in commit order, and a replay ends in the store's state. A
  kill between the outbox write and the commit leaves no entry in the
  store or the sink. A kill between a sink append and its published mark
  leads the next publisher to mark the row with no second append, and a
  publisher that finds another entry at the row's sequence enters safe
  mode and publishes no later row. An unfenced old primary that publishes
  up to 91 and then appends its own 92 after the promoted standby's
  replica committed safe-mode entry 92 leaves a fork that no process
  resolves by itself; after `journal resolve-fork` the sink's 92 is
  replayed, the standby's 92 and every later unpublished row are marked
  superseded and listed in the published fork record, the publisher
  resumes, and the lift publishes and the deployment leaves safe mode. A
  second fork at a sequence whose row a first fork superseded resolves the
  same way, its superseded row keyed by the second fork record's id beside
  the first. A point-in-time restore to a point between a commit and its mark,
  with later entries in the sink, enters safe mode; the publisher marks the
  restored rows the sink holds and appends the safe mode entry, the replay
  applies each later entry under its original sequence with no new journal
  entry, and the lift succeeds and stays lifted at the next publisher run.
  A CLI that writes a control-plane change with no server running publishes
  it before it exits. An `erase` event read while the sink cannot be
  written goes to `erase_event_pending`, the feed reader moves past it, and
  its erasure request is journalled once the sink can be written. A store
  lost during that outage and restored below the event, on a CDR with a
  positioned feed, reads the event again and erases the EHR. A start beside another replica's change in flight enters no safe
  mode. A store restored behind the sink replays every sink entry above
  its `journal_head`, and the restore report states the unpublished
  window. A snapshot restore that kept the cluster identity and left
  nothing behind the sink, followed by `restore-anchor`, starts in safe
  mode. With two replicas, a standby promoted under the running server
  puts the replica that finds it, at a tick or in an acting request, into
  safe mode at once, and the other follows at its next tick; no
  evaluation, timer or A2b commit runs on the promoted store after the
  change was found. While the sink cannot be written, a halt is accepted
  and every other control-plane change is refused. Two evaluations of one
  new EHR on two replicas create one `subject_key` row under the
  per-subject lock, and a lookup-key rotation waits for both. A grant, approval or halt release signed under the privacy key is
  refused by the replay. A reset, pin clear, contest, reviewer's outcome
  and artefact upload of the lost window survive the restore. An engine
  commit the restore dropped is found by its key and adopted, never
  written twice, and a performer is offered no task the CDR shows done. The feed reader reads and acknowledges both domains,
  and a `410` runs the AQL reconciliation and is reported. After a
  restore the reader replays with `?after=` from its restored position,
  acknowledges nothing below the floor its first cursor read gave, and no
  acknowledgement answers `409`. Under a restricted default the erasure
  tombstone of a deleted EHR still reaches the reader and queues the
  erasure.
- **CDS Hooks identity and errors:** each of these answers its status of
  section 11.2 with no card list:
  - an unmapped user, a missing `context.userId` or a refused exchange;
  - an authorisation server outage, or a key set or replay store that
    cannot answer;
  - a halted artefact;
  - a CDR `401` step-up or `403`.

  A CDR `404` for the patient completes the evaluation with the
  inputs absent, and a restricted patient and a patient with no EHR give
  the same answer. The user assertion carries the header and claims of
  section 11.3 (`typ`, `aud` the token endpoint, `cds_client` its one extra
  claim and no `acr`), lives at most 5 minutes and is refused on reuse. A
  mapped clinician with no live FerroSMART grant gets `403` and a log line.
  The exchanged token's `acr` is the clinician's grant's, and a clinician
  whose login is below the CDR's assurance minimum gets `403` and a log
  line. The exchanged token's scopes never exceed the ceiling, and it is
  cached in memory per (client `iss`, subject, scope set) and never past
  `exp` minus the skew. A user who calls through two clients gets two
  tokens, and the access record of each call names the client that called. A `user_mapping` change takes
  effect only on a second administrator's approval and drops the subject's
  cached tokens. No response carries
  `systemActions`, and an artefact that would need them is refused at load.
- **Background reads and the worklist:** a worklist item from a background
  evaluation is listed only after the re-check under the user's token, and
  an item that fails changes no count, page or order. The CDR here binds a
  system caller by every restriction. A restriction scoped to a named
  professional, and one scoped to a role, each leave the data absent to the
  service identity, and no A2b score or priority derives from it.
  The settings validation refuses turning `unattended_clinical` on against
  a CDR that answers without that declaration. The server starts against an
  unreachable CDR with A2b suspended and enables it once the declaration is
  read, and a CDR that stops declaring it turns A2b actions into proposals. An A2b output with any bound input
  absent commits nothing and sets no priority. The negative test is a rule
  that branches on `== null` over a restricted input: it fires, and still
  nothing is committed. Under a CDR assurance minimum, a background `401`
  is a typed `cdr_assurance_refused` failure that changes no task state and
  is reported, and the service identity reads once the CDR lists it in
  `[[authz.strong_clients]]`.
- **Error bodies:** a CDR or terminology error body is never stored, logged
  or returned by the operator API or the console; a refusal carries the
  status, the typed class and the request id only.
- **A2b worklist ordering and contests:** `worklist_priority` is set only
  with the grant, the basis and the switch, and is a proposal without them;
  it is never written to the CDR. A value reaches exactly the targeted
  items of the evaluated EHR, a rebuild of `worklist_item` re-attaches every
  current value without evaluating, and the order with and without values
  follows section 10.1. An output with no target, an unknown task
  definition id or a type other than `DV_COUNT` is refused at load. A
  stored value orders no list once its grant is withdrawn, its artefact is
  halted or retired, the switch is off or the CDR stops declaring
  `ferroehr-restriction-binds-system`. A contest reverts a priority at once and sends a score to review,
  and each step is recorded. A reset or a contest pins the item, a
  recomputation leaves a pinned item without a value, and only a
  clinician's clear ends the pin.
- **The halt switches** of section 25.10 stop evaluations and new instances
  at once, with no redeploy, and are logged. A halt holds every pending
  `engine` commit point of the halted artefact, none of them reaches the
  CDR while halted, and after the release each held point is committed or
  discarded only by an operator's recorded decision. A performer's commit
  during the halt reaches the CDR under the performer's identity and is
  never stored as a commit point. A failed one returns the typed error to
  the performer and leaves nothing to retry or discard. An
  `intent` point found at the CDR when the halt holds it is recorded as
  committed and is never held or discarded.
- **Templates:** a restart against an unreachable CDR loads every compiled
  program from the store. An OPT the CDR serves with another hash refuses
  its artefact until it is approved again and lapses its grant for good:
  after the re-approval A2b stays off until a new grant is made on the new
  OPT hashes. An upload over 1 MiB is refused.
- **Timers** are tested for exactly-once effect across two schedulers on one
  store and across a kill and restart.
- **End to end**, behind the gate, against the reference CDR: a GDL2
  evaluation over committed compositions, a plan through to its commit points,
  reconciliation after a killed commit, the change feed and the poller.
- **Fuzzing** of the GDL2 JSON reader, the GDL2 expression parser and the TP
  JSON reader once each exists; the EL parser is fuzzed where it lives, in
  `openehr-lang`.
- **Performance** is measured against the previous release before v0.1.0
  and every stable release after it (the family's perf gate), and the gate
  holds the CDS Hooks latency budget of section 11.2 (p99 400 ms at the
  service). A latency test holds a cold call, with an empty token cache so
  the call signs an assertion and pays a token exchange, plus its
  evaluation, within that p99 400 ms on the reference setup.

## 17. Supply chain and release

FerroTASK adopts FerroBRIDGE's release and CRA lane:

- a release cut from its changelog section when a `v*` tag is pushed and
  its milestone is empty;
- static binaries per target with per-target SBOMs and SLSA Build Level 3
  attestations from reusable workflows;
- multi-platform GHCR images of the server and the console on distroless
  static by digest;
- OpenVEX judgements under `security/vex/` that a release is refused
  without, and the scan-and-tag gate on fixable HIGH and CRITICAL findings;
- `cargo deny` and the Keep a Changelog Security rules;
- GitHub private vulnerability reporting, `security@cadasto.com`, and a
  GHSA per fixed vulnerability.
 `compose.yaml` is a
release asset that runs the published images with PostgreSQL over verified
TLS.

## 18. Build order

Milestones are releases on the 0.0.x line; each increment compiles, is
tested and is green before the next starts. v0.1.0 is the first stable
release.

```mermaid
flowchart LR
    A["v0.0.1<br/>foundation: discipline, CI,<br/>this record, workspace,<br/>vendored corpora, store,<br/>server shape, release lane"] --> B["v0.0.2<br/>GDL2 evaluation:<br/>model, grammar, evaluator,<br/>decision records, corpus"]
    A --> C["v0.0.3<br/>TP execution:<br/>model, EL via openehr-lang,<br/>materialise, lifecycle,<br/>timers, policy"]
    U2["FerroEHR #7361<br/>openehr-proc, openehr-cds"] -.->|"blocks"| B
    U2 -.->|"blocks"| C
    B --> D["v0.0.4<br/>CDR round trip:<br/>ITS-REST port, AQL bindings,<br/>commit points, change feed"]
    C --> D
    D --> E["v0.0.5<br/>CDS Hooks and worklist:<br/>REST API, SMART, cards,<br/>feedback, explanations, audit"]
    E --> F["v0.0.6<br/>operator console"]
    F --> G["v0.1.0<br/>first stable release"]
```

- **v0.0.1, the foundation.** The working discipline, the CI tier without
  Rust and the README (in flight), and this record. Then the Cargo workspace
  with every lint, the vendor scripts and `PROVENANCE.md` files with their
  `docs/VERSIONS.md` rows, and the patch guard (section 14.1). Then the store's first migrations with verified TLS, the server
  shape on the `ferrohealth-*` crates (`serve`, `config check`,
  `healthcheck`), the testkit skeleton, and the release lane (Dockerfile,
  compose, release workflows, the CRA documents).
- **v0.0.2, GDL2 evaluation.** The GDL2 reader onto `openehr-cds`'s
  generated model with the diff test, which waits on the release of
  `openehr-cds` (FerroEHR #7361). The expression grammar, compile at load,
  and the evaluator with the semantics of section 6. The terminology port
  with `$subsumes`, decision records, `ferrotask artefact check`, and the
  corpus pass list with its badge.
- **v0.0.3, TP execution.** TP definitions over `openehr-proc`'s generated
  model with the diff test, which waits on the release of `openehr-proc`
  (FerroEHR #7361). TP conditions through `openehr-lang`'s EL,
  materialisation and activation, and the transition
  table. Groups and their aggregate state, waits, events and durable timers,
  resume, the automation policy at load, run time and commit, and
  FerroTASK's own TP cases. Every EL condition parses, type-checks and
  evaluates through `openehr-lang` 0.10.0 (section 5.1), and no FerroTASK
  copy stands in.
- **v0.0.4, the CDR round trip.** The ITS-REST adapter, AQL compilation of
  bindings and stored queries, commit points with reconciliation, identity on
  every call with token exchange, the change-feed reader and the AQL poller,
  end-to-end tests against the reference CDR.
- **v0.0.5, CDS Hooks and the worklist.** The REST API with its OpenAPI
  document, the SMART resource server, CDS Hooks discovery, services, cards
  and feedback, the worklist under the user's access, the explanation
  endpoint, and the `ehds-logging` and ATNA lane. The CDS client JWT
  profile, the onward exchange with a product-minted user assertion and the
  authorisation server's trusted assertion issuer are FerroSMART issues
  (section 24.5), which the CDS Hooks issues are blocked on.
- **v0.0.6, the operator console.** The console of section 12 with its
  operator API, journeys and screenshots.
- **v0.1.0, the first stable release.** The documentation rewrite, the
  intended purpose and module boundary statement published, the manufacturer
  pack and the DPIA input pack, the perf gate against the previous release,
  and the quality pass. Work that must ship before it goes into the active
  v0.0.x milestone.

## 19. Decision register

| Decision | Choice | Ground | Rejected |
|---|---|---|---|
| TP text | PROC Release-1.7.0 at `4b367a8`, quoted RETIRED, development PAUSED | last released text; content equals 1.6.0 and development (2.1) | the development snapshot `6e4559b`; not implementing TP |
| TP licence change | watched by a scheduled watcher over the PROC tags, its licence statements and the consultation topic; no fork now; the `errata` issues answer the text's gaps; after OC8 the pin moves to a republished version, its patches kept, rebased or dropped, in step with FerroEHR | the public record: the openEHR member consultation of 2026-10-26 recommending CC0 for Task Planning, the PAUSED state in the openEHR change process, the CC BY-ND 3.0 licence on the published text, and no outcome published on 2026-12-10 (2.1) | taking a fork now; a modified copy of the text |
| TP and GDL2 models | generated by FerroEHR's `openehr-codegen` from FerroHEALTH-authored, unofficial P_BMM schemas into `openehr-proc` and `openehr-cds`; a diff test against the patched class tables with exceptions citing their `errata` issues | owner decision 2026-12-09; no official BMM in ITS-BMM at `1c678406`; the family generates every openEHR model (4.1) | hand-written models; the archie PROC BMM; an XMI reader |
| RM | the published `openehr-*` crates, RM 1.1.0 | family rule; RM 1.1.0 is released (4.2) | a local RM model |
| TP serialisation | canonical JSON applied to the TP classes | no specification defines one: FerroTASK's own design (4.3) | an invented format |
| TP archetypes and templates | an `openehr-adl` definition library validated against the RM extended by the PROC TP class table, templates compiled to OPT2, and a definition naming a template checked against it | TP §4.5 places definitions in templated archetypes and requires conformance with them; the family reuse rule (4.3, 24.5) | a FerroTASK ADL reader or class table; loading the archetypes without reference-model validation |
| TP conditions | EL parsed into `openehr-lang`'s `ast::Expr`, typed by its `check::check` and evaluated by its `eval::evaluate` over FerroTASK's type and value environments; free variables classified by a walk over the tree; `openehr-lang` 0.10.0 | TP §5.2 names EL; the family reuse rule (5.1, 24) | BEL; an ANTLR runtime; a `ferrotask-el` crate; a FerroTASK tree through `ElBuilder`, which the crate's checker and evaluator cannot read |
| Family crates | reuse every published family crate that covers a need | the owner's reuse rule (24) | local models, clients or parsers |
| Corpus constructs and text corrections | `FIRED`, the six `gdl_version 2.1` members, the sequential `when`, the member name `ontology`, the `USE_TEMPLATE` statement in `then`, `REAL_CONSTANT`, path predicates and an `ASSERTION` that raises nothing, adopted into the GDL2 text by patch, each under its own `errata` issue (#45, #48, #123, #134, #135, #138, #230, #231), read and written as the patched text says; `gdl_version` gates nothing | the corpus, the release's examples or the Cambio engines use them, and the published GDL2 text lacks, misnames or contradicts them; a missing or contradictory text is patched and the code implements the patch (5.2, 6.2, 6.2.1, 6.3, 6.7, 14.1) | a tolerance or an opt-in beside the text; a class or a refusal with no text; refusing them |
| TP text corrections | the global timeout (#60), the three dispatch sections (#61), the `planned` start state and the algorithms' `Initial` (#99), `DECISION_GROUP.value` (#100), `TASK_PLAN_EXECUTION_HISTORY` (#101), the four service interfaces (#102), `SYSTEM_CALL` with no `definition` (#103), `receiver` (#104), the transition table (#105), `override_type = prohibited` (#112), `wait = False` (#113), `EXECUTION_RULE` (#137), `link_performed_action` (#220), no `etc` function (#225) and `EL_TYPE_DEF` (#226), each a patch under its `errata` issue; the TP-examples task plans patched to the model (#111) | the published TP text is missing, wrong or contradictory at each point; the code implements the patched text (7.3 to 7.6, 14.1) | a reading beside the text; a refusal with no text |
| Value snapshots | off by default, a per-deployment opt-in | GDPR Art 25(2): FerroTASK's own design (8.4) | always on; forbidden |
| Retention | configurable per table group, artefact kind and data category; default three years with a configurable floor of the same default, lowered only with the controller's recorded Art 5(1)(e) assessment; deleted only by a separate retention role under a row-level policy, oldest segment first, behind anchors a separate signer signs; the out-of-store sink kept for the default history period in segments, each opened by a signed anchor and expired whole by object-lock retention or a host job, its entries carrying no EHR-derived value | FerroTASK's own design under GDPR Art 5(1)(e); EHDS Annex II 3.4; the period borrowed from Art 9(2) (8.1, 8.5) | unbounded history; deletion by the application role |
| Crates.io | the reusable library crates published as the family does | family practice (15) | publishing nothing |
| CRA support period | the family policy: five years after each release, fixes in the newest release | CRA Art 13(8), (10), (19) (13.6) | a FerroTASK-only period |
| FHIR exposure | through FerroBRIDGE later | the family split of products (23) | FHIR resources in FerroTASK |
| Decision Language | not implemented; decision logic in GDL2 | DL PAUSED, execution model TBD (5.3) | an own language under DL's name |
| GDL2 grammar | our own, from the text and the corpus | the normative link is a 404 (5.2) | the GDL1 JavaCC file; the gdl-tools file |
| GDL2 semantics | priority descending and `when` reading only inputs (GDL2 §5.2.2.3); chaining across guidelines (§3.5); `round`, `ceil`, `floor`, `abs` per §5.3.2.7; FerroTASK's own design for the tie-break, the single pass, no re-firing, Kleene logic, `.precision`, `FOR_ALL`, absent never defaulted, `count` and `sum` over no entries 0, UCUM comparison across units, guideline sets and the injected clock | GDL2 where it speaks, FerroTASK's own design where it is silent (6) | Drools-style forward chaining; hash order |
| Maths | binary64 with a pure-Rust `libm` | identical results on every target (6.6) | the platform maths library |
| Terminology | `$subsumes` on the terminology server | the family terminology rule (5.4) | an embedded code system |
| Plan storage | FerroTASK's store | RM 1.1.0 has no `WORK_PLAN`; TP §8.3 (7.1) | TP compositions in the CDR |
| Transition table | Figure 13 as a closed table, its names as API verbs | Figure 13 and the table #105 patches into §6.2.3 (7.3) | an own vocabulary |
| Timeout and callbacks | a timeout abandons by default and never completes; callback edges per the §6.9.5.1 table; a callback with no Figure 13 edge from the current state recorded and posted to the performer, never chained; next states Figure 13 cannot reach refused at load, `TASK_WAIT` timeouts and `REMINDER`s included; a callback or `SYSTEM_NOTIFICATION` never cancels, a status mapped to cancelled posted to the performer; a non-blocking callback's or timeout's next state taken "with respect to the Task Group enclosing the current point of execution", abandoned the only value that loads; callbacks matched on a per-dispatch correlation id and the instance-level task id, never on `request_id` alone; the engine takes `commenced` and `done` by itself only on an automatic dispatch; global timeout required at deployment, running from activation and abandoning only what it unblocks (a reached task whose wait is armed and not exited, a blocking task awaiting its callback, an undecided `EVENT_GROUP`, `ADHOC_GROUP`, proposed choice or choice waiting under its `override_type`, a condition or decision group held after an unknown evaluation, a task or group a resume stops at, a held call), the plan's outcome by aggregation, a wait that begins at or after its instant unblocked as it begins, and a dispatch whose wait would begin then never sent, its task abandoned before dispatch | TP §4.6.3, §6.9.4.3, §6.9.5.1, §6.9.5.2 and §7.1.3; §6.9.5 as #60 patches it; never-list (7.3, 7.5) | a default timeout; completion by timeout |
| Scopes and group decisions | every wait, timer, timeout, subscription, callback expectation, pending proposal, claimable work item and held call belongs to one live scope (a task execution, a branch, a group, a task plan, the work plan), and leaving a scope leaves every scope inside it and disarms their arms in the same transaction, whatever the cause, as Table A gives each exit; a task whose scope is left otherwise than by its own end is closed: it keeps its state, takes no engine move and no dispatch, and its performer gets a notice and may record its outcome; a group with XOR logic decided by the first of the actions Table B gives its kind: an `EVENT_GROUP`'s first event, a condition or decision group's evaluation, the performer's choice where `override_type` allows override or on a condition or decision group whose evaluation is unknown, a performer commencing any task of a branch (an overridden one included), or a resume onto a branch, each a proposal when patient data fires it or, for a resume, can steer it, the load classifying such a resume as one; a resume that passes a group deciding nothing; a condition or decision group that matches no branch decided with no branch chosen, its tasks cancelled, a branch chosen against that result only where `override_type` allows override, and one whose evaluation is unknown held undecided for a performer's choice of a branch whatever `override_type` says, bounded by its own `timeout` and the global timeout; a group with no chosen or commenced branch taking the §7.3.1 algorithm's state over all its members, `cancelled` once they are terminal, never `Initial`; a stop at a task or group ending as soon as the node is released or terminal for any cause, the resume passing it in that transaction, and bounded by the global timeout; a group's own `timeout` and the global timeout decide nothing and abandon the first tasks of the undecided group, so the task plan's end leaves it; a cancellation decides nothing and holds its branch; concurrent decisions serialised on the group's scope row, the loser refused before it commences; the unchosen branches cancelled whole and disarmed as part of the decision; no automatic dispatch in an undecided group with XOR logic; every resume leaves the path it departs, on any trigger cancelling the tasks there and the intermediates it passes or traverses that nobody commenced, a group it passes left undecided with its tasks split the same way, a stop at a node it cannot traverse ended by the node's event or by the rule of section 7.8 ("The stop ends with its node"), never by `override`, and cancelling a commenced one only on a human action, holding on it otherwise until it is terminal through its performer or its callback, so no task it passes stays planned; every resume patient data can steer, through its trigger, a traversed condition or a passed wait, of any kind and whatever fires it, a proposal; a `CHOICE_GROUP.timeout` handler naming a state other than abandoned refused at load; and an alternate-path resume onto a cancelled branch enters the group again and takes `retry` at its location; a `wait = False` dispatch's callback and timeout armed in the task plan's scope, a next state of abandoned abandoning the task plan as Table A row 19 gives it | TP §4.6.3 as #113 patches it, §6.3.2, §6.7, §6.7.1, `CHOICE_GROUP.override_type`, §6.9.5.2, §7.1.3, §7.2.4, §7.3.1, §7.3.2 and §8.1.3; the scopes, the closed task and their invariant, the no-match decision, the hold on an unknown evaluation and the state of a group with no chosen or commenced branch are FerroTASK's own design (7.4, 7.5, 7.8, 8.3; upstream reports 25 and 26) | arms disarmed rule by rule; cancelling the open tasks of a left scope; deciding a group only on a first task; a proposal to cancel unchosen branches; dispatching every branch's first task on arrival; an unknown evaluation defaulted to a branch or to no match; `Initial` shown for a group whose members exist |
| Dispatch | hand-off to worklist; an external request always manual, posted inside the performer's dispatch to the endpoint configured for its organisation, with no class; system request and `system_call` automatic, to configured systems with `cdr.aql` and `gdl2.evaluate` built in as internal reads of class `logistics` called on any trigger, their `wait = True` callback produced by the engine, every operation declared in `systems` with one closed action class and confirmed at approval; an unattended call only for `logistics` on a workflow trigger, every other one a proposal a performer carries out under their own identity, the task left available until then; a `system_call` fired by a human action attended; a deny-listed class never called unattended; `query_text` registered as a stored query at deployment; an undeclared operation refused at load, and one removed after load holding the task | TP §7.2.1 to §7.2.3 as #61 patches them, `SYSTEM_CALL` as #103 patches it; the configured systems and their classes are FerroTASK's own design under owner decision 9 (7.6, 10.4) | an external call outside the automation policy; classifying only what is committed |
| Recall | per-artefact and global halt switches that stop evaluation and new instances at once, logged, with no redeploy; a halt holds the stored commit points, which are the engine's (A1 `logistics`, A2b, system tasks), each reconciled by key first and released or discarded only by an operator's recorded decision after the halt is lifted; a performer's commit is made only in the performer's own request and never stored | FerroTASK's own design (9.4, 25.10) | retirement as the only stop; committing pending points after a halt; holding human documentation; retrying a performer's commit under another identity |
| Store | PostgreSQL 18 or 19, verified TLS, `sqlx` | family line and TLS rule (8) | an embedded store |
| Post-quantum | owner decision 17: every TLS 1.3 key exchange offers X25519MLKEM768 first; FerroTASK's anchors, checkpoints, restore epochs, lost-instance records, journal entries and fork records are OpenPGP v6 signatures by ML-DSA-65+Ed25519 and a classical key stops the start; its user assertions and client assertions are ML-DSA-65 JWS; access tokens verify with ML-DSA alone by default; CDS client JWTs verify with ES384, RS384 or ML-DSA; AES-256-GCM, HMAC-SHA-256 with 256-bit keys and SHA-256 stay; every signature, digest, chain hash and sealed value names its algorithm | RFC 10024; RFC 9980 §2.1, §3.2; RFC 9964 §5; RFC 9881; NIST IR 8547 §3.2.2, §4.1.1 to §4.1.3; CDS Hooks 2.0.1 §JWT Signing Algorithm; the family's practice (26) | Ed25519 alone; ML-DSA for CDS clients only; a FerroTASK cryptography crate |
| Timers | claim, effect and mark in one transaction with `SKIP LOCKED` | exactly-once effect across replicas and restarts (8.3) | an in-memory scheduler |
| History | append-only, hash-chained; one signed aggregate head per interval, a Merkle root over every active chain head, published to an append-only sink; a fork accepted only at a signed restore epoch that supersedes the lost window's checkpoints and chains to the newest published head; ids and HMAC digests only, subject identifiers pseudonymised per EHR; one record serves audit, decision record and TP history | TP §10.1 permits history in the application; GDPR Art 4(5); RFC 6962 §2.1 (8.4, 8.5) | separate audit and history stores; one published head per instance; `ehds-logging` as the checkpoint sink |
| Erasure | crypto-shredding the per-EHR key, wrapped under a key held outside the store; run by the privacy role from the EHR id through the lookup key with nothing decrypted, the key-encryption key used only by `erasure reconcile`; queued only by a privacy-role request or a CDR `erase` event on the change feed; a candidate only from the CDR's existence check (`GET /admin/ehr-existence` on the reference CDR, scope `__ferroehr.ehr_existence`) read by the privacy role's own identity, none on a CDR without one, a dismissed candidate raised again only on a status change, a confirm citing the CDR's reference; complete in FerroTASK's store when the oldest backup holding the wrapped key expires (35 days by default); chains stay verifiable; the CDR's `workflow_id` erased by the CDR | GDPR Art 4(5), Art 17, Art 19; EHDS Art 8 (a restriction answers `404`): FerroTASK's own design (8.5) | deleting rows and breaking the chain; no erasure; erasing on a `404` |
| Input digests | HMAC-SHA-256 with a deployment key | a plain digest of a low-entropy value is reversible (8.4) | plain SHA-256; stored values by default |
| CDR access | one port; ITS-REST adapter; fixture adapter in the testkit | testability without a server (9.1) | direct client calls from the core |
| Change detection | the reference CDR's change feed as an extension, AQL polling as the baseline; both feed domains read and acknowledged; FerroTASK's own feed position, acknowledgements only after processing, the CDR's feed retention at least the backup horizon plus a week as a deployment requirement (the reference CDR defaults to `42d`); after a restore a replay with `?after=` and no acknowledgement below the floor the first cursor read gives, so no acknowledgement answers `409`; a `410` answered by the AQL reconciliation | ITS-REST has no feed; FerroEHR `outbox-feed.md` (9.3) | polling only; feed only; the CDR's cursor as FerroTASK's position |
| Restore | every control-plane change committed with its signed journal entry in a `journal_outbox` row, its gap-free sequence allocated by one advisory lock, and published to the sink in sequence order by the server's publisher, so the sink holds only committed changes and lags the store by at most the publish interval; a new timeline, a new cluster or a store behind the sink is a restore, found at start, on every tick and in every acting request; safe mode at once on a restore, as a stored row every replica honours (global halt, A2b suspended, no timers), an automatic failover included; one journal key per role, each entry type accepted only under its role's key; the signed restore epoch, then every sink entry above the store's head replayed by sequence, then erasures from the journal and the feed, then engine commit points reconciled and missing ones held; safe mode lifted by the clinical approver or administrator role after the restore report | FerroTASK's own design (8.5, 25.1) | serving straight after a restore; erasures read back from the audit record repository; appending each entry to the sink before its commit, which leaves orphan entries to void |
| Commit idempotence | intent with a deterministic key in `workflow_id`, reconciled by AQL | ITS-REST has no idempotency key (9.4) | blind retry |
| Identity | token exchange (RFC 8693) of the API caller's token from the CDR's authorisation server; for CDS Hooks the verified client's (`iss`, `context.userId`) mapped through an audited table to a CDR subject, a mapping change approved by a second administrator, a single-use FerroTASK user assertion of at most 5 minutes (`typ` `user-assertion+jwt`, `aud` the token endpoint URL, `cds_client` its one extra claim, no `acr`) as the `subject_token` (type `jwt`) with no `actor_token`, an issued token with `act` naming FerroTASK, scopes within the user's grant and FerroTASK's ceiling and `acr` only from the clinician's live FerroSMART grant, so no live grant means no cards and a login below the CDR's minimum means a logged `403`; the exchanged token cached per (client `iss`, subject, scope set); the service identity for background work and every engine commit, by `private_key_jwt` with mTLS where configured, outside the person-assurance minimum (listed in the reference CDR's `[[authz.strong_clients]]`), its `AGENT` the committer of every engine commit | RFC 8693 §2.1, §3, §4.1; RFC 7523 §3; RFC 8725 §3.11; RFC 9068 §2.2.1; EHDS Annex II 3.1; RFC 7519 §4.1.3; CDS Hooks 2.0.1 §Trusting CDS Clients; EHDS Art 8 and Annex II §3.2; never-list: FerroTASK's own design (9.5, 11.3) | a shared service account; `fhirAuthorization` as a user token; the client's JWT as `actor_token` |
| Automation | owner decision 9; A2b exactly the action classes `score` and `worklist_priority` (FerroTASK's own worklist ordering on declared (plan, task definition) targets, stored in its own table, never written to the CDR); every bound input present for any A2b output; a stored priority applied at read time only while its grant, artefact, switch and the CDR's declaration allow; a reset or contest pins the item until a clinician clears it; classified by an action class declared at upload and confirmed by the approver, RM class and trigger, failing closed; every external operation classified the same way in `systems` (7.6); every resume patient data can steer, through its trigger, a traversed condition or a passed wait, a proposal (7.8); the built-in internal reads `cdr.aql` and `gdl2.evaluate` run on any trigger with no proposal, their bound variables patient-derived, and a commit from their result checked where it is committed (10.1); the Art 22(3) hooks of override, point of view and contest; A2b enabled only with the controller's recorded basis and the reference to its Art 35 assessment; checked at load, run time and commit | GDPR Art 22(2), 22(4), 35(3); MDR Rules 11 and 22; TP "always advisory" (10) | configuration flags without engine checks; classification by RM class alone |
| Settings | a small TOML bootstrap file (listen address and TLS, store URLs, the journal sink, key and credential sources, the authorisation server and administrator claim, telemetry, the usage report) with `deny_unknown_fields`; every operational setting a typed, versioned runtime setting in the store, validated on write, journalled through the outbox, effective without a restart, approved by a second person by class, migrated by `ferrotask migrate`; safe defaults at first start | owner decision 16; FerroTASK's own design (25.11) | operational settings in the TOML file, renamed with each release; secrets in the store |
| `ADMIN_ENTRY` artefact reference | `LOCATABLE.feeder_audit` | RM 1.1.0 has `guideline_id` on `CARE_ENTRY` only: FerroTASK's own design (9.4) | `links`; `other_participations` |
| The engine's own moves | exactly the moves the patched §4.6.3 names: `enable` when availability holds (§6.2.3.2, §6.3.2, §7.1.2); a `TASK_WAIT.next_state` (§6.9.4.3); the `wait = False` completion, accepted on any dispatchable task, completing in TP history only and committing nothing clinical (§6.4.1, §6.9.5); underway on an automatic dispatch with `wait = True` (§6.9.5); the timeout transition, abandoned by default and the global timeout always, on the plan items it unblocks, or the state the timeout's handler names, such as suspended, never completed (§6.9.4.1, §6.9.5.1); a `REMINDER` or other `TIMER_WAIT` handler's next state (§6.9.3.1, §6.9.3.2, §6.9.4.2); the XOR cancellation of the branches a group decision leaves unchosen, choice groups included, cancelling every open task of those branches, none of them commenced, in the decision's transaction (§6.3.2, §7.1.3; the decision moments and the whole-branch scope are FerroTASK's own design); a resume's cancellations, on any trigger, of the tasks nobody commenced that it passes as intermediates, a task of a group it passes included, with no `wait_spec` (§7.2.4) or traversed (FerroTASK's reading of §7.2.4's "algorithm of cancellation"), or leaves on the path it departs, and of an underway task only on a resume a human action fires, a commenced task otherwise holding the resume with a worklist item until it is terminal through its performer or its callback (FerroTASK's own correction, written into the patched §4.6.3), every resume patient data can steer a proposal (§10.1), and its `retry` and `redo` on any trigger, a timer-caused resume included (§7.2.4), with the current-path re-run taking `retry` or `redo` on each finished task it reaches (FerroTASK's own design within §7.2.4); the closed list of automatic dispatches (an unattended `logistics` operation, a built-in system call, a `HAND_OFF`) | TP §4.6.3, §6.4.1, §6.5 and §6.9.5 as #113 patches them (7.3) | refusing spec-valid artefacts; an engine move §4.6.3 does not name |
| Errata and patches | the FerroTASK issues labelled `errata`, in FerroTASK's words, as the one record and the implementation profile, with no errata or profile file; `-U0` patches with attribution under `docs/specs/<corpus>/patches/<issue>-<slug>.patch`, applied only to an ignored build copy | CC BY-ND 3.0 allows no shared adaptation: FerroTASK's own design, revisited after the licence decision (14.1) | editing the vendored copy; publishing a patched text |
| API | own REST API plus CDS Hooks 2.0.1 with Feedback | no openEHR API exists (11) | FHIR `PlanDefinition/$apply` in FerroTASK |
| CDS Hooks answers | `200` with an empty card list only for a completed evaluation with nothing fired; `503` with or without `Retry-After`, `401`, `403` or `500` for every failure, logged, a CDR `401` or `403` answered `403`; no `412`, since FerroTASK reads no FHIR; no `systemActions`; p99 400 ms at the service with the exchanged token cached in memory | CDS Hooks 2.0.1 (empty cards, 4xx and 5xx, "on the order of 500 ms"); `reliability.md` (11.2) | empty cards on failure; `systemActions` for A1 |
| Art 8 | every user-facing CDR read on a token issued for the user; background reads under FerroTASK's service identity, which must be bound by every restriction on the EHR whoever it names; A2b unavailable unless the CDR declares that (the capability `ferroehr-restriction-binds-system` in its SMART discovery document), read once the CDR is reached and re-checked periodically; worklist items re-checked under the user's token at list time; an A2b output only with every bound input present; a CDR `404` for the EHR read as absent inputs | EHDS Art 8; FerroEHR `access_eval/directive.rs` binds a system caller's reads by every restriction and `smart/discovery.rs` declares it (11.3, 9.1) | a user-facing evaluation under the service identity; a `404` as a `500`; A2b on a CDR that lets scoped restrictions pass a system caller |
| Console | FerroUI, server-drawn; no direct identifier, no clinical value, no CDR or terminology error body (status, typed class and request id only) and no instance-to-patient resolution; its pseudonymised instance data role-gated and every view logged | owner decision 8; GDPR Recital 26; EHDS Art 2(2)(k) (12, 13.3) | a clinical viewer; an "open in EPD" action |
| Examples | vendored verbatim, kept out of the binary, judged against the text | owner decision 7 (14) | treating Cambio's outputs as the oracle |

## 20. Open questions

Each becomes a tracker issue, settled by the work of its milestone.

- **Q1. Loading ADL2 `TASK_PLANNING` archetypes and templates.** Settled:
  `openehr-adl` loads them into a definition library and validates them
  against the RM extended by the PROC TP class table, and a definition
  naming a template is checked against its OPT2 (section 4.3, #375).
- **Q2. The EL subset.** Settled: the subset is the one `openehr-lang`
  realises (section 5.1).
- **Q3. Units.** Settled: quantities in different units compare by UCUM
  conversion through `ferrobridge-fhirpath`'s `ucum` module, and units that
  do not convert give unknown (section 6.6).
- **Q4. ODIN GDL2.** Settled: `openehr-lang`'s `v1_1::odin` reader reads the
  ODIN form GDL2 §4.3.1 admits (section 4.3).
- **Q5. `$subsumes` in `ferrobridge-term`.** Settled: the crate carries
  `$subsumes` and `$validate-code`, and a server that lacks the code system
  or value set gives a typed evaluation failure (section 5.4).
- **Q6. The change-feed contract.** The reference CDR's feed wire, its grant,
  and the cursor FerroTASK keeps; the polling interval and its cost on a large
  CDR.
- **Q7. Hook patient to EHR.** The subject namespace mapping for
  `context.patientId`, and the case of a patient with no EHR.
- **Q8. The worklist access probe.** The cost of checking the user's access
  per EHR, and its cache lifetime.
- **Q9. Allocation.** How roles in tokens map to `TASK_PARTICIPATION.role`
  across the IdPs customers use.
- **Q10. The corpus literal syntax.** Exact parsing of the `*.test.yml`
  value forms (ordinals, coded text, quantities with precision). The clock
  sidecar format is settled (section 14).
- **Q11. External systems.** The wire shape of an organisation endpoint and
  of an operation's endpoint for `SYSTEM_CALL` systems beyond the two
  built in. Each operation's signature, its action class and the rule for
  calling it unattended are decided (section 7.6).
- **Q12. TP-VML iconography.** The terms of the draw.io palettes, before the
  console uses them.
- **Q13. Commit key placement.** Whether every customer template admits the
  `workflow_id` FerroTASK sets, and what happens when a template constrains it
  away.
- **Q14. Repeating plans at scale.** Window advance cost for long-running
  repeating plans (a diabetes plan repeating every three months for life).
- **Q15. RM generations.** The reference CDR defaults to RM 1.2.0 and emits
  1.1.0 beside it; whether FerroTASK's RM 1.1.0 compositions and AQL results
  round-trip unchanged against a 1.2.0 CDR.

## 21. Upstream reports

Each is an `upstream-report` issue on FerroTASK's tracker with what the
specification says, what FerroTASK does and the resolution an upstream would
need, and each carries the `errata` label (section 14.1), with a patch where the
text is wrong. By owner decision of 2026-12-09 nothing goes upstream for
now: the reports and the patches stay in this repository, and the issue is
the record. Every report has a milestoned implementation issue carrying
FerroTASK's decided, cited and tested behaviour (owner decision 10).

1. **TP:** §7.3.1 and §7.3.2 return `Initial`, and §6.2.3.2 says each task
   "starts in the initial state"; `TASK_LIFECYCLE` has no `initial` value (it
   starts at planned = 0). Patched by `99-task-initial-state.patch`.
2. **TP:** §7.1.3 evaluates "DECISION_GROUP.test"; the attribute is `value`
   (§6.7.5.6).
3. **TP:** §8.1.1 creates "an instance of EXECUTION_HISTORY" and §10.1 calls
   `EXECUTION_HISTORY` the root; the class is `TASK_PLAN_EXECUTION_HISTORY`
   (§10.2.1).
4. **TP:** §11.4.3 and §11.4.4 repeat `I_WORK_PLAN_DEFINITION` and
   `I_TASK_PLAN_MATERIALISED`; `I_WORK_PLAN_DEFINITION.plan()` returns
   `I_TASK_PLAN_DEFINITION`, which is never defined. Patched by
   `102-service-interface-classes.patch`, which includes the four distinct
   class descriptions.
5. **TP:** §5.3.3.1 `SYSTEM_CALL.definition` has the placeholder type `@@`;
   `PARAMETER_DEF.type` is `EL_TYPE_DEF` while §5.2 uses `EXPR_TYPE_DEF`.
   Patched by `103-system-call-definition.patch` (#103) and
   `226-type-definition-class.patch` (#226).
6. **TP:** `TASK_NOTIFICATION_RECORD.reciever` is a misspelling of `receiver`.
7. **TP:** the lifecycle transitions exist only in Figure 13; the text has no
   enumeration or table of them. Patched by
   `105-task-lifecycle-transitions.patch`.
8. **EL:** Appendix A includes
   `openEHR-antlr4/master/combined/src/main/antlr/ElParser.g4`, a path that
   does not exist, and the published page shows "Unresolved directive"; the
   grammar is at `reader_common/src/main/antlr/`.
9. **GDL2:** §6.1 links the grammar in `gdl-lang/gdl2`, a repository that
   answers 404; no normative GDL2 grammar is published. Patched by
   `107-gdl2-grammar-link.patch`, so §6.1 no longer promises one.
10. **GDL2:** §5.2.2.4 names the attribute `DATA_BINDING.bindings`; every
    example in the specification and the corpus uses `elements`.
11. **GDL2:** the expression grammar on the specification site predates the
    GDL2 function set (no `log1p`). Patched by
    `109-component-index-grammar.patch`, so the page no longer promises one.
12. **Licence statements:** the `specifications-*` repositories' `LICENSE`
    files say CC BY-SA 3.0; the published documents and the governance page
    say CC BY-ND 3.0 for specifications. No patch: a licence is the openEHR
    Foundation's decision, and FerroTASK cannot correct it (#110).
13. **TP examples:** the `openEHR/TP-examples` JSON does not conform to the
    model (`principal_performer` is a string where the model has
    `TASK_PARTICIPATION`; `description` a string where it has `DV_TEXT`).
    Patched by `111-task-plans-conform.patch`, which writes the four task
    plans in the form the patched model gives them.
14. **TP:** `CHOICE_GROUP.override_type = prohibited` conflicts with "the
    human (or other) performer always knows best" and "Tasks posted to be done
    by the system are always advisory" (§4.6.5). Patched by
    `112-override-type-prohibited.patch`.
15. **TP:** a `DISPATCHABLE_TASK` with `wait = False` is "Automatically
    advanced to completed" on dispatch (the §6.4.1 table; §6.9.5 says it
    "transitions to the completed state"). That records work as done
    with no confirmation that it happened, against §4.6.3's statement
    that task states are "entirely reliant on the system receiving input
    from performers", while the rest of the text gives the engine other
    moves too. Patched by `113-dispatch-without-wait.patch`, which makes
    §4.6.3 name every move the text gives the execution engine or the
    system itself, each with its section: `enable` (§6.2.3.2, §6.3.2,
    §7.1.2), the `TASK_WAIT.next_state` move (§6.9.4.3), the `wait =
    False` completion (§6.4.1, §6.9.5), underway on an automatic
    dispatch with `wait = True` (§6.9.5), the timeout transition to the
    state the timeout's handler names or else abandoned, the global
    timeout always abandoning (§6.9.4.1, §6.9.5.1), a `REMINDER` or
    other `TIMER_WAIT` handler's next state (§6.9.3.1, §6.9.3.2,
    §6.9.4.2), the XOR cancellation of the branches a group decision
    leaves unchosen, whole, at the moment each kind of group is decided,
    the performer's choice where `override_type` allows override, the
    performer's choice on a condition or decision group whose evaluation
    is unknown, a performer commencing any Task of a branch and a resume onto a branch
    included (§6.3.2, §6.7.1, §7.1.3), the cancellation of every branch
    of a condition or decision group that matches none (§6.7, §7.1.3),
    a resume's cancellations, on any
    input, of the Tasks nobody has commenced that it leaves on the path
    it departs or passes as intermediates, a Task of a Task Group it
    passes included, with no `wait_spec` or traversed (§7.2.4), and of
    an underway Task only on a resume a performer's action fires, a
    resume holding until each commenced Task it leaves or passes is in a
    terminal state, through its performer or the callback it awaits
    (§6.9.5), and a resume's `retry` and `redo` on any input, at a
    location earlier on the current path or on a branch another branch's
    choice cancelled (§7.2.4). §7.2.4 lets a resume traverse an
    intermediate and gives the traversed node no state, which would
    leave it `planned` and its group never terminal (§7.3.1), and it
    says nothing of the path a resume departs. Cancelling a traversed
    intermediate, read from the forward resume's "algorithm of
    cancellation", the cancellation on the departed path, leaving a Task
    Group the resume passes without choosing a branch, and the limit of
    all three to Tasks nobody has commenced unless a performer's action
    fires the resume, are FerroTASK's own correction, held to the rule
    that no input other than a performer's cancels clinical work in
    progress. The same patch has the `enable` of a parallel group's
    branches leave out the branches a condition or decision group does
    not follow (§7.1.3). §7.1.3 says a condition group proceeds
    "instantaneously, i.e. there is no wait state involved", while
    `CHOICE_GROUP.override_type` says that with a value other than
    `prohibited` "runtime processing must enter a wait state"; the
    patched §4.6.3 takes the second for such a group. §6.3.2 itself
    cancels only "the first Task in all remaining branches", which by
    §6.2.3.2's control-flow rule would make the second Task of each
    remaining branch available, while the same sentence ends
    "effectively cancelling the non-chosen branches"; the patched §4.6.3
    takes the second reading.
16. **EL:** the operator tables (LANG EL §5.2, normative by §5.2.2) put
    `or` above `xor`, the relational operators on one level and `not` below
    them. The grammar the appendix includes puts `or` and `xor` on one level
    at `767ce213` (`elOrBinop`), equality below comparison, and one `not`
    over a terminal above every binary operator. The grammar is the syntax:
    #114 patches the tables to it, and `openehr-lang` implements its levels.
17. **TP:** `TASK_GROUP.execution_rules` is a list of `EXECUTION_RULE`, a
    class with no attributes and the text "TODO: define detail" (§6.3.7.4),
    while §7.3.2 says a group's state is "affected according to these
    rules". Patched by `137-execution-rule.patch`.
18. **GDL2:** the published §5.2.2.3 says "The when assertions may only
    mention 'input' type variables", while §4.3.5 lets local variables be used "within
    assertions and assignments", and the class description of `RULE` admits
    "environment variables" in conditions. #138 patches §5.2.2.3 to one
    sequential reading (6.2.1).
19. **GDL2:** the GUIDELINE table and the §2.3 and §4 examples name the
    member `terminology`; the release's own example files and every corpus
    file name it `ontology` (#230).
20. **GDL2:** §4.3.3 and §4.4 put `use_template` in a `then`, which
    `RULE.then` and `STATEMENT` cannot hold (#231, patched by
    `231-rule-then-statements.patch`, 6.2).
21. **EL:** the text writes the syntax otherwise than the grammar it
    includes, and each difference is patched to the grammar: `--` and `|`
    comments where the grammar has `||` (#232), `choice in … :` condition
    chains where it has `when … ->` (#233), `{TypeName}` type references
    (#234), `attached (x)` where it has `∃ x` (#235), `Self` as a qualifier
    (#236), and three §5.4 decision-table examples that do not parse
    (#238). `ElLexer.g4` lexes `⇔` and `↔` with no production that reaches
    them (#237, no patch: the defect is in the grammar).
22. **EL:** the operator tables name `not()` and `modulus()`, which BASE
    names `negation` and `modulo` (#239, #240).
23. **EL:** more of the text's syntax is outside the grammar, each patched
    to it: `in` and `|` in the quantifiers where the grammar has `:` and
    `¦` (#287), `or else` (#288), `:=` assignments and declarations in the
    examples (#289), `[i]` item access where the grammar has the `item`
    call (#290), and the `++` and `--` date operators, lexed with no
    production (#291).
24. **EL:** the text defines agents (§4.6, #301), a `[expr]` selection
    syntax with lambdas (§4.4.7, #300) and agent-based functional
    equivalents of the quantifiers (§5.3.1, #299), none of which the grammar
    derives. The quantifier examples are patched to the grammar's
    quantifier; agents and selection have no equivalent and are removed.
25. **TP:** §7.3.2 applies the algorithm "to the chosen branch" of an
    `xor_one_path` group or a Choice Group and "to each commenced branch"
    of an `or_all_started` or `or_first_completed` group, and gives no
    state for a group with neither: an undecided group, one a resume
    passes or departs, one decided with no branch chosen, or an `or_*`
    group no performer has commenced. The algorithms then return
    `Initial`, which the patched §7.3 defines as the state before the
    members exist. No patch: FerroTASK gives such a group the §7.3.1
    algorithm's state over all its members, `cancelled` once they are
    terminal (section 7.4, #359).
26. **TP:** §7.1.3 follows "the first matching path" of a Condition Group
    and the first branch whose `value_constraint` contains the value of a
    Decision Group, while §6.7 makes the else branch optional, and gives
    no outcome when no branch matches or the evaluation is unknown. No
    patch for the outcomes: FerroTASK decides a no-match with no branch
    chosen, its tasks cancelled, a branch chosen against it only where
    `override_type` allows override, and holds an unknown evaluation for a
    performer's choice of a branch whatever `override_type` says, since no
    result exists to override, bounded by the group's own `timeout` and
    the global timeout (sections 7.4 and 7.5, #360). Patch 113 names that choice and the no-match among
    the moments §4.6.3 cancels branches, so both cancellations are engine
    moves on its closed list.

## 22. Owner calls

OC4, OC5 and OC9 to OC13 are decided as FerroTASK's own design:

- OC4 and OC5, the corpus constructs, adopted into the text by patch
  (section 6.7);
- OC9, value snapshots (section 8.4);
- OC10, publishing crates (section 15);
- OC11, the CRA support period (section 13.6);
- OC12, history retention (section 8.1);
- OC13, FHIR exposure (section 23).

OC6 is closed by owner decision 14 (section 14). The calls below remain
the owner's.

- **OC1. The intended purpose and the qualification rationale.** Sign-off of
  the wording in section 13.1 and a written qualification rationale against
  MDCG 2019-11 rev.1 Figure 1 by a regulatory professional, and whether to ask
  the IGJ for a view.
- **OC2. EHDS scope of the engine.** Whether the engine API "intermediates"
  priority-category data (Art 2(2)(k)). Whether FerroTASK is "general purpose
  software used in a healthcare environment", to which Chapter III "shall not
  apply" (Art 25(2), with Recital 38's "general-purpose middleware"), which
  section 13.3 weighs. And whether to declare FerroTASK an EHR system ahead
  of time with the family's `eehrxf` and `ehds-logging` components.
- **OC3. EHDS Art 8 per Member State.** The restriction handling of section
  11.3 checked against the Member State rules, starting with the Netherlands.
- **OC7. Hosting and liability.** The processor terms when Cadasto hosts
  (GDPR Art 28, EHDS Art 26(2) "offered as a service"), and the "not a medical
  device, no clinical content" statement in the licence and documentation
  against the Product Liability Directive (EU) 2024/2853.
- **OC8. The fork policy** once the outcome of the Task Planning licence
  change under the openEHR Licensing Changes Policy v1.0 is published: which
  maintained line FerroTASK follows (a third-party fork or FerroHEALTH's
  own), and how it is pinned (section 2.1).

## 23. What is outside

- **The Decision Language** (section 5.3), until openEHR publishes an
  execution model.
- **FHIR clinical reasoning** (`PlanDefinition/$apply`, CQL). FerroTASK runs
  openEHR artefacts. **Decision (OC13):** FHIR exposure of FerroTASK's state
  (`PlanDefinition`, `Task`, `CarePlan`) goes through FerroBRIDGE later and
  stays out of FerroTASK; FerroTASK keeps its own API and CDS Hooks, and
  takes `fhir-types` only for the FHIR resources CDS Hooks carries. FerroTASK's own
  design, the family's split of products by protocol.
- **A clinical viewer.** Clinicians see FerroTASK's outputs in their own EPD
  (section 12).
- **Clinical content.** Cadasto ships no guideline or plan for production use
  (owner decision 1); the examples are test material (section 14).
- **Resource allocation**, which TP leaves "TBD" (§8.2.3), and appointment
  booking, which TP places outside (§2.2.2).
- **Learned or statistical components** (owner decision 2).

## 24. Reuse

The owner's rule: FerroTASK reuses the family's published crates and never
duplicates them. A need a family crate covers is met through that crate. A
gap in one is an issue on its owning repository, fixed and released there,
and the FerroTASK work that needs it waits for the release (the family's
shared-crate rule). No FerroTASK module models, parses or speaks what a family
crate already does. Versions are pinned in `docs/VERSIONS.md` by the issue
that adds each dependency.

### 24.1 From FerroEHR: the openEHR crates

| Crate | What FerroTASK takes |
|---|---|
| `openehr-base` | the BASE foundation types (`Iso8601_*`, identifiers, `Interval`), the types EL literals and context variables carry |
| `openehr-rm` | the RM 1.1.0 types (`v1_1`) for compositions, entries, `OBJECT_REF`, `AUDIT_DETAILS` and data values |
| `openehr-its` | the canonical JSON codec, the OPT 1.4 reader (`opt14::from_xml`) that the GDL2 compiler resolves binding paths with at load (section 6.8), and the generated ITS-REST 1.1.0 client (`rest-client`), which is the production CDR adapter of section 9.1 |
| `openehr-query` | the AQL lexer, parser, typed AST and canonical printer: GDL2 bindings built as AQL trees and printed, stored queries parsed (section 9.2) |
| `openehr-sdt` | the Web Template and FLAT formats and RM instance checks: compositions built through the customer's template and checked before commit (section 9.4) |
| `openehr-adl` | ADL2 parsing, validation against the RM extended by the PROC TP class table, flattening and OPT2 compilation, for the TP definition library of section 4.3 |
| `openehr-am` | the AOM 1.4 and AOM2 models the OPT reader of `openehr-its` builds on |
| `openehr-term` | the openEHR terminology and its code sets (composition category, setting, ISM states) used in committed compositions |
| `openehr-lang` | the EL parser, type checker and evaluator over `ast::Expr` (section 5.1) and the ODIN reader for the GDL2 ODIN form (section 4.3) |
| `openehr-proc` | the generated Task Planning `definition` and `history` model, from FerroHEALTH's PROC BMM (section 4.1, FerroEHR #7361) |
| `openehr-cds` | the generated GDL2 model, from FerroHEALTH's CDS BMM (section 4.1, FerroEHR #7361) |

### 24.2 From FerroSYS, FerroSMART and FerroUI: the `ferrohealth-*` crates

| Crate | Home | What FerroTASK takes |
|---|---|---|
| `ferrohealth-config` | FerroSYS | the bootstrap file of section 25.11: file, environment, `--set`, `deny_unknown_fields` |
| `ferrohealth-secret` | FerroSYS | `_file` and environment secrets and secret strings for the store, CDR and terminology credentials, the HMAC keys of section 8.4, the lookup key, the anchor signing key, the three journal keys and the key-encryption key of section 8.5, and the user-assertion signing key of section 11.3 (a KMS is FerroSYS #622, section 24.5) |
| `ferrohealth-telemetry` | FerroSYS | the console and request log that carries the route template and never a body |
| `ferrohealth-health` | FerroSYS | the health indicator registry and lifecycle (store, CDR, terminology, scheduler) |
| `ferrohealth-server` | FerroSYS | the HTTP stack, TLS listener, bounded drain, `serve`, `config check` and `healthcheck`, with TLS 1.3 alone and X25519MLKEM768 first on the listener and in the provider every other rustls client takes (section 26) |
| `ferrohealth-openpgp-pq` | FerroSYS | the RFC 9980 ML-DSA-65+Ed25519 (algorithm ID 30) keys, certificates and detached signatures of the anchors, checkpoints, restore epochs, lost-instance records, journal entries and fork records of section 8.5, pinned exactly (section 26) |
| `ferrohealth-usage-report` | FerroSYS | the FerroPULSE usage report |
| `ferrohealth-perf` | FerroSYS | the perf gate against the previous release (section 16) |
| `ferrohealth-smart` | FerroSMART | the SMART App Launch 2.x resource server and its JWS verification, the CDS Hooks client profile `resource::cds_hooks` of section 11.2 (PR #1189, merged and not yet released, section 24.5), the RFC 7523 client assertion (`client::assertion`) FerroTASK authenticates with, and the RFC 8693 onward exchange of sections 9.5 and 11.3 |
| `ferrohealth-session` | FerroSMART | the operator console's sign-in (section 12) |
| `ferrohealth-ui` | FerroUI | the server-drawn console components, pinned exactly (section 12) |

### 24.3 From FerroAUDIT

| Crate | What FerroTASK takes |
|---|---|
| `ehds-logging` | one EHDS Annex II §3.2 access record per access to patient data, with its retention floor (sections 8.1, 11.5) |
| `ihe-atna` | the BALP `AuditEvent` sent to the deployment's audit record repository (section 11.5) |

### 24.4 From FerroBRIDGE

| Crate | What FerroTASK takes |
|---|---|
| `fhir-types` | the FHIR R4 resources CDS Hooks 2.0.1 carries in hook context (`draftOrders` and the like) |
| `ferrobridge-term` | the FHIR terminology client: `CodeSystem/$subsumes`, `ValueSet/$validate-code` and `ValueSet/$expand` for GDL2 `is_a`, and `ConceptMap/$translate` where a deployment configures it (section 5.4) |
| `ferrobridge-fhirpath` | taken for its `ucum` module (`Canonical`), through which quantities in different units compare (section 6.6); its FHIRPath evaluator is not used, since FerroTASK asks for no CDS Hooks `prefetch` (section 11.2) |

### 24.5 The family crate features FerroTASK needs

Each gap below is an issue on the crate's owning repository, filed with the
backlog of section 18, and no FerroTASK copy stands in for it:

- `openehr-proc` and `openehr-cds` (FerroEHR #7361, milestone v6.0.0): the
  FerroHEALTH-authored PROC and CDS BMMs and the crates generated from them
  (section 4.1), built by FerroEHR PR #7363. Both are on crates.io, at
  0.10.0 on 2026-12-10, and the GDL2 and TP model work of v0.0.2 and
  v0.0.3 takes them from there.
- `openehr-adl` and `openehr-proc` (FerroEHR, milestone v6.0.0), three
  pieces for the ADL2 TP definitions of section 4.3, all blocking #375:
  - **#7416, the class tables of `openehr-proc` and `openehr-cds`:**
    `openehr-adl`'s `ExtendedRmModel` validates an archetype against the RM
    extended by a package's class table (AOM2 RM adaptation), and
    `openehr-proc` emits none, so under the RM alone every TP archetype
    stops at VCORM.
  - **#7417, a regular-form primitive type name matched case-insensitively:**
    ADL2 §4.3 matches type names case-insensitively, and the regular form of
    a primitive may carry the primitive node id (ADL2 §4.5); `openehr-adl`
    reads `STRING[id9999]` as a complex object and raises VCOSU on three
    valid TP examples.
  - **#7418, an instance of a non-RM class model checked against an OPT2:**
    the conformance check of TP §4.5. `openehr-sdt` checks RM instances
    only, and `openehr-adl` checks no data.
- `ferrohealth-smart` (FerroSMART, milestone ferrosmart-v0.12.1), three
  pieces, all blocking the CDS Hooks work of v0.0.5:
  - **#1187, a CDS Hooks 2.0.1 client JWT profile in the resource server,
    done:** PR #1189 merged on 2026-12-09 and closed it, and it waits only
    for a release of the crate. It checks `aud` against the invoked
    endpoint URL, `iss` and `jku` against allow-lists, fetches a JWK Set
    only from an allow-listed `jku`, requires `kid` and `typ`, and records
    each `jti` in a replay store replicas can share. The verified client is
    a caller FerroTASK maps (section 11.3); its JWT is never forwarded.
  - **#1188, the client side of the onward exchange for an asserted user,
    done:** PR #1191 merged on 2026-12-09 and closed it, as
    `client::onward::AssertedUser` and `Onward::assert_user`, and it waits
    only for a release of the crate. `client::onward` sends a JWT user assertion the product signs itself
    (header `typ` `user-assertion+jwt`, `aud` the authorisation server's
    token endpoint URL). It sends it as the `subject_token`
    (`urn:ietf:params:oauth:token-type:jwt`) with no `actor_token`, and
    authenticates as the product. It refuses an issued token that does not
    name the asserted subject, lacks the `act` claim naming the product,
    grants a scope beyond the request (the configured ceiling) or outlives
    the assertion. The client also refuses a response carrying a refresh
    token, and its assertion carries no `acr`.
  - **FerroSMART #1190, the authorisation server's trusted assertion
    issuer, done:** PR #1192 merged on 2026-12-09 and closed it, as
    `[[ferrosmart.assertion_issuer]]`, for professionals only. FerroSMART's token endpoint takes as an exchange subject only
    an access token it issued and refuses an `actor_token`. The new server
    capability accepts a JWT subject token from a configured trusted
    assertion issuer, scoped per issuer by the subjects it may name, the
    audience and the scopes. It checks the assertion's signature, its header
    `typ` `user-assertion+jwt`, its `aud` against the token endpoint URL, an
    `exp` at most 5 minutes ahead and its single use. It issues a token
    naming the subject with an `act` claim naming the issuer, and scopes
    within the subject's own grant and the issuer's ceiling. It exchanges
    only for a subject holding a live grant of their own with a
    `Practitioner` or `PractitionerRole` `fhirUser`. The token carries the
    `acr` of that grant and no other. It carries no purpose-of-use override, no break-glass and no
    refresh token, and it lives no longer than the assertion. It is off unless configured, and the existing
    SMART flows stay as they are.

  An authorisation server without the third piece cannot serve FerroTASK's
  CDS Hooks users, and evaluation fails closed (section 11.3).
- `ferrohealth-smart` (FerroSMART #1193, milestone ferrosmart-v0.12.1): a
  test of an ML-DSA-65 `user-assertion+jwt` at the trusted assertion issuer
  and of an ML-DSA-65 CDS client JWT, and the user assertion held to the
  client assertion algorithms. Both code paths already take an ML-DSA key,
  so FerroTASK does not wait on it; the issue is what shows them safe in the
  family's inventory (section 26).
- `ferrohealth-secret` (FerroSYS #622): a key-encryption key held in a KMS,
  with data keys wrapped and unwrapped there. Until it ships, FerroTASK
  takes the key-encryption key as a `_file` secret or an environment value
  (section 8.5).
- The reference CDR (FerroEHR, milestone v6.0.0): **#7364**, the access
  record names the `act` chain of a delegated token for every user, not
  only one bound to a party (section 11.3). FerroTASK's design does not
  wait on it; until it lands, the record of an unbound user says the
  access was delegated without naming FerroTASK. The other CDR surfaces
  FerroTASK uses are on FerroEHR main: the system caller bound by every
  restriction and the `ferroehr-restriction-binds-system` capability
  (section 11.3), `[[authz.strong_clients]]` (section 11.3), the feed read
  `?after=` with its `410` below the pruned horizon, the erasure tombstone
  served to every granted reader and the `42d` default feed retention
  (section 9.3), and `GET /admin/ehr-existence` (section 8.5). They reach
  FerroTASK's deployments with FerroEHR v6.0.0.

## 25. Operations

No specification governs anything in this section: each decision is FerroTASK's own
design, recorded here so that the product is complete from its first
releases.

### 25.1 Backup and restore

The store is backed up with PostgreSQL point-in-time recovery: base backups
and the archived WAL, kept for a horizon the operator records in the
`retention` runtime setting (section 25.11), 35 days by default. That horizon is also the time an erasure takes to be complete in the
backups, since a backup older than the erasure still holds the wrapped key
(section 8.5). A restore brings back a store that is behind the CDR and,
when the sink took an entry after the restore point, behind the
out-of-store sink of section 8.5.

**Fencing, a deployment requirement.** On any failover the deployment
fences the old primary before the standby is promoted, so the old primary
commits nothing after the promotion (for example through the cluster
manager's fencing, or by revoking its network or storage access).
FerroTASK cannot see an unfenced old primary. Its commits after the
promotion fork the journal (section 8.5), which keeps the deployment in
safe mode until the signer resolves the fork as below. The deployment
guide states this requirement. FerroTASK's own design.

**Safe mode.** The server runs the check of section 8.5 at every start,
on every scheduler tick and in every acting request. When a replica finds
a restore, it enters safe mode at once: it stops acting, and commits a
"safe mode entered" entry with the `safe_mode` row, which records the
replay window. A restore epoch run before the server enters safe mode in
the same way. A server that is already running when the store is
restored, as after an automatic failover to a promoted standby, enters
safe mode at its next tick or acting request, and `restore-anchor` then
runs after the fact. In safe mode the global halt is on, every A2b grant is suspended and no timer
fires. Safe mode is that stored row, so every replica reads it at start
and again in the transaction of every evaluation, timer claim, commit and
A2b application, and a restart or a new replica stays in safe mode. Only
the lift entry clears it. The API still answers, so performers can record
their work and the operator, approver and privacy roles can act. Until
step 2 has replayed the journal, the only control-plane changes accepted
are the recovery steps below and halts. Hook calls answer `503` with no
`Retry-After` (section 25.10).

**Recovery.** The steps run in this order, each after the one before is
recorded:

1. **The restore epoch.** After every restore, of any kind, the operator
   has the signer role run `ferrotask restore-anchor`: before the server
   starts, or, when the running server found the restore itself, once it
   is in safe mode. Run before the server, its entry enters safe mode, so
   the server starts in it even after a snapshot that kept the cluster
   identity and left nothing behind the sink (section 8.5). It signs and publishes a restore epoch recording the restored heads, the
   checkpoints it supersedes and the lost window, chained to the newest
   published head (section 8.5). Verification accepts a fork only at such
   an epoch. The decision records of the lost window are gone, and the
   explanation endpoint answers "record lost in restore at T" for them
   (section 11.4).
2. **The journal.** The server, as the application role, replays from the
   sink the entries of the replay window the `safe_mode` row records, by
   sequence: every entry above the store's `journal_head` at the restore,
   up to the sink's highest when safe mode was entered. Each is a change
   that committed on the lost store (section 8.5). Each is applied under
   its original sequence, with its outbox row written already marked
   published, and writes no new journal entry, so the sink holds each
   change once; `erasure replay` applies the privacy entries of step 3 the
   same way. The store's own rows that the sink already holds, as after a
   restore between a commit and its mark, are marked by the publisher's
   test of section 8.5, and the entry that entered safe mode, allocated
   above the sink's highest, appends after them. The server refuses any
   entry signed under another role's key. The privacy entries of the
   window are re-applied by `erasure replay` in step 3. A signer entry of
   the window, a restore epoch of an earlier restore, is already in the
   sink as a published head. Every artefact upload (from the bytes the entry
   carries), halt and its release, grant enablement and withdrawal,
   approval and retirement, `deployment` change, `user_mapping` change and
   `worklist_priority` reset, pin clear, contest and reviewer's outcome of
   the lost window is applied again, and the restore report records the
   window as replayed. A recall, a withdrawal, a retirement, a pin or a contest
   made in the window therefore holds again. An artefact uploaded in the
   window whose OPT the CDR now serves with another hash is refused as
   section 6.8 says, and a deployment that names it serves nothing.
3. **Erasures.** The erasures of the lost window come from the journal and
   the CDR's feed, never from the audit record repository. The server
   queues the journal's erasure requests and the feed's `erase` events from
   the restored `feed_position` (section 9.3); in safe mode the feed reader
   moves no position. The privacy role then runs `ferrotask erasure
   replay`. It re-applies the journal's candidate confirmations and
   dismissals, drains the queue as `erasure run --pending` does, and
   commits a journal entry that the replay is complete.
4. **Commit points.** The server reconciles each engine commit point with
   an intent and no outcome by AQL against the CDR, by its deterministic key
   (section 9.4). A found composition is recorded. A missing one is held
   under safe mode's global halt, and an operator releases or discards it
   after the lift (section 25.10). An erased subject's points went with its
   erasure in step 3. A commit made in the lost window has no point in the
   restored store. When re-processing derives its key again, the check
   before every write of section 9.4 finds and adopts it. For performers,
   before the worklist offers a task of a restored instance, it asks the
   CDR by AQL for compositions whose `workflow_id` names that task, and
   records a task the CDR shows done as completed with the found version.
5. **Plans.** Timers are recomputed from state: every due instant is
   derived again from the restored plan instances, their activation
   instants, their runtime windows and their live scopes (sections 7.5
   and 8.3), instead of the restored `timer` rows, so no timer of a left
   scope is armed again. They fire only after the lift.
6. **Lost work.** An event read in step 3 whose composition carries a
   `ferrotask` `workflow_id` naming an instance the store does not hold
   shows work done in the lost window. Such instances cannot be
   reconstructed. Their entries stay in the CDR, and FerroTASK never
   restarts them by itself. The signer role runs `ferrotask restore-anchor
   --lost-instances`, which signs the lost-instance record of the restore
   epoch (section 8.5). The console shows them as lost, with their
   artefacts and the CDR entries that name them, and the operator decides
   whether to start a new instance.

**A journal fork.** When the publisher reports a fork (section 8.5), no
step resolves it by itself. A human reviews the store's rows and the
sink's entries from the fork point, and the signer role then runs
`ferrotask journal resolve-fork`. The sink stays authoritative: the
command extends the replay window so step 2 replays the sink's entries the
store lacks, marks the forked row and every later unpublished row
superseded, logs them, and publishes a signed fork record listing them.
The operator re-applies any superseded change still wanted through the
normal API, and the privacy role makes each superseded erasure request
again. The publisher then resumes, and the lift can be published.

**Leaving safe mode.** The server writes a restore report: the epoch, the
replayed journal entries and any it refused, the unpublished window whose
changes are lost (section 8.5), the erasures run, the held
commit points, the artefacts refused for a changed OPT, the lost
instances and the entries a fork record superseded. After reading it, the clinical approver or administrator
role lifts safe mode through the halt API (section 25.10). The lift is a
journal entry that writes the lifted `safe_mode` row. It releases safe mode's global halt and the A2b suspension,
while a halt the journal re-applied stays on until it is released on its
own. Timers then fire in due order, and the feed reader reads from the
restored position as usual, so the events of the lost window re-trigger the
plans and subscriptions they touch.

**Anchors and keys** come back with the store; the anchor key, the HMAC
keys and the key-encryption key that wraps the per-EHR keys live in the
secret store, outside the backup (25.9).

**On a CDR without a positioned feed.** The reference CDR serves the feed
from a named position (section 9.3). On a CDR that serves only the events
after its cursor, step 3 reads no `erase` event of the lost window from the
feed. The journal still holds every erasure request it queued in the
window, those from feed events included. An `erase` event parked in
`erase_event_pending` during a sink outage is not journalled, and the feed
position has moved past it, so a store lost during that outage loses it
until a reconciliation or a privacy-role request finds the EHR. A
positioned feed replays such an event from the restored position, which is
why a production deployment needs a CDR that serves one. The restore re-runs
the lost window's subscriptions by the AQL poll over
`commit_audit/time_committed` from the restore point. It finds lost
instances by an AQL query for `ferrotask` `workflow_id`s committed in the
window. A `410` from a CDR whose feed retention is shorter than the lost
window takes the same path, and the restore report says so (section 9.3).

### 25.2 One deployment per tenant

FerroTASK has no in-process tenancy. One deployment serves one organisation:
its own store, artefacts, grants, deployment switch, keys and configuration,
the family pattern. A hosting operator runs one deployment per customer.

### 25.3 Time zones

Each deployment has one IANA time zone, a runtime setting (section 25.11)
that a timer reads when it is created, and the tz database is
pinned with the release, so a rule change is a release and no host update
changes it. A timer is stored as a UTC instant together with the local rule
it came from (the zone, the local time, the recurrence), so a recurring
local time is recomputed per occurrence. A local time that falls in a
daylight-saving gap moves forward by the gap (02:30 on a spring-forward
night fires at 03:30); a local time that falls in an overlap takes its
first occurrence.

### 25.4 One clock for timers

PostgreSQL's clock is the one clock for timer claims (section 8.3): a timer
is due by the database's time in the claiming statement, so skew between
replicas cannot fire a timer early or twice. Each replica's own clock is
used only for logs and metrics.

### 25.5 Card and worklist language

CDS Hooks 2.0.1 carries no locale. Card and worklist text comes from the
guideline's term definitions (GDL2 §3.2 requires translations) in the
language set per CDS client, falling back to the deployment default and
then to the guideline's original language (section 11.2). The REST API
takes the same per-client setting. Both are runtime settings (section
25.11).

### 25.6 Rate limits

On top of `ferrohealth-server`'s request limits, each CDS client and each
API client has a concurrency limit on evaluations, a runtime setting
(section 25.11). A call over the limit
answers `503` with `Retry-After`. AQL polling (section 9.3) runs at a
configured interval with a bound on queries in flight, so FerroTASK's load
on the CDR has a ceiling.

### 25.7 Observability

Metrics and traces go out through `ferrohealth-telemetry` over
OpenTelemetry: evaluation counts and latencies per artefact, timer lag,
commit-point outcomes, CDR and terminology call latencies and errors,
CDR values under a terminology id the mapping does not name, per id
(section 5.4), entries an `is_a` found uncoded or absent, per artefact and
binding (section 5.4), unknown values an evaluation left uncommitted, per
artefact (section 6.3), and queue depths. The CDS Hooks latency is measured against its budget of p99
400 ms at the service (section 11.2). No metric label, span attribute or log line
carries a clinical value, an EHR id or a token.

### 25.8 When the CDR or the terminology server is down

- Calls are retried with bounded exponential backoff and jitter, and every
  attempt is in the history.
- An engine commit point whose retries run out moves to a visible
  `commit pending` state. The operator console shows it with the last CDR
  status, typed refusal class and request id, never the error body
  (section 9.1). It is never dropped. It is retried on the next schedule or
  by an operator action, with reconciliation (section 9.4) before each new
  attempt.
- A CDS Hooks call answers `503` with `Retry-After` and logs the reason,
  never an empty card list (section 11.2); a timer-driven evaluation is
  retried as a timer.
- Change events missed during an outage are recovered from FerroTASK's own
  feed position (section 9.3), or from the AQL poll watermark, each of
  which only moves forward once the events behind it are processed.

### 25.9 Keys

Every HMAC digest and every signature records the id of the key that made
it and its algorithm (section 26). The digest keys are `[[keys.digest]]`
entries of the bootstrap file (section 25.11), each an id with its
`secret_file`, and `[keys] current_digest` names the one that digests. A
rotation adds a new current key; a retired key stays for
verification only, for at least the retention period of the records it covers,
and never makes a new digest or signature. A compromised key is retired at
once, and the records it covers are marked in the console as digested with a
compromised key. Keys live in the secret store through `ferrohealth-secret`,
as `_file` secrets or environment values: the HMAC keys, the lookup key,
the anchor signing key, the three journal keys and the key-encryption key
of section 8.5, and the key that signs the user assertions of section 11.3.
The anchor and journal keys are RFC 9980 ML-DSA-65+Ed25519 Transferable
Secret Keys, the user-assertion and client-assertion keys ML-DSA-65 keys,
and every HMAC, lookup and key-encryption key 256 bits (section 26). A KMS for the key-encryption key waits on FerroSYS
#622, which adds one to `ferrohealth-secret`. Rotating the key-encryption key
rewraps every per-EHR key in one transaction, and the old key is destroyed
once the oldest backup that needs it expires. Rotating the lookup key is
one job, `ferrotask keys rotate-lookup`: holding the subject-key lock in
exclusive mode (section 8.5), so no new `subject_key` row is inserted
meanwhile, it sets the
`lookup_key` row to the new key's id, then decrypts each `subject_key`
row's EHR id and re-indexes the row under the new key with its key id. New
rows take the new key from that commit on every replica, and erasure
searches under every retained lookup key throughout. The old lookup key is retired only after the job
completes, and then stays until the oldest backup indexed under it
expires.

### 25.10 Running plans and new versions

There is no live migration. A running instance finishes on its immutable
artefact version, and a new version applies to new instances. An operator
may terminate an instance and start a new one on the new version; the old
instance is abandoned (section 7.2) and the two histories link to each
other. Retiring an artefact stops new instances and new evaluations from
hooks and the API, and an evaluation already running finishes. Instances
already running continue to their end on the artefacts they were
materialised with, so a `gdl2.evaluate` in such an instance still evaluates
the retired guideline. Any A2b grant on the retired hash stops with the
retirement.

**Halt switches for a recall.** A recall needs more than retirement, so
FerroTASK has a per-artefact halt and a global halt, set through the API by
the customer's clinical approver or administrator role and shown in the
console. A halt takes effect at once, with no redeploy:

- every evaluation of the halted artefact (all evaluations, for the global
  halt) is refused;
- a hook call to it answers `503` with no `Retry-After`, and a
  `gdl2.evaluate` on it fails as a system request;
- no new instance of a halted plan is materialised or activated;
- the timers of its running instances are held and shown as halted, while
  performers can still record their work.


A halt also holds the commit points the halted artefact generates by
itself, which are the engine's (section 9.4): its A2b outputs, its A1
`logistics` outputs and the outputs of its system tasks. It holds those in
`intent` or `commit pending`, and every new one whose decision record names
the halted hash. None of them reaches the CDR while the artefact is halted.
A performer's commit is no stored commit point (section 9.4), so a halt
never holds it. A capture data set or a performed task's entries go to the
CDR as usual, under the performer's identity, and no operator can discard
them. A recall stops the artefact's automated outputs, never a person's
documentation.

An `intent` point may already be at the CDR when the halt reaches it,
since its call may be in flight. Before holding it, FerroTASK reconciles it
by its key (section 9.4). A composition found is recorded as committed,
with its version, and the point is never held or discarded. Only a point
the CDR does not hold moves to `held`, shown in the console. After lifting
the halt, and only then, an operator decides each held point: release it,
which commits it after the same reconciliation, or discard it with a
recorded reason. Lifting a halt never commits a held point by itself. Each
decision is a history record and an audit record.

Each halt and each release is a history record and an audit record naming
who set it and why. Releasing a halt fires the held timers in due order.

### 25.11 Settings: a bootstrap file and runtime settings

No specification governs this: FerroTASK's own design (owner decision 16,
2026-12-09). A product that keeps every setting in its TOML file asks every
operator to rewrite that file each time a release reshapes an operational
setting. FerroTASK splits its configuration in two, so the file stays
stable and the operational settings change at run time.

**The bootstrap file.** The TOML file holds only what a process needs
before it can reach its store and admit its first operator. It is read
through `ferrohealth-config` (the file, `FERROTASK__` environment
overrides, `--set`, and `_file` secrets through `ferrohealth-secret`),
keeps `deny_unknown_fields` and stays small. Every secret FerroTASK holds
lives in the bootstrap file or the environment and never in the store: a
setting row is journalled to the sink (8.5) and copied into every backup,
so it carries no credential and no key.

**Runtime settings.** Every operational setting is a runtime setting: a
row of the `setting` table (8.1), one current row per settings group. Every
replica reads it. It is changed through the settings routes of the REST
API and the operator API (11.1) and through the console (12), validated on
write against a typed, versioned schema, and journalled as a control-plane
change through the outbox (8.5), so a restore and its journal replay bring
the settings back with the rest of the control plane, and the access record
names every change.

**Every section, decided.**

| Section or setting | Kind | Why |
|---|---|---|
| `profile` | bootstrap | decides how the process reads its own secrets (`production` refuses an inline secret) before anything else runs |
| `[server]`, `[server.tls]` | bootstrap | the listen address, TLS, request limits and drain of `ferrohealth-server`, bound before the store is reached |
| `[telemetry]` | bootstrap | the console filter and the OTLP export, needed to report a start that fails |
| `[store]` | bootstrap | the application, owner and retention store URLs with their `_file` secrets, and the pool size: how the process reaches the settings at all |
| `[journal] sink` | bootstrap | the location of the published-head sink (8.5); a restore checks the store against it, so it cannot live in the store it checks |
| `[keys]` | bootstrap | every key source: the digest keys and the current digest key (8.4, 25.9), the lookup keys, the key-encryption key, the process role's journal key, the anchor signing key and the user-assertion key (8.5, 11.3), each of the algorithm section 26 requires; keys never enter the store |
| `[credentials]` | bootstrap | the service identity's client key and mTLS certificate for the CDR (9.5), the privacy role's own CDR client credentials (8.5), and the client credentials of the terminology server and of each external system, as `_file` secrets |
| `[auth]` | bootstrap | the authorisation server issuer and audience the resource server trusts (11.5) its `post_quantum_only` switch (26), and the role claim that names the administrator: without them no operator can sign in to make the first change |
| `[usage_report]` | bootstrap | the FerroPULSE switch of `ferrohealth-usage-report`, read at start and off in every test lane |
| `terminology` | runtime | the terminology server URL and FHIR version, the versioned id-to-URI mapping (`systems`) with its code URI prefixes, and `translate` (5.4); its credentials are under `[credentials]` |
| `decision_record` | runtime | `value_snapshots` (8.4), a privacy choice of the controller |
| `automation` | runtime | `unattended_clinical`, the A2b deployment switch (10.2), beside the grants and approvals already in the control plane |
| `retention` | runtime | the periods per table group, artefact kind and data category, the floor with its Art 5(1)(e) assessment reference (8.1), the backup horizon the operator keeps (8.5, 25.1), which decides when a retired key may be destroyed (25.9), and through the default history period the sink's retention (8.5) |
| `journal` | runtime | `publish_interval`, how often the publisher runs besides after each commit, and `segment_interval`, how often a new sink segment opens (8.5) |
| `cds_clients` | runtime | each trusted client: its `iss`, its `jku` allow-list or key set, the clock tolerance and its card language (11.2, 25.5); the user mapping stays its own control-plane table (11.3) |
| `cdr` | runtime | the ITS-REST base URL, the `subject_namespace`, the scope ceiling of the token exchange, the interval at which the declared capability is read again, and the AQL poll interval with its bound on queries in flight (9.3, 9.5, 11.3) |
| `systems` | runtime | the endpoint of each organisation an `EXTERNAL_REQUEST` names, keyed by its `external_ref`, and the systems a `SYSTEM_REQUEST` or an `EVENT_ACTION.system_call` reaches, each with every operation FerroTASK may call: its endpoint, its signature and its one action class; every one of them may send callbacks (7.6, 10.1, 11.1) |

| `limits` | runtime | the evaluation concurrency per CDS client and per API client (25.6); the HTTP request limits stay under `[server]` |
| `locale` | runtime | the deployment's default card and worklist language (25.5) and its IANA time zone (25.3) |
| `roles` | runtime | the role claims that name the clinical approver, the privacy officer, the operator and the reviewing role, and the author identity table of 10.2; the administrator claim is bootstrap |
| deployments, approvals, grants, halts, user mapping | runtime | already control plane, each in its own table (8.1), unchanged |

The sections `[terminology]`, `[decision_record]`, `[automation]` and
`[retention]` and the key `[journal] publish_interval` leave the bootstrap
file; `[decision_record] keys` and `current_key` move to `[keys]`. No
compatibility path is kept for the removed keys: an old file is refused
with each unknown key's path.

**Effect without a restart.** Each replica holds the current settings as
one immutable snapshot with its settings version. A committed change sends
a PostgreSQL `NOTIFY` in its own transaction, and each replica also reads
the newest version on every scheduler tick, so a replica that missed a
notification is behind by at most one tick. Every request reads the
snapshot once at entry and keeps it to its end. Where a stale snapshot
could do harm, the acting transaction reads the row itself: an A2b
application and an engine commit read the `automation` row in their own
transaction, so switching A2b off stops the next A2b action on every
replica. A change of the terminology mapping that changes a URI an
artefact resolves makes that artefact's program a changed program, refused
until it is compiled and approved again (5.4). A new terminology server or
CDR URL applies to the next call, and a call in flight finishes against
the old one. A time zone change applies to timers created after it, since
each timer keeps the rule and zone it came from (25.3).

**Validation before storage.** Each group has a typed schema in the server
crate, versioned by the settings schema version, with every field typed
and every unknown field refused. A write names the group, the settings
version it replaces (`If-Match`) and the new value. The server checks
types, ranges and cross-references, such as an IANA zone in the pinned tz
database, a BCP 47 language tag, an `https` URL, a retention period at or
above the floor, a terminology id spelled once, a role claim no two roles
share, and the CDR declaration of section 11.3 before `unattended_clinical`
turns on. It refuses an invalid value with `422` and every failing field
path before anything is stored, and answers `412` to an `If-Match` that
names an older version. A valid write commits the row, its outbox entry
and its access record in one transaction. Approving a pending proposal
validates it again against the settings current at that moment.
`ferrotask artefact check` reads the settings from the store it is pointed
at, or from a settings document in the same schema for an offline check:
a JSON object with `schema_version` and every group under `settings`, a
missing group at its default. It names the artefact's kind (`--kind gdl2`)
and takes the OPTs its bindings resolve against as files (`--template`,
once per template, each keyed by the `template_id` it states), so it reads
no CDR; it prints the load report of section 6.8 and exits 1 when the
artefact or the settings document is refused. FerroTASK's own design.

**Schema changes are migrations from v0.1.0 on.** Until then a group's
schema changes in place and a database is recreated, as the store's schema
is (section 8). From v0.1.0, a release that changes a group's schema ships
a migration of the stored rows from the previous schema version.
`ferrotask migrate` runs the settings migrations after the store
migrations, one transaction per group, each journalled as a control-plane
change (the group, the schema version from and to) under the application
journal key. Each transaction takes the settings write lock and reads the
group's current row again, so a row approved after the migration was
planned is migrated in its turn and never overwritten. It runs the
publisher for its own rows before it exits, as every CLI that writes a
control-plane change does (8.5). A replica refuses to serve settings of a schema version it
does not know and says so in its health document. No release renames a
TOML key to reshape an operational setting, and no release note asks an
operator to rewrite a file for one.

**Who may change what.** The customer's people act under the roles the
resource server reads from their token, mapped through the `roles` group
and the bootstrap administrator claim. A change that widens what the
engine does or reads needs a second person; a change in the safe direction
takes effect on one person's act.

| Class | Groups and changes | Who |
|---|---|---|
| Operational | `journal`, `limits`, the default language and a client's card language | one administrator |
| Security | `cds_clients` (adding a client or key, widening an allow-list), `cdr`, `systems`, `roles` | proposed by an administrator, effective when a second administrator who is not the proposer approves, as for `user_mapping` (11.3) |
| Clinical safety | `terminology`, the time zone, `automation` | proposed by an administrator or a clinical approver, effective when a clinical approver or a second administrator, neither the proposer, approves; turning `unattended_clinical` on needs a clinical approver (10.2) |
| Privacy | `retention`, `decision_record` | proposed by an administrator, effective when the privacy officer, who is not the proposer, approves; lowering the floor also records the assessment reference (8.1) |
| Safe direction | turning `unattended_clinical` off, removing a trusted client, key or external system | one administrator or clinical approver, at once |

Every proposal, approval, refusal, withdrawal and change writes an access
record through `ehds-logging` and an operator audit record, and each
committed step is a control-plane journal entry (8.5). While the sink
cannot be written, a setting change is refused as every control-plane
change is (8.5). A deployment therefore needs two people in the
administrator role before it can trust a CDS client, as it already does
before it can map a user.

**Safe defaults at first start.** `ferrotask migrate` seeds every group at
its first schema version as one journalled change, signed under the
application journal key the bootstrap file names (`[keys] journal_file`,
made by `ferrotask keys journal-key`), and the health document names each
group that still holds its default (the `settings_at_default` fact of
`/health/info`, beside `settings_version`; a `settings` readiness indicator
is down while a replica cannot serve its settings):

- A2b off;
- no trusted CDS client, so no service call is trusted and no card goes
  out;
- no CDR URL, so the CDR readiness indicator reports it unset and nothing
  evaluates against a CDR;
- the shipped id mapping of 5.4 and no terminology server, so an artefact
  whose `is_a` needs a call is refused at load;
- no external system;
- retention three years with a three-year floor, a 35-day backup horizon,
  and value snapshots off;
- a 2-second publish interval and a one-month sink segment;
- no time zone, so a plan with a timer in local time is refused at
  materialisation until one is set;
- no default language, so text falls back to the guideline's original
  language;
- no role claim besides the bootstrap administrator's, so no clinical,
  privacy or reviewing step can be approved until the roles are set.

## 26. Post-quantum

**Owner decision 17 (2026-12-09):** FerroTASK is post-quantum safe from the
start, the same way the family already is, with the family's choices and
crates and no copy of them. This section records each choice and its
ground; sections 8, 9.5, 11.2, 11.3, 11.5, 24 and 25.9 apply it. Where a
use cannot be made safe, it says so and why. The machine-readable inventory
of every cryptographic use, its README badge and the tests behind each safe
row are #279, as FerroEHR and FerroSMART keep theirs.

### 26.1 The sources

- **NIST IR 8547 (final, October 2026), Transition to Post-Quantum
  Cryptography Standards.** ECDSA, EdDSA and RSA signatures (§4.1.1, Table 2)
  and finite-field and elliptic-curve key establishment (§4.1.2, Table 4) are
  deprecated after 2030 and disallowed after 2035. Symmetric primitives that
  give at least 128 bits of classical security "are believed to meet the
  requirements of at least Category 1 security" (§4.1.3); AES-256 is
  Category 5 (Table 6), and SHA-256 is Category 2 for collisions and 5 for
  preimages (Table 8). A dual signature, "two or more signatures on a common
  message" whose verification "requires all of the component signatures to
  be successfully verified", is accommodated "provided that at least one
  component digital signature algorithm is NIST-approved" (§3.2.2).
- **RFC 10024 (August 2026, Proposed Standard):** the hybrid TLS 1.3 key
  agreement X25519MLKEM768 (codepoint 0x11EC), which combines ML-KEM-768
  (FIPS 203) with X25519.
- **RFC 9980 (June 2026, Proposed Standard), Post-Quantum Cryptography in
  OpenPGP:** the composite ML-DSA-65+Ed25519, public-key algorithm ID 30,
  which every implementation must support (§2.1) and whose verification
  requires both component signatures to verify (§3.2).
- **RFC 9964 (May 2026, Proposed Standard):** ML-DSA-44, ML-DSA-65 and
  ML-DSA-87 for JOSE and COSE (§5), with the `AKP` key type.
- **RFC 9881 (October 2025, Proposed Standard):** ML-DSA in X.509
  certificates.

Each RFC's number, date and status were checked against the RFC Editor's
pages on 2026-12-09, and IR 8547 against its final text.

### 26.2 What the family does, and what FerroTASK takes

- **Key exchange.** `ferrohealth-server` 0.16 offers X25519MLKEM768 first on
  its listener, then X25519, P-256 and P-384 for a peer without it.
  Its `run::Run`, which the binary starts through, installs that provider as
  the rustls process default (0.16.5), which every `reqwest` client of the
  binary takes, and `sqlx` builds from the
  aws-lc-rs default provider, which also offers the hybrid group first
  (FerroSYS `crates/ferrohealth-server/src/tls.rs`). It speaks
  TLS 1.3 alone unless `min_version` lowers it, and FerroTASK never lowers
  it (section 8).
- **OpenPGP signatures.** FerroEHR signs its access-log checkpoints, its
  bundles, its system-log seals and `VERSION.signature` with ML-DSA-65+Ed25519
  through `ferrohealth-openpgp-pq` 0.1.0 (FerroSYS), refuses a classical
  signing key at boot (FerroEHR #6600) and verifies its own records against
  ID 30 certificates alone (FerroEHR #7087).
- **JOSE.** `ferrohealth-smart` 0.41 signs and verifies every JWS in its
  `jws` module over aws-lc-rs: RSA, ECDSA, EdDSA and ML-DSA-44, ML-DSA-65
  and ML-DSA-87. It has no composite JOSE algorithm, so a JWS is classical
  or ML-DSA, never both. A key ring signs with the algorithm of its key, so
  an ML-DSA key signs ML-DSA. FerroSMART's token endpoint accepts client
  assertions by an `AKP` key (`token::assertion::ALGORITHMS`), signs access
  tokens with ML-DSA-65 for a resource server whose
  `access_token_signing_alg` names it, and its `[auth] post_quantum_only`
  narrows every issuer's default algorithm list to the three ML-DSA
  parameter sets.

### 26.3 TLS on every connection

Every connection FerroTASK makes or accepts is TLS 1.3 with the peer's
certificate verified, and offers X25519MLKEM768 first: the API and CDS
Hooks listener, the CDR, the terminology server, the authorisation server
(token endpoint and JWK Sets, a CDS client's `jku` among them), PostgreSQL,
the journal and checkpoint sink when it is an object store (section 8.5),
the audit record repository of `ihe-atna`, the OTLP export of
`ferrohealth-telemetry` and the FerroPULSE report. Every one is a rustls
client or listener over the aws-lc-rs provider. The lockfile holds no
OpenSSL or `native-tls`, and #279 adds the `cargo deny` ban that keeps it
so and shows which provider each client takes, so no second TLS library
can offer a different order. A peer that offers no hybrid group still connects
over X25519, P-256 or P-384, and that session is quantum-vulnerable; the
inventory scores the connection safe only against a peer that offers the
hybrid group.

**PostgreSQL.** `sqlx` builds its rustls client from the default provider
(`tls-rustls-aws-lc-rs`), so FerroTASK offers X25519MLKEM768 first, as
FerroSMART's `the_default_provider_of_the_database_client_offers_x25519mlkem768_first`
test shows for the same pins. The server decides the group. PostgreSQL's
`ssl_groups` defaults to `X25519:prime256v1` (PostgreSQL 18 and the 19
documentation), so a default server agrees on X25519 and the connection
is quantum-vulnerable. The server must list the hybrid group,
`ssl_groups = 'X25519MLKEM768:X25519:prime256v1'`, and link an OpenSSL that
offers it (3.5 or later). The testkit's PostgreSQL and `compose.yaml` set
it, a test shows the store connection agreeing on it, and the deployment
documentation tells an operator to set it on their own server (#279). This
is the one gap the family's TLS setup leaves to the operator.

**Certificates.** The key exchange protects a recorded session against later
decryption. Authentication is post-quantum where the certificates are
ML-DSA (RFC 9881): rustls with aws-lc-rs signs and verifies the ML-DSA TLS
1.3 signature schemes, as FerroEHR's ML-DSA listener and client tests
show. FerroTASK ships for Linux alone, where the platform verifier checks
ML-DSA through webpki. An operator whose certificates are ECDSA, RSA or
Ed25519 authenticates with those, and the inventory scores the
certificate rows for ML-DSA certificates.

### 26.4 Signatures

**FerroTASK's own records.** The anchors, the head checkpoints, the restore
epochs, the lost-instance records, the journal entries and the fork records
of section 8.5, segment anchors included, are OpenPGP v6 detached signatures (RFC 9580) by the
composite ML-DSA-65+Ed25519 (RFC 9980 algorithm ID 30), made and verified
through `ferrohealth-openpgp-pq`, as FerroEHR signs its own checkpoints
and seals. The composite stays sound while either component
holds, and IR 8547 §3.2.2 accommodates it after 2035 because ML-DSA-65
(FIPS 204) is approved. The anchor key and the three journal keys are ID
30 keys; a classical key in any of them stops `config check` and the
start, and a verifier accepts ID 30 signatures alone, so a classical
signature on any of these records fails verification. No specification
governs the choice of records: FerroTASK's own design, on the family's algorithm.

**The user assertion and the client assertions.** The `user-assertion+jwt`
of section 11.3 and every `private_key_jwt` client assertion FerroTASK
sends (the service identity of section 9.5, the privacy role's own CDR
identity and the token exchange of section 11.3) are signed with ML-DSA-65
(RFC 9964 §5) by an `AKP` key, the parameter set FerroSMART's own keys use.
JOSE has no composite in the family, so ML-DSA-65 alone is the
post-quantum form. A classical key in either place stops `config check`
and the start. FerroSMART verifies both: the client assertion against
`token::assertion::ALGORITHMS`, which lists the three ML-DSA parameter
sets, and the user assertion through the same key lookup, which takes any
algorithm the client's registered key verifies. FerroSMART #1193 adds the
tests that show both with an ML-DSA key and holds the user assertion to
the client assertion's list (section 24.5).

**Access tokens.** FerroTASK's resource server verifies an access token
with ML-DSA-44, ML-DSA-65 or ML-DSA-87 alone by default: its configuration
sets `ferrohealth-smart`'s `[auth] post_quantum_only = true`, and the
authorisation server signs FerroTASK's tokens with ML-DSA-65 (FerroSMART's
`access_token_signing_alg`). An operator whose authorisation server cannot
sign with ML-DSA turns it off, and the access-token row is then not safe
for that deployment. This is stricter than FerroEHR's default, which leaves
the setting off for issuers that still sign classically; FerroTASK starts
with no such issuer. The operator console's sign-in through
`ferrohealth-session` sets its `oidc.algorithms` to the three ML-DSA
parameter sets by default, the same way; unset, the relying party's own
list would also take classical ID tokens.

**CDS client JWTs.** CDS Hooks 2.0.1 §JWT Signing Algorithm forbids `none`
and every symmetric algorithm, names ES384 and RS384 "RECOMMENDED" at its
publication, says that "stronger and better algorithms are
continually being introduced" and that clients "SHOULD continually
re-evaluate their choice", and leaves the service to "consider the
algorithms they understand and trust". The text names no closed list, so
accepting ML-DSA conforms. **Decision:** the CDS client profile's
`algorithms` (`resource::cds_hooks`, FerroSMART #1189) is configured with
ES384, RS384, ML-DSA-44, ML-DSA-65 and ML-DSA-87 by default. The list is a
configurable list of `ferrohealth-smart` algorithms, so this needs no
FerroSMART change. Dropping ES384 and RS384 by default would refuse every
CDS client that follows the text's recommendation, and the EPDs FerroTASK
serves sign that way today. The client chooses its algorithm, so a call
from a client signing ES384 or RS384 is quantum-vulnerable, and the
inventory scores the row safe only for a client signing ML-DSA. An
operator whose clients all sign ML-DSA narrows the list to the three
ML-DSA parameter sets.

### 26.5 Symmetric primitives

| Use | Primitive | Why it stays |
|---|---|---|
| per-EHR keys sealing every subject identifier, value snapshots and contest statements (8.5) | AES-256-GCM, a fresh 256-bit key per EHR, wrapped under the 256-bit key-encryption key | AES-256 is Category 5 (IR 8547 §4.1.3, Table 6) |
| input digests (8.4), the subject-key index and its advisory lock (8.5) | HMAC-SHA-256 with 256-bit keys | an approved keyed hash with at least 128 bits of classical security meets Category 1 or above (IR 8547 §4.1.3); a 256-bit key and SHA-256's Category 5 preimage strength (Table 8) leave about 128 bits against a quantum key search |
| history chains, Merkle roots, content hashes of artefacts and OPTs, journal entry hashes | SHA-256 | Category 2 for collisions and 5 for preimages (IR 8547 Table 8) |

A quantum key search (Grover's algorithm) gives at most a square-root
speed-up, so a 256-bit key keeps about 128 bits against it, which is why
the 256-bit block cipher key is IR 8547's Category 5 reference (Table 1).
None of these needs a change. A digest key shorter than 256 bits is
refused (`MIN_KEY_BYTES`, 32 bytes, in `ferrotask-engine`). SHA-384 would add collision margin to
the chains (Category 4), and section 26.6 makes that a later choice with no
migration.

### 26.6 Algorithm ids and rotation

Every signature, digest, chain hash and sealed value names its algorithm
beside its key id, so a later change of algorithm adds a key and a new id
and rewrites nothing:

- an OpenPGP signature carries its public-key algorithm (30), its hash
  algorithm and the issuer's v6 fingerprint in its packet, and its store
  row repeats the algorithm id (#280);
- a JWS carries `alg` and `kid` in its header;
- an HMAC digest and the subject-key index carry `hmac-sha-256` beside the
  key id (sections 8.4 and 25.9);
- each history row and each checkpoint names its hash algorithm, `sha-256`;
- each sealed value and wrapped key names `aes-256-gcm` beside its key id.

A rotation (section 25.9) adds a key, which may be of a new algorithm; the
retired key and its algorithm stay for verification only. A verifier
refuses an algorithm id it does not accept, never skips it, and a record
under a withdrawn algorithm shows in the console as such, as a record under
a compromised key does. Moving the chains to SHA-384 or the records to a
later composite is then a configuration and code change with no data
migration. No specification governs this: FerroTASK's own design.

### 26.7 What stays quantum-vulnerable

- A session with a peer that offers no hybrid group, a PostgreSQL server
  among them until its `ssl_groups` lists X25519MLKEM768 (26.3).
- TLS authentication by an operator's ECDSA, RSA or Ed25519 certificates
  (26.3).
- A CDS client JWT signed ES384 or RS384, the client's choice (26.4).
- Access tokens where an operator turns `post_quantum_only` off (26.4).
- The release lane's Sigstore signatures and attestations (ECDSA P-256) and
  crates.io Trusted Publishing (RS256), for which no post-quantum standard
  exists yet, as in every family product (section 17).
