<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Architecture

FerroTASK is a generic engine that runs openEHR Task Planning work plans and
GDL2 guidelines that the deploying organisation authors, against an openEHR
CDR it reaches over the openEHR ITS-REST API, with a server and an operator
console. This document is the design of record. It is the output of the
research pass of 2026-12-09 over the primary sources (issue #16): the openEHR
PROC, CDS, LANG, BASE, RM and ITS-REST specifications, HL7 CDS Hooks 2.0.1,
the EU texts that frame a health product (MDR, AI Act, EHDS, GDPR, CRA) with
the Commission's guidance on them, the prior art, and the setup the family
products share.

Every decision below names its ground. Where a specification is silent, the
decision is labelled "no specification governs this: our own design". Where a
specification contradicts itself or another source, the contradiction is
named and listed in section 21 as an upstream report. The official sources
lead: where this document adds what no source asks for, or disagrees with
one, the source wins and this document changes.

Nothing here is built yet. The repository holds the licence, the brand, the
tracker, the working discipline and the CI tier that needs no Rust. Every
crate, lane and page below lands through its own issue, in the order of
section 18.

The record was amended on 2026-12-09 (issue #21) under the owner's rule that
FerroTASK reuses the family's published crates and never duplicates them:
section 24 names every family crate FerroTASK takes, the Expression Language
comes from `openehr-lang` instead of a FerroTASK crate, and the owner calls
FerroTASK can settle itself are decided as its own design (section 22).

It was amended again on 2026-12-09 (issue #86) after an independent review
checked every decision against the primary texts. That pass rests GDL2 rule
order and the `when` restriction on GDL2 §5.2.2.3. It narrows A2b to owner
decision 9 and makes the never-list fail closed through approver-assigned
action classes. It records that EL typing and evaluation wait on
`openehr-lang`, and identifies the CDS Hooks user through the trusted
client's assertion. It also adds a retention role with checkpoint anchors
and erasure by crypto-shredding, and decides the operational gaps
(section 25). Two owner decisions of the same day are recorded with it: the
TP and GDL2 models are generated from FerroHEALTH-authored BMM schemas in
FerroEHR (section 4.1), and specification defects are kept as errata with
minimal patches applied only to an unpublished build copy (section 14.1).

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
        STORE[("Execution store<br/>PostgreSQL 19")]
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
    HOOKS -->|"token exchange for the asserted user"| IDP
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
five of its documents. The development line carries PAUSED, which the openEHR
change process defines as: "the specification will not undergo further changes
unless exceptional circumstances arise; specifications with this state are not
recommended for new implementations, but may still be in use"
(<https://specifications.openehr.org/governance/change_process>, lifecycle
states). The normative content is unchanged since Release-1.6.0 (2021-06-11,
TRIAL at the time): the 1.6.0, 1.7.0 and development texts differ only in the
status line, the copyright years and the amendment record.

**Decision:** FerroTASK implements the Release-1.7.0 text at `4b367a8`. Ground:
it is the last released text, its normative content equals 1.6.0 and the
development snapshot, and a release tag is a durable pin where a branch head
is not. FerroTASK quotes its status as RETIRED and names the PAUSED development
line beside it. The development snapshot `6e4559bc` was rejected as the pin
because it is an unreleased branch with the same text.

The text is published under CC BY-ND 3.0. Implementing it is permitted;
publishing a modified copy of the text is not. FerroTASK vendors it verbatim
(section 14) and records every correction it needs as an errata entry, with
a minimal patch where the text is wrong that is applied only to an
unpublished build copy (section 14.1), and as an upstream report (section
21); the vendored copy is never edited and the patched text is never
published.

**Watched question: a licence change for Task Planning.** The member
consultation of 2026-10-26 says "A protocol has been agreed between openEHR
Foundation and openEHR International (Licensing Changes Policy)" for a
licence change. That policy is not publicly published, and
FerroTASK vendors no copy of it, so the rest of this paragraph and the list
below rest on the copy the research pass read and on nothing vendored: a
version 1.0, approved 2026-07-08, which applies to PAUSED specifications
only. Task Planning is PAUSED, so it is in scope. GDL2 is STABLE, so it
stays under CC BY-ND and the policy does not touch it. Once a durable copy
is published, it is vendored and this summary is checked against it.

Under the policy, the Specifications Editorial Committee recommends a licence
to the CIC Board, the members get 30 days' notice in which to object or
propose another licence, the Chair and the CEO review the replies, and the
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
it closed on 2026-11-25, and the CIC Board considers it at its December 2026
meeting. No outcome was published by 2026-12-09. Issue #5 tracks it.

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
   implementation profile**, a document of its own that names every point
   where the PROC, GDL2 or EL text is silent, wrong or ambiguous and states,
   with its citation, exactly what FerroTASK does there. It is generated
   from the errata file `docs/profile/errata.yaml` (section 14.1) and the
   design decisions of this document, so it has one source. The profile is
   FerroTASK's text about the specifications, never a modified copy of
   theirs (CC BY-ND 3.0 allows no derivatives), and the upstream reports of
   section 21 stay as filed.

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
this table records the ground. A corpus is pinned by commit, never by a moving
tag or a `latest` URL.

| Component | Pin | Ground |
|---|---|---|
| Task Planning (PROC) | Release-1.7.0, `openEHR/specifications-PROC` tag `Release-1.7.0` at `4b367a8f305169b4477beb2d037c6b63c75f19ab`; status RETIRED, development PAUSED | the last released text; section 2.1 |
| GDL2 (CDS) | Release-2.0.1, `openEHR/specifications-CDS` at `99f5bb102e31d5ec76f041c9cac7930e21232d84` (2024-07-31); GDL2 document 2.0.0, STABLE | the only STABLE text in scope; the development text is unchanged in content |
| Expression Language (LANG) | development, `openEHR/specifications-LANG` at `46406fe57c606aba7c0c7a9fd60a31bc7749c175`; EL DEVELOPMENT | TP conditions are EL strings (TP §5.2); no released EL text exists (LANG Release-1.0.0 predates EL) |
| EL grammar | the grammar `openehr-lang` vendors and parses: `openEHR/openEHR-antlr4` `reader_common/src/main/antlr/{ElParser,ElLexer}.g4` with their imports, at `3494da942f3ed35963279837447b3039dd098e20` in `openehr-lang` 0.8.1, which vendors it; FerroTASK records the pin and keeps no second copy (the family reuse rule); the move to the restructured grammar at `767ce2137eef5fbf4e74251280244a831c2c874c` (2026-10-09) is FerroEHR #7355, and FerroTASK's pin moves with the `openehr-lang` release that makes it; Apache-2.0 | the grammar EL Appendix A names; its published include path is wrong (upstream report 8); FerroTASK takes the pin of the crate that parses it, section 24 |
| BASE | Release-1.2.0 (STABLE), `openEHR/specifications-BASE` tag `Release-1.2.0` at `fba868df1fad9fe15ae0483f3e3ac1c3fa94d735` | the foundation types TP and GDL2 use (`Iso8601_*`, `Hash`, `List`, `Interval`, `AUTHORED_RESOURCE`) |
| RM | 1.1.0, the released generation, through the `v1_1` module of the published `openehr-rm` crate | the RM TP's examples and GDL2's bindings name; the reference CDR emits RM 1.1.0 and 1.2.0 side by side and defaults to 1.2.0 (open question Q15) |
| AQL (QUERY) | Release-1.1.0 (STABLE), `openEHR/specifications-QUERY` tag `Release-1.1.0` at `b03c48000d17eeae1e4f8868bfba3dfb59df8b3f` | the query language of input bindings and stored queries |
| ITS-REST | Release-1.1.0, `openEHR/specifications-ITS-REST` at `24058992d5fa96e8dfbd855d9c133f328387fc09` | the family's CDR wire; the published `openehr-its` `rest-client` is generated from it |
| HL7 CDS Hooks | 2.0.1 (STU 2 Release 2), <https://cds-hooks.hl7.org/2.0.1/> | the standard decision-time integration an EPD already speaks; GDL2 §4.4 output templates target it |
| SMART App Launch | 2.x, through `ferrohealth-smart` | the family's resource-server crate |
| PostgreSQL | 19 | the family's database line (the reference CDR refuses an older server) |
| Rust toolchain | as `docs/VERSIONS.md` pins it (1.99.1, MSRV 1.98, edition 2024) | the family toolchain rule |
| FerroUI | `ferrohealth-ui`, pinned exactly | the family's console library, section 12 |
| Family crates | as `docs/VERSIONS.md` pins them, set by the issue that adds each dependency; the `openehr-*` crates at 0.8.1 on 2026-12-09 | section 24 |

## 4. The models

### 4.1 Task Planning and GDL2: generated from FerroHEALTH's own BMM

**Decision (owner, 2026-12-09):** the TP model (the `definition` and
`history` packages) and the GDL2 model are generated from a BMM, never
hand-written, through FerroEHR's `tools/openehr-codegen`, the generator the
`openehr-rm`, `-base`, `-am`, `-term` and `-lang` crates come from.

openEHR publishes no official BMM for either. `openEHR/specifications-ITS-BMM`
at its head `1c67840603911a4e8a3e5ec74cd1593b76ce0e3d` (2026-10-12) holds AM,
BASE, LANG, RM and TERM schemas only; ITS-JSON and ITS-XML hold no PROC or
CDS schema; and the only computable PROC and CDS artefacts the openEHR
repositories publish are MagicDraw `.mdzip` UML files. An unofficial PROC BMM
for 1.0.0, 1.5.0 and 1.6.0 lives in the `openEHR/archie` implementation
repository at `171fce61bf75a0aa4aac2e3bb799163d0b1fcafc`. It is not used:
it is an implementation repository's file with `schema_lifecycle_state =
"development"`, its included schema ids (`openehr_rm_ehr_1.1.0`) do not
match ITS-BMM's single `openehr_rm_1.1.0`, and its licence is unclear (an
Apache-2.0 file header against the governance page's CC BY-SA for computable
artefacts).

So FerroHEALTH writes two P_BMM schemas of its own: one for PROC Task
Planning Release-1.7.0 and one for CDS GDL2 Release 2.0.1. They live in
FerroEHR beside its vendored BMMs (FerroEHR #7361).

- **Taken from the class tables:** class names, attributes, types,
  cardinalities and inheritance, with a section reference per class. Where
  the text is defective, the errata of section 14.1 decide the model, and
  each such point cites its errata id.
- **Not taken:** no specification prose. The schemas carry the model's
  structure only, never CC BY-ND text.
- **Labelled:** each schema is marked as FerroHEALTH-authored and
  unofficial.

`openehr-codegen` emits two published crates from them under FerroEHR's
naming rule, `openehr-proc` and `openehr-cds`. They come with the
generated-file banner, the drift check in CI, byte-determinism and the
family's codegen rules. FerroTASK takes both from crates.io like the other
`openehr-*` crates. It hand-writes only what the specifications do not
define: the materialised runtime model, the engine and the store. If
openEHR publishes an official PROC or CDS BMM, it replaces FerroHEALTH's
schema.

**The diff test.** A test reads the class tables of the patched
specification tree (section 14.1; TP §5 to §6 and §10, GDL2 §5) and compares
every class name, attribute name, multiplicity and type with the BMM and the
generated model. Every class and attribute in the tables must be in the
BMM, and every difference must be declared as an errata entry (the spelling
`reciever` in `TASK_NOTIFICATION_RECORD` is one, upstream report 6). The
test reads the errata file as its exception table, and an entry that no
longer matches a real difference fails it too. A specification update means
updating the BMM, then regenerating. No specification governs the test: our
own design.

**The materialised model is ours.** TP §9.1 says the materialised model
"should not be considered either normative or complete", and §5 that it is
"presented in outline only". FerroTASK's runtime types (the materialised
plan, the expanded repeats, the per-task runtime record) are its own design,
shaped by TP §8 and §9 and named in the code as FerroTASK types, never as
`M_*` classes that would claim to be the specification's.

### 4.2 The openEHR RM: the published crates

The RM types, the canonical JSON codec, the OPT models, the ITS-REST
client, AQL, the template formats, ADL2 and the Expression Language come from
FerroEHR's published `openehr-*` crates, as in FerroBRIDGE; section 24 lists
each one and what FerroTASK takes from it. Nothing in FerroTASK re-models a
class those crates define; a missing feature is an issue on the crates'
owning repository (the family's shared-crate rule).

### 4.3 The serialised forms FerroTASK reads

- **GDL2:** JSON, the form of every file in the corpus and in the
  specification's own example directory. GDL2 §4.3.1 also admits ODIN, which
  FerroTASK reads with `openehr-lang`'s ODIN reader (`v1_1::odin`) and maps
  onto the same GDL2 model as the JSON form, so one validation serves both
  (Q4, settled).
- **Task Planning definitions:** no specification defines a serialisation for
  TP instances: TP §4.5 places definitions in archetypes and templates of the
  definition classes, and no ITS-JSON schema covers them. FerroTASK reads a
  work plan definition as openEHR canonical JSON applied to the TP classes
  (the `_type` discriminator and attribute names of ITS-JSON, the class and
  attribute names of the TP text). Our own design. Loading ADL2
  `TASK_PLANNING` archetypes and templates is open question Q1.
- **Unknown members are refused.** A member the model does not define is a
  load error with its JSON path, in both formats, under the strictness rule
  of `.claude/rules/spec-adherence.md`. The recorded extensions in section
  6.7 are the only exceptions.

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
a non-trigger event is our own design, since §6.2.5.8 says only that the
condition is "tested prior to each further potential repetition". TP §5.2
names the
Expression Language as their language and carries the note "this section needs
to be upgraded to latest EL and BMM model".

**Decision:** TP conditions are parsed as EL by the EL parser of the
family's `openehr-lang` crate (FerroEHR), and FerroTASK has no EL parser of
its own. Ground: the family rule that a published crate is reused and never
duplicated, and `openehr-lang` 0.8.1 already carries a hand-written EL parser
that follows the vendored `ElParser.g4` and `ElLexer.g4` with their cADL2
imports, with no ANTLR runtime, over the workspace's one lexer for the ADL,
ODIN, BEL and EL family. The parser is generic over a builder trait,
`openehr_lang::v1_1::el::ElBuilder`: FerroTASK implements the builder and gets
its own expression tree back, with the variables resolved against the plan's
context variables as the tree is built. Productions the parser does not
realise are typed refusals (`ElError::Unsupported`), and FerroTASK refuses an
artefact that meets one.

What FerroTASK reuses, and the family crate features it needs. None of these is a specification defect: they are features of a parser crate that has so far served ADL2 rules, which need only boolean assertions.

| Piece | Where it lives |
|---|---|
| Lexing EL, parsing every boolean production, operator precedence from the EL tables, literals as Foundation Types | reused: `openehr-lang` 0.8.1 (`v1_1::el`, `v1_1::lexer`) |
| The FerroTASK expression tree, name resolution against context variables, the classification of free variables for the automation policy (section 10.1) | FerroTASK's own, in the `ElBuilder` it implements in `ferrotask-engine` |
| A public entry point for a general `elExpression`: only `parse_boolean_expression_with` is public, and `DECISION_GROUP.value` is not boolean | FerroEHR #7354 |
| The move to the restructured grammar at openEHR-antlr4 `767ce2137eef5fbf4e74251280244a831c2c874c` (2026-10-09): stratified expressions, the ternary `?`, `when` condition tables, `\|\|` comments | FerroEHR #7355 |
| Decision tables (`dlCaseTable`, `dlConditionTable`), the `matches` constraint leaf and the quantifiers, each refused today | FerroEHR #7356, not a FerroTASK blocker: no TP or GDL2 construct uses a case table (a `DECISION_GROUP` branches structurally through `DECISION_BRANCH.value_constraint`, §6.7.5.7) |
| A type checker over EL trees against a caller's type environment | FerroEHR #7357 |
| An evaluator of EL trees against a caller's value environment, with absent values as section 6.3 defines them | FerroEHR #7358 |

**The EL and DL boundary.** LANG EL has a "Decision Tables" chapter (EL
§5.4) and the BMM 3 expression model has `EL_CASE_TABLE` and `EL_CASE`, but
the grammar files the productions under the Decision Language prefix
(`dlCaseTable`, `dlConditionTable`), and the Decision Language is PAUSED.
The text and the BMM agree, so FerroTASK reads case tables as EL. The
inconsistency is an errata entry (section 14.1), with a patch only if a line
of text proves wrong.

**What exists today and what does not.** `openehr-lang` 0.8.1 parses EL. It
does not type-check or evaluate it: its only public EL entry point is
`parse_boolean_expression_with`, and it has no type checker and no
evaluator. FerroTASK writes neither (the family's shared-crate rule), so
every TP behaviour that evaluates a condition (availability, branch
selection, state triggers, repeat termination) is blocked on FerroEHR #7357
and #7358, and the v0.0.3 issues that need them carry those blocked-by
edges (section 18). Until the general entry point ships, FerroTASK refuses
an artefact whose `DECISION_GROUP.value` or other non-boolean expression it
cannot parse. Q2 is closed: the EL subset is the one `openehr-lang`
realises.

EL is DEVELOPMENT and its object model, the BMM3 expression package, is
PAUSED. FerroTASK records the `openehr-lang` version it parses with, and a
change upstream is a new pin, never a silent one.

**Typing.** TP §5.2 types context variables with `EXPR_TYPE_DEF`, which it
marks for replacement by a BMM equivalent that was never published.
FerroTASK types each context value with a BASE foundation type or an RM
`DATA_VALUE` type, declared by the variable's populating call (a stored AQL
query's select clause, or a GDL2 guideline's output). Once FerroEHR #7357
ships, FerroTASK type-checks every expression at artefact load with the
`openehr-lang` type checker, handing it that type environment, and an
expression that does not type-check refuses the artefact. Until then no TP
artefact with a condition loads, since FerroTASK never runs an expression it
has not type-checked. The type environment is our own design.

### 5.2 GDL2 expressions: a grammar of our own

GDL2 §6.1 says the expression grammar "is implemented using javaCC
specifications" and links
`https://github.com/gdl-lang/gdl2/blob/master/src/main/javacc/expressions.jj`,
which answers 404: the repository does not exist (upstream report 9). The CDS
component page links the GDL1-era `expression.jj`, which has no `log1p` and
none of the GDL2 function token set (upstream report 11). `openEHR/gdl-tools`
carries a newer `expression.jj` that adds `fired`, which is not in GDL2's
`OPERATOR_KIND`. No normative GDL2 grammar exists.

**Decision:** FerroTASK's GDL2 expression grammar is its own, written from the
GDL2 text: the operator set of `OPERATOR_KIND` (§5.3.2.5), the function set of
`FUNCTION_KIND` (§5.3.2.7), the constant forms of §5.3 (String, Integer,
Boolean, DateTime, CodePhrase, CodedText, Ordinal, Quantity), variable
references `$gtNNNN` with their attribute suffixes (`.magnitude`, `.units`,
`.precision`, `.value`, `.defining_code` and the rest the RM data value
defines), and `$currentDateTime`. The corpus at `f11cfd53` is the evidence
for the concrete syntax the text leaves open (literal spelling, precedence,
whitespace). The grammar is written down in the crate's documentation as an
EBNF, labelled "no specification governs this: our own design", and is
recorded with report 9 and its errata entry. The two JavaCC files are read
as prior art, never as the grammar.

Operator precedence and associativity follow the order the GDL1 JavaCC
grammar encodes where GDL2 keeps the operator, since every GDL2 artefact in
the corpus was written against an engine that derived from it; a difference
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

GDL2 `is_a` and `!is_a` test subsumption against codes a guideline binds in
`term_bindings`. Subsumption in an external code system (SNOMED CT, ICD-10,
ATC) is answered by the deployment's FHIR terminology server through
`CodeSystem/$subsumes`, never by an embedded copy of a code system (the
family's terminology rule). `local::` codes resolve inside the artefact's own
terminology. A terminology call that fails is a typed evaluation failure
carrying the server's status and `OperationOutcome`, never a "not
subsumed" answer. The client is the family's `ferrobridge-term` crate, which
carries `CodeSystem/$subsumes` beside `$lookup`, `$translate` and
`$validate-code` and answers it as a typed `SubsumesOutcome` (Q5, settled).

## 6. GDL2 evaluation

GDL2 defines the model, the places expressions occur (§4.3.1), that
pre-conditions gate the whole guideline (§4.3.2), that the assertions of a
`when` combine with AND (§4.3.3), local variables (§4.3.5) and output
templates (§4.4). It also governs four points this section builds on:

- **Rule order.** `RULE.priority` "Indicates the evaluation order of Rules
  within a Guideline. Rules with a higher priority value are executed first"
  (§5.2.2.3), and §2 repeats it ("Higher priorities are executed earlier").
- **What a rule reads and writes.** "The when assertions may only mention
  'input' type variables", and each `then` action "is in the form of an
  assignment to an 'output' type variable" (§5.2.2.3), with the class
  description admitting "input and/or environment variables (e.g.time,
  date etc)" in conditions.
- **Chaining.** "It shall be possible to chain the execution of several
  guidelines" (§3.5), and when a guideline does not apply, "execution will
  pass to other guidelines or terminate" (§4.3.2).
- **The functions.** `FUNCTION_KIND` defines `abs`, `ceil`, `floor` and
  `round` (§5.3.2.7), and `OPERATOR_KIND` defines `FOR_ALL` (§5.3.2.5).

It does not define ties between equal priorities, re-firing, conflict
resolution, null semantics or the treatment of missing and repeated values
(prior art: the two Cambio engines disagree, one a Drools production system
with salience and `no-loop`, the other a single sequential pass with no
tie-break). Each subsection below says which of its choices the text
governs and labels the rest "no specification governs this: our own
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
   its `predicates`, and bind each element gt-code to the values found.
   Only the paths the guideline binds are read (GDPR Art 25).
2. **Evaluate `pre_conditions`.** Every assertion must be true. If one is
   false or unknown (6.3), the guideline "is considered by the execution
   engine as not applying" (GDL2 §4.3.2): the evaluation ends with no output
   and a record that says which pre-condition held it.
3. **Run `default_actions`** in declaration order.
4. **Run the rules** (6.2).
5. **Collect the outputs**: the `OUTPUT` bindings' element values and the
   rendered output templates (`use_template`, GDL2 §4.4).

### 6.2 Rule order: one pass by priority

Rules run ordered by `priority` descending, the higher number first, as GDL2
§5.2.2.3 requires ("Rules with a higher priority value are executed
first"). Three choices inside that order are our own design, since the text
does not make them:

- **Ties** between equal priorities are broken by the rule's gt-code in
  ascending numeric order. This replaces the reference interpreter's
  hash-map order, the exact defect the prior art names.
- **One pass.** Each rule is evaluated once against the state the rules
  before it left. When its `when` holds, its `then` assignments run in
  declaration order. A single pass is the GDL2 interpreter's model and makes
  the trace a list a reader can follow.
- **No re-firing.** A rule never fires twice in the same evaluation, and a
  later assignment never re-evaluates an earlier rule. An assignment to the
  same variable twice keeps the last value; both are in the trace.

### 6.2.1 What a `when` may read

GDL2 §5.2.2.3 says "The when assertions may only mention 'input' type
variables". FerroTASK enforces it at load. A `when` may mention a variable
bound by an `INPUT` data binding and `$currentDateTime`, the environment
variable the class description admits ("input and/or environment variables
(e.g.time, date etc)"). A mention of a variable bound only by an `OUTPUT`
data binding, or of an internal variable (§4.3.5), is refused with the typed
diagnostic `WhenReadsNonInput`, which names the rule, the assertion, the
variable and its JSON path. That is the default for every guideline.

Inside one guideline, then, one rule's output never feeds another rule's
condition. Chaining as GDL2 §3.5 requires it runs across guidelines, in
topological order (6.5).

**The sequential dialect.** The corpus breaks this rule widely: of the 1149
guidelines at `f11cfd534d6fb4bd5def85b0c96d6ed17a5defe0` that carry a
definition, 723 have a `when` that mentions a non-input variable (709 an
`OUTPUT`-bound one, 26 an internal one). Both Cambio engines evaluate those
mentions against the values earlier rules assigned. FerroTASK reads this as
a documented dialect under the handling of 6.7: read and never written,
named in the load report and counted. The dialect admits exactly one shape:
a mention of a variable that a `default_actions` assignment or a rule
earlier in the order of 6.2 assigns. A mention of a variable that nothing
earlier assigns could only ever read absent, so it is refused with
`WhenReadsNonInput` even under the dialect. Thirty-one corpus guidelines
fall in that refused case. §4.3.5 lets local variables be used "within
assertions and assignments", which contradicts §5.2.2.3 for a `when`
(upstream report 18); FerroTASK follows the attribute definition of
§5.2.2.3 and reads the local-variable case under the dialect.

### 6.3 Absent values and three-valued assertions

An element with no value read is **absent**. `== null` is true for an absent
operand and false for a present one; `!= null` the reverse (the corpus uses
both; GDL2 defines neither). Every other operator with an absent operand gives
**unknown**. `&&`, `||` and `!` follow Kleene's three-valued logic (`false &&
unknown` is false, `true || unknown` is true, `!unknown` is unknown). At a
rule boundary or a pre-condition, unknown counts as not satisfied: the rule
does not fire, and the trace records the assertion and the absent input. An
absent input is never defaulted to a value (the never-list of section 10).

The trace says "not available" for an absent input and does not distinguish
data the CDR does not hold from data the caller may not see, so an EHDS Art 8
restriction is never revealed through an output (section 11.3).

### 6.4 Repeated values

A binding whose predicates leave more than one entry binds each element to a
list. The aggregate functions `count`, `sum`, `max` and `min` take the list.
Any other use of a multi-valued element gives an **ambiguous input** outcome
for the rule or pre-condition that uses it, which does not fire, recorded with
the binding and the count. GDL2 data bindings commonly select one entry with a
`max(/data/events/time)` predicate; FerroTASK evaluates that predicate form as
"the entry with the greatest value at the path", ties broken by the
composition version uid, so the selection is deterministic. Our own design;
open question Q3 covers units and quantity comparison.

### 6.5 Chaining across guidelines

GDL2 requires chaining: "It shall be possible to chain the execution of
several guidelines in order to support complex decision making process"
(§3.5), and when a guideline's pre-conditions fail, "execution will pass to
other guidelines or terminate" (§4.3.2). It names no mechanism, so the
mechanism below is our own design. Since a `when` may read only input
variables (6.2.1), chaining across guidelines is also how one rule's result
reaches another rule's condition.

FerroTASK runs a **guideline set**, a deployment record that names its
members: each member's `OUTPUT` elements may feed another member's `INPUT`
elements of the same archetype and path. The order is the topological order
of those output-to-input edges, ties broken by guideline id; a cycle refuses
the set at deployment. A member whose pre-conditions fail produces no output
and the set moves on to the next member, as §4.3.2 says. Inside a set, an
output is passed in memory, never committed to the CDR to be read back. A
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
  64-bit integer; an operand whose result does not fit, or a NaN or an
  infinite operand, is a typed evaluation failure, never a saturated or
  zero value (our own design for the cases the text leaves open).
- **`ceil`** returns "the smallest double value that is greater than or
  equal to the argument and is equal to a mathematical integer", and
  **`floor`** "the largest double value that is less than or equal to the
  argument and is equal to a mathematical integer". Both stay binary64.
- **`abs`** "Returns the absolute value of a double value".
- A function or arithmetic operator with an absent operand gives an absent
  result, and a comparison on it gives unknown (6.3).

Two constructs the text names without semantics are our own design:

- **`.precision`.** An assignment such as `$gt0003|BMI|.precision = 1` (the
  GDL2 §4.3.3 example) sets the RM `DV_QUANTITY.precision` attribute. GDL2
  states no rounding. FerroTASK keeps every intermediate value at full
  binary64 and rounds the magnitude to that number of decimal places only
  when the value leaves the evaluation (output collection, 6.1 step 5), on
  the shortest round-trip decimal form of the binary64 value, with the same
  tie rule as `round` (ties toward positive infinity), so one tie rule
  governs the language.
- **`FOR_ALL`** ('∀', §5.3.2.5). FerroTASK reads it as a unary operator over
  one assertion, written `∀(...)` or `for_all(...)`, the spelling of both
  Cambio grammars. The assertion must mention at least one multi-valued
  element (6.4), all from one data binding; a mention of elements from two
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

### 6.7 Recorded extensions

Four corpus dialects fall outside the GDL2 text: the three below and the
sequential `when` reads of 6.2.1. **Decision:** FerroTASK accepts each as a
documented extension that it reads and never writes: no artefact, export or
document FerroTASK writes uses one, and the load report of every artefact
that uses one names it. No specification governs this: our own design,
taken because the corpus uses them widely (`fired()` in 119, `gdl_version
2.1` in 263 and sequential `when` reads in 723 of the 1150 guidelines,
`elements` in every example) and refusing them would refuse working
artefacts. The crate documentation lists each extension with the corpus
evidence.

Each extension is a tolerance outside the specification, which the
strictness rule (`.claude/rules/spec-adherence.md`) records on the tracker
with its decision. The owner delegated these decisions to the orchestrator
under the decide-and-act rule, and the orchestrator decided each one on
2026-12-09 for the reason above; each has its own tracker issue stating the
decision, its bounds and its negative tests (`fired()` #134, `gdl_version
2.1` #135, the sequential `when` reads #136, `bindings` and `elements`
#124), and is never widened without a new decision.

- **`fired($gtNNNN)` and `!fired($gtNNNN)`**, used by 119 of 1150 corpus
  guidelines and by both Cambio engines, absent from `OPERATOR_KIND`: true
  when the named rule fired earlier in the same pass (6.2), false otherwise; a
  reference to a rule that comes later in the pass order refuses the artefact
  at load, since it could never be true.
- **`gdl_version: "2.1"`**, in 263 corpus guidelines and in no specification,
  whose only difference found is extra metadata keys (`uuid`, `keywords`,
  `translatedKeywords`, `translatedDescriptions`): those four keys are read
  under `2.1` into the artefact's metadata, and any other unknown key is still
  refused.
- **`bindings` and `elements`.** The attribute name `bindings` (GDL2
  §5.2.2.4) against `elements` (every example in the specification and the
  corpus) is a contradiction in the specification itself, upstream report 10.
  FerroTASK reads either name and refuses a data binding that carries both.

### 6.8 Compile at load

A guideline is parsed, validated and compiled once, when it is uploaded:
every expression parsed, every variable resolved to a binding or an internal
variable, every binding path resolved against the archetype or the OPT
(fetched through the CDR's definition API), every type checked, every
`use_template` target and gt-code checked against the terminology section.
The compiled program is immutable and keyed by the artefact's content hash.
Evaluation never parses. A guideline that fails any check is refused with
every diagnostic and its JSON path, never loaded with a warning. Ground: the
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

**Materialisation** (§8.1.1) copies the definition into the instance,
unrolls each `TASK_REPEAT` up to the end of the first runtime window, keeps
dead branches (pruning is left to execution, so the record shows every path
the definition offered), and creates the execution history root.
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
The transitions are named only in Figure 13 (upstream report 7). FerroTASK
encodes Figure 13 as one closed table; every other move is a typed refusal
that names the state and the verb.

| From | Verb | To | Who may cause it |
|---|---|---|---|
| planned | `enable` | available | the engine, when §6.2.3.2's availability holds |
| planned | `override` | available | a performer; records a `TASK_EVENT_RECORD` of the override (§6.2.3.2) |
| planned | `not_needed` | cancelled | a performer, or a `TASK_WAIT.next_state` fired by performer input (§6.9.4.3) |
| planned | `cant_do` | abandoned | a performer, or a `TASK_WAIT.next_state` fired by time or performer input (§6.9.4.3) |
| available | `commenced` | underway | a performer |
| available | `done` | completed | a performer |
| available | `not_needed` | cancelled | a performer |
| available | `cant_complete` | abandoned | a performer |
| underway | `suspend` | suspended | a performer, or a callback (§6.9.5.1) |
| suspended | `resume` | underway | a performer, or a callback (§6.9.5.1) |
| suspended | `cant_complete` | abandoned | a performer, a callback, or a timeout (§6.9.5.1) |
| underway | `finished` | completed | a performer, or a callback (§6.9.5.1) |
| underway | `not_needed` | cancelled | a performer, or a callback (§6.9.5.1) |
| underway | `cant_complete` | abandoned | a performer, a callback, or a timeout (§6.9.5.1) |
| cancelled | `retry` | available | the engine, only through a resume (§7.2.4) |
| completed | `redo` | available | the engine, only through a resume (§7.2.4) |

The verbs are Figure 13's names and are the API's transition verbs (section
11.1). A task starts in planned: the "initial" state of §6.2.3.2 and the
`Initial` return of the §7.3 algorithms do not exist in `TASK_LIFECYCLE`
(upstream report 1). Completed and cancelled are success, abandoned is
failure and terminates the plan with a failure status (§4.6.3).

Availability (§6.2.3.2) holds when the preceding members of the owning group
are completed or cancelled, any wait state has been exited, and the subject
preconditions evaluate true. It holds "even if performer and/or resources have
not been allocated". A precondition that evaluates unknown (an absent input)
leaves the task planned and shows the precondition in the explanation; a
performer may override it, as TP allows (§4.6.4: "the performer is always
allowed to override the external and subject pre-conditions").

**Callbacks.** §6.9.5.1 sets the next state of a blocking dispatchable task
from the callback status: in the standard model "success → completed", "fail
→ abandoned" and "timeout → abandoned"; in the order-tracking model the ISM
state of the remote action maps onto the task ("postponed → suspended",
"scheduled → underway", "active → underway", "cancelled → cancelled" and the
rest); in the custom model the artefact names the mapping. A handler
(`success_action`, `fail_action`, `custom_actions`, `timeout.success_action`)
"may override the default next state" through
`EVENT_ACTION.receiver_thread_next_state` (§6.9.3.1), for example to "convert
fail to cancelled". The table above lists the edges a callback causes, each
one a Figure 13 edge from underway or suspended. A callback status is input
from the remote performer, so these edges are performer input in the sense
of §4.6.3.

**Next states are checked at load.** A `TASK_WAIT.next_state` (§6.9.4.3),
which moves a task from planned to "a state other than available", may name
only cancelled or abandoned, the states Figure 13 reaches from planned. A
`receiver_thread_next_state` on a blocking task may name only a state
Figure 13 reaches from underway or suspended, as the §6.9.5.1 table says
("Only target states reachable from underway can be used"). Any other value,
for example planned to underway, refuses the artefact at load with the
element's path. For a non-blocking task (§6.9.5.2) the next state applies to
the enclosing group and may name only cancelled or abandoned.

**The never-list at the lifecycle.** Owner decision 9 forbids unattended
cancellations and completion by timeout, and TP §4.6.3 says task states are
"entirely reliant on the system receiving input from performers". FerroTASK
therefore refuses at load:

- a timeout handler that names completed; a timeout abandons the task by
  default, and its handler may name another state Figure 13 reaches from
  underway, but never completed (never-list item 3);
- a move to cancelled fired by anything other than performer input (a
  callback status, a `MANUAL_NOTIFICATION` or a `SYSTEM_NOTIFICATION`): a
  timer, a calendar or timeline event, a task transition or a state trigger
  may never cancel a task (never-list item 1);
- a move to abandoned fired by patient data (a `STATE_TRIGGER` or an
  `EVENT_VARIABLE` reading a CDR-populated variable), since abandoning a
  task abandons its task plan (§4.6.3) and so removes tasks on a patient
  value; a timer or timeout may still abandon.

These checks are our own design, grounded in owner decision 9 and §4.6.3.

**`wait = False`.** A dispatchable task with `wait = False` is a context
fork: it "transitions to the completed state" at dispatch (§6.9.5), and the
stroke example of §6.5 uses one on a hand-off. The text admits it, so
FerroTASK accepts it on any dispatchable task. The completed state then
records only that the dispatch happened, in the TP history. Nothing clinical
is committed on it: a commit point needs the performer who did the work
(section 9.4), and the automation policy still applies at commit (section
10.3). A later callback is processed against the enclosing group as
§6.9.5.2 says. Upstream report 15 stays filed, since the text still records
a task as completed with no confirmation that the work happened.

### 7.4 Groups and aggregate state

- **Sequential groups** follow the §7.3.1 algorithm, and parallel groups the
  §7.3.2 table for their `concurrency_mode` (`xor_one_path`,
  `and_all_paths`, `or_first_completed`, `or_all_started`); the OR-join
  algorithm of §7.3.2 applies only to `or_first_completed`, as its table
  row says. The work plan's state is the AND over its top-level task plans
  (§7.3.3). Choice groups behave as `xor_one_path` (§7.3.2).
- **`TASK_GROUP.execution_rules`** (§6.3) is a list of `EXECUTION_RULE`,
  whose class carries no attribute and the text "TODO: define detail"
  (§6.3.7.4), while §7.3.2 says a group's state "will also be affected
  according to these rules". FerroTASK cannot compute a state from a rule
  with no defined content, so a group with a non-empty `execution_rules`
  refuses the artefact at load. Our own design, upstream report 17.
- **`CONDITION_GROUP`** is if, else-if, else, first match (§7.1.3); its
  branch conditions are EL. **`DECISION_GROUP`** is a case over
  `DECISION_GROUP.value` (the text's "DECISION_GROUP.test" in §7.1.3 is the
  attribute `value`, upstream report 2). Both are instantaneous in the text.
  Under the automation policy, a group whose conditions read patient data and
  whose branches remove tasks never selects unattended: removing tasks on a
  patient value is on the never-list (section 10.4), and no grant changes
  that. Its selection is always posted as a proposal the performer confirms
  (A2a), TP's "decision support" level, where "formal conditions are an
  attempt to provide support to users, but may be overridden" (§4.4.2.2).
  A group whose conditions read only workflow facts selects at once (A1).
- **`ADHOC_GROUP`** waits for a performer's choice and **`EVENT_GROUP`** for
  a branch event, each with its group or global timeout (§7.1.3).
- **`override_type`** (`allowed`, `allowed_with_reason`, `prohibited`) is
  honoured for branch selection; a performer can still cancel or abandon the
  task (§4.6.5). FerroTASK refuses to load a `prohibited` group whose
  branches hold a care-changing task with no performer (upstream report 14).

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

Clock times (`fixed_time`, `CALENDAR_EVENT`, `TIMELINE_MOMENT`) are read in
the deployment's time zone with the rules of section 25.3. A `CUSTOMARY_TIME`
term ("morning", "evening") has to be "resolved to computable intervals by
some means (e.g. a locale service API call), left up to the TP execution
system" (§6.9.2.1). FerroTASK resolves it through a deployment table that
maps each coded term to a local time interval, required for every term an
artefact uses (an unmapped term refuses the artefact at deployment), and
fires the event "at the earliest time of the interval" as §6.9.2.1 says.
The table is our own design.

The global work plan timeout is "TBD" in the text (§6.9.5). FerroTASK takes
it from the deployment record of the artefact (a required value at
deployment, with no default), so a blocked task always has a bound. Our own
design.

### 7.6 Dispatch: hand-offs, external and system requests

§7.2.1, §7.2.2 and §7.2.3 are each "TBD". **Our own design:**

- **`HAND_OFF`** posts a worklist item to the performer or role the hand-off
  names.
- **`EXTERNAL_REQUEST`** posts a request to an organisation's configured
  endpoint and waits for a `CALLBACK_NOTIFICATION` carrying its
  `request_id`.
- **`SYSTEM_REQUEST`** runs its `SYSTEM_CALL` against a configured system.
  Two systems are built in: `cdr.aql` runs a `QUERY_CALL` as a stored AQL
  query on the CDR (its `query_id` is the qualified stored query name, ITS-REST
  `POST /query/{qualified_query_name}`), and `gdl2.evaluate` evaluates a
  deployed GDL2 guideline for the plan's subject and binds its outputs to the
  plan's context variables (section 5.3). Any other system is a deployment
  entry with an endpoint and credentials. `SYSTEM_CALL.definition` is `@@` in
  the text (upstream report 5), so the call's signature is the configured
  system's.

### 7.7 Allocation and the worklist

TP §8.2.1 assigns work to an actor or a worker pool, which a performer then
claims; §8.2.2 de-allocates on disconnect or inactivity; resource allocation
is "TBD" (§8.2.3). FerroTASK identifies performers by their SMART access
token's subject and matches `TASK_PARTICIPATION.role` against role claims
named in deployment configuration. A claim is a worklist API call; an
unclaimed or inactive claim is released after a configured time.

**Activation waits for the principal performer.** "Before a materialised
Work Plan can be executed, at least the principal_performer must be
allocated for Task Plans containing Tasks within the current runtime
window" (§8.2.1), and the principal performer "is considered to have been
allocated when the work is claimed by the worker" (§8.2.1). FerroTASK
therefore refuses to activate an instance until every task plan with a task
inside the first runtime window has a claimed principal performer, and as
the window advances it holds back the tasks of a task plan whose principal
performer is not claimed, showing them on the worklist as awaiting a claim.
A de-allocation (§8.2.2) puts the task plan back into that state. The
worklist shows the activation request to the role of each
`principal_performer`, so the claim is how the plan starts. The
holding-back mechanism is our own design.

Worker task lists are outside TP: it "does not cover the model of worker
task lists" (§2.2.1); the worklist is FerroTASK's own index
over runtime state (AQL over a definition cannot answer "open tasks", as the
TP-examples issue list found). Our own design.

### 7.8 Resume

Forward, alternate-path and current-path resume follow §7.2.4: intermediate
tasks without a `wait_spec` are cancelled, an unsatisfiable intermediate is
overridden and recorded, and `retry` and `redo` are used only here.

## 8. The execution store

No specification governs the store: our own design throughout, on PostgreSQL
19 with every connection over TLS 1.3 with the server certificate verified
(the family rule; no shipped configuration ever disables verification). The
client is `sqlx` from the workspace's pinned set, with queries checked at
build time. Schema changes are forward-only migrations the server applies at
start under an advisory lock.

### 8.1 What it holds

| Table | Holds | Mutability |
|---|---|---|
| `artefact` | kind (`gdl2`, `tp`), declared id and version label, SHA-256 content hash, canonical bytes, uploader, upload time | insert only; the hash is the key |
| `approval` | artefact hash, state (`draft`, `approved`, `retired`), approver, role, time, reason, the customer's risk assessment reference, the action class of every output (section 10.1) | append only; the current state is the latest row |
| `automation_grant` | artefact hash, the A2b actions granted, approver, time, reason, risk reference, the controller's GDPR Art 22(2) and Art 9(2) grounds, the suitable-measures reference and the DPIA reference | append only; lapses with the hash (section 10.2) |
| `deployment` | which approved artefacts serve which hooks, guideline sets, triggers, timeouts and runtime windows | versioned rows |
| `plan_instance` | instance id (a FerroTASK UUID), artefact hash, EHR id, plan state, materialised plan | optimistic concurrency by row version |
| `task_state` | instance, task path, lifecycle state, claim, row version | changed only through the transition table |
| `timer` | timer id, instance, kind, due instant, idempotency key, claim, firing record | section 8.3 |
| `history` | every event: transitions, evaluations, commits, overrides, feedback; ids and HMAC digests only, with every subject identifier pseudonymised (8.5) | insert only for the application role; whole segments deleted only by the retention role (8.5) |
| `history_anchor` | one signed checkpoint per deleted segment: instance, the range of deleted sequence numbers, the chain head hash at the cut, the signing key id, the signature | insert only, by the retention role |
| `subject_key` | one pseudonymisation key per EHR, indexed by an HMAC of the EHR id | insert by the application role; deleted only by an erasure (8.5) |
| `commit_point` | the intent and outcome of each CDR commit | section 9.4 |
| `subscription` | change-detection cursors and the expressions they re-evaluate | moved by the scheduler |

The operational tables (`plan_instance`, `task_state`, `timer`,
`commit_point`, `subscription`) hold EHR ids, which are pseudonymous
personal data, while the instance runs; the history holds them only in
pseudonymised form. No table holds a clinical value, name or other
identifier (section 8.4 for the one opt-in exception).

**Retention.** Retention is configured per table group, and within the
history and decision records per artefact kind (GDL2 or TP) and per data
category the artefact's bindings read. That granularity follows EHDS Annex
II 3.4, which asks the harmonised components of an EHR system that store
health data to "support different retention periods and access rights that
take into account the origins and categories of electronic health data".
FerroTASK is not declared an EHR system (section 13.3), so this is a design
choice that keeps it able to meet that requirement. **Decision:** the
default period for history and decision records is three years from the
event, and a deployment may set a longer period and never a shorter one.
No law sets a period for these records, so the default is our own design
under GDPR Art 5(1)(e). The three years borrow the period EHDS Art 9(2)
sets for the access information a natural person can see ("available for
at least three years from each date of access"), because a decision record
is what explains such an access; Art 9(2) itself governs only that access
information. The access records of section 11.5 keep `ehds-logging`'s own
retention, which applies the Art 9(2) floor. A deployment that files
decision records with the medical record sets the period its own law asks
for, for example the Dutch WGBO period (Burgerlijk Wetboek Art 7:454(3)).
Deletion past the period is the retention role's job (8.5), never the
application's.

### 8.2 Transitions

A task transition is one database transaction: read the task row, check the
verb against the table of section 7.3, check the automation policy, write the
new state with the row version compared, and append the history record. A
concurrent transition on the same task loses the version check and is refused
with a conflict, never applied twice.

### 8.3 Durable timers

A timer's due instant is computed once, at activation or at window advance,
and stored. Several server replicas share the store; each scheduler loop
claims due timers with `SELECT ... FOR UPDATE SKIP LOCKED`, and the timer's
effect (the transition, the evaluation, the history record, any commit-point
intent) and its `fired_at` mark are written in the same transaction as the
claim. A timer therefore takes effect exactly once, whichever replica claims
it, and a replica that dies mid-transaction leaves the timer unclaimed for the
next loop. After a restart, overdue timers fire in due order with their
original due instant in the history. The clock is a port (`jiff`), so tests
drive time explicitly. In production the port reads PostgreSQL's clock: a
timer is due when its instant is not after the database's
`clock_timestamp()` in the claiming statement, so every replica claims by
the same clock and no replica's skew can fire a timer early or twice
(section 25.4). Ground in prior art: none of the FHIR reasoning engines
schedules anything after `$apply`; TP §8.1.2 asks for exactly this
conversion of plan time to clock time.

### 8.4 The history is the audit trail and the decision record

Every row in `history` is immutable and the store's application role holds no
`UPDATE` or `DELETE` privilege on it; only the retention role of 8.5 may
delete, and only whole segments behind a signed anchor. Each instance's rows
form a SHA-256 hash chain, so a removed or altered row is detectable. The
history holds no clinical value: only ids, references and HMAC digests, with
every subject identifier pseudonymised (8.5). The history's task rows
carry the fields of TP's `TASK_EVENT_RECORD` (§10.2: `task_id`,
`lifecycle_state`, `notifications_sent`, `entry_instances`,
`preconditions_satisfied`, `wait_conditions_satisfied`,
`lifecycle_transition_reason`) and its plan rows `TASK_PLAN_EVENT_RECORD`'s
(TP §10.1 lists "persist the full history" in the TP application among the
options, which FerroTASK takes).

Each evaluation, of a GDL2 guideline or of a TP condition, writes one
**decision record**:

- the artefact id, version label and content hash, and the engine version;
- the evaluation instant passed in;
- each input as a reference: EHR id and composition version uid (both
  pseudonymised, 8.5), path, and an HMAC-SHA-256 digest of the canonical
  JSON of the value read, keyed with a deployment secret (a plain digest of
  a low-entropy value such as a boolean could be reversed by trying every
  value) and recording the id of the key that made it (section 25.9);
- the terminology versions used;
- each rule or condition with its outcome (fired, not fired, unknown,
  ambiguous) and the reason;
- the outputs, the automation class, and for A2b the grant that allowed it;
- the acting person, or the process and the approving person.

The record holds references, not values: an openEHR composition version is
immutable, so a version uid and a path reproduce the value as long as the CDR
keeps the version, and the digest proves what was read. **Decision:** value
snapshots are off by default and a deployment may turn them on with
`[decision_record] value_snapshots = true`, a per-deployment opt-in. Turned
on, each input's canonical JSON is stored beside its digest, encrypted under
the EHR's key of 8.5 so that an erasure removes it with the key, FerroTASK then
stores priority-category data, the server says so at start and in its health
document, and the retention of section 8.1 applies to the snapshots too. No
specification governs this: our own design, under GDPR Art 25(2) (only the
data each purpose needs, by default). This record serves GDPR Art 15(1)(h) ("meaningful information about
the logic involved"), the explanation endpoint (section 11.4) and the
evidence a customer's device file needs.

### 8.5 Retention, anchors and erasure

No specification governs this: our own design, under GDPR Art 5(1)(e) and
Art 17.

**Two roles.** The application role inserts history rows and holds no
`UPDATE` or `DELETE` privilege on `history`. A separate retention role holds
`DELETE` on `history`, `INSERT` on `history_anchor` and `DELETE` on
`subject_key`, and nothing else. The retention role is never the
application's: it runs as `ferrotask retention run`, a separate scheduled
job with its own credential (a `_file` secret through `ferrohealth-secret`),
so a compromise of the serving process cannot delete history.

**Segments and signed anchors.** The retention job deletes whole segments
only: for one instance, the contiguous run of oldest rows whose events are
all past their retention period. Before it deletes a segment it writes one
`history_anchor` row, in the same transaction: the instance, the range of
sequence numbers deleted, the chain hash of the last deleted row (the chain
head at the cut), the time, and an Ed25519 signature over those fields by
the deployment's anchor key, with that key's id. A verifier starts the
remaining chain from the newest anchor and checks its signature, so the
chain still verifies after a purge, and a deletion without an anchor, or
one that does not meet the anchor's range, is detected. Retired anchor keys
stay for verification only (section 25.9).

**Pseudonymised subject identifiers.** Every identifier in the history that
resolves to the subject (the EHR id, a composition version uid, a subject
id from a hook) is stored encrypted under that EHR's own key from
`subject_key` (AES-256-GCM, a fresh key per EHR on first use). The key row
is found by an HMAC of the EHR id under a deployment secret, never by the
EHR id itself. The hash chain is computed over the stored ciphertext. The
explanation endpoint (section 11.4) decrypts with the EHR's key under the
caller's access.

**Erasure (GDPR Art 17).** An erasure of a subject, asked by the controller
for an Art 17 request or caused by the CDR deleting the EHR, destroys that
EHR's `subject_key` row (crypto-shredding). The history keeps its rows, so
every chain still verifies, but no row can be linked to the person any
more: the identifiers are ciphertext under a destroyed key, the value
digests are keyed digests of values with no subject, and the opt-in value
snapshots are ciphertext under the same destroyed key. Running instances
for that EHR are abandoned with a history record, and their operational
rows are deleted. The erasure itself writes a history record naming only
the HMAC index of the destroyed key. Whether an exception of Art 17(3)
applies, for example a legal obligation to keep the record (Art 17(3)(b)),
is the controller's call, made before it asks FerroTASK to erase.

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
a timeout, a `4xx` with its body) is a typed error with the upstream status
and body, never an empty result: an AQL failure is not "no data".

### 9.2 Input bindings over AQL

A GDL2 `INPUT` binding (archetype, optional template, element paths,
predicates) compiles at load into one AQL query per binding, parameterised by
EHR id, selecting the composition version uid and the bound paths. The query
is built as an `openehr-query` syntax tree and printed by its canonical
printer, never joined from strings, and a stored query a deployment registers
is parsed by the same crate before FerroTASK relies on its select clause. Predicates
on paths compile into the `WHERE` clause; `max` and `min` predicates compile
into `ORDER BY` with the tie-break of 6.4. TP `QUERY_CALL`s use stored queries,
which a deployment registers on the CDR through `PUT /definition/query/...`.
Our own design (GDL2 §1.7 makes bindings "agnostic to EHR data models" and
names no query form).

### 9.3 Change detection

ITS-REST 1.1.0 defines no subscription or change feed. **Decision:** FerroTASK
reads the reference CDR's change feed where the deployment has one, and polls
with AQL where it does not. The change feed is the reference CDR's own design
(a `read_change_feed` grant names a reader whose cursor moves over the CDR's
event outbox); FerroTASK's adapter is labelled as an extension, and AQL
polling over `commit_audit/time_committed` is the portable baseline every
ITS-REST CDR supports. A change event names an EHR and a composition; the
scheduler re-evaluates the subscriptions whose bindings it can affect. Our own
design, the same split FerroBRIDGE's ETL makes between its batch path and its
change-feed adapter.

### 9.4 Commit points

Results go to the CDR at named points, each a commit point in the store:
a task's capture data set at its `DATASET_COMMIT_GROUP` completion step (TP
§6.6.3), a performed task's entries, a GDL2 output the automation policy lets
through, and a plan's termination record where the artefact asks for one.

- **What is committed:** standard RM 1.1.0 compositions built from the
  customer's templates, never a TP class. A composition is built through the
  template's Web Template with `openehr-sdt` and checked as an RM instance
  before it is sent, so a malformed composition is refused in FerroTASK with
  its path, before the CDR sees it. Each entry carries
  `ENTRY.workflow_id` (an `OBJECT_REF` to the FerroTASK task, namespace
  `ferrotask`) for TP work, which TP §12.2 names for exactly this, and
  `CARE_ENTRY.guideline_id` (an `OBJECT_REF` to the artefact by id and hash)
  for GDL2 outputs. `TASK_EVENT_RECORD.entry_instances` records the committed
  versions forward (TP §12.2).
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
  never an artefact. Our own design.
- **Idempotence:** ITS-REST 1.1.0 defines no idempotency key. FerroTASK
  writes the commit point's intent with a deterministic key (instance, task
  path, commit point name, iteration) before the call, and puts the key in the
  `workflow_id` it commits. On a timeout or a restart with an intent and no
  outcome, it asks the CDR by AQL whether a composition with that key exists,
  and records the found version or commits again. A commit point never
  produces two compositions. Our own design.
- **Refusal:** a CDR refusal of the composition (a template violation, a
  `409`, a `412`) is a typed failure of the commit point, shown to the
  operator with the CDR's error body; FerroTASK never reshapes the
  composition to get it accepted.
- **Never an update of someone else's entry:** FerroTASK only creates
  compositions. It never updates or deletes a composition another party
  committed (the never-list, section 10.4).

### 9.5 Identity on every call

A call made for a person carries that person's identity: the caller's token,
exchanged for a CDR token by OAuth 2.0 Token Exchange (RFC 8693) with
`ferrohealth-smart`'s onward exchange (`client::onward`), as FerroBRIDGE's CDR
lane does, so the CDR's own logs and access control see the clinician. For a
CDS Hooks call the person is the user the trusted CDS client asserts, and
the exchange names the client as the actor (section 11.3). A commit made for a clinician names the clinician as the
committer in `AUDIT_DETAILS`. An unattended A2b commit names FerroTASK's own
software party as the committer, never a shared account and never a person who
did not act, and its audit description carries the decision record id, the
grant id and the approving person, so anyone reading the record sees that a
rule wrote it (section 10.5).

## 10. The automation policy

This section is the owner decision of 2026-12-09 (decision 9) as built. The
ground is the TP text ("Tasks posted to be done by the system are always
advisory", §4.6.5), GDPR Art 22 (a decision "based solely on automated
processing" with legal or similarly significant effect is allowed only
under Art 22(2), and under Art 22(4) may not rest on health data unless
Art 9(2)(a) or (g) applies "and suitable measures ... are in place"), and
MDR Rules 11 and 22 as MDCG 2019-11 rev.1 explains them. MDCG's Annex IV
classifies software that "adapts treatment of depression based on diagnostic
feedback" in class III under Rule 22, the rule for "Active therapeutic
devices with an integrated or incorporated diagnostic function which
significantly determines the patient management" (§4.2.5), and the same
software in class IIa under Rule 11(a) "When a specialist determines the
necessary cognitive therapy based on the outcome". That example concerns a
closed therapeutic loop. An unattended commit of a derived score is no such
loop; what the example shows is that taking the clinician out of the path
can change the class, which is why A2b needs the grant and the never-list
keeps the therapeutic actions out of every unattended path. How the engine
enforces it is our own design.

### 10.1 The classes

| Class | What | Default |
|---|---|---|
| **A0 bookkeeping** | materialising and activating plans on a person's request, transitions caused by performer input, timers, history, the worklist index | on |
| **A1 logistics** | notifications, reminders, worklist items, scheduling proposals, allocation, branching that only changes which advisory tasks are offered, `ADMIN_ENTRY` commits of an approved artefact whose output is classified `logistics`; triggered by time or a workflow event only | on |
| **A2a proposals** | GDL2 outputs as cards and suggestions, proposed orders as drafts awaiting a clinician, proposed task cancellations and branch selections awaiting a performer, proposals in the store | on |
| **A2b unattended derived scores and reprioritisation** | exactly the two actions owner decision 9 names: an unattended commit of a computed score (an output classified `score`, committed as `OBSERVATION` or `EVALUATION`), and reprioritising tasks from patient values | off; on only with a grant, the controller's recorded basis and the deployment switch (10.2) |
| **Never** | the list in 10.4, which includes cancelling tasks and branching that removes tasks unattended | refused in the engine |

An action is classified by three facts the engine checks without knowing any
clinical meaning:

- **The action class of each output, assigned at approval.** The
  non-author clinical approver (10.2) classifies every output archetype or
  template an artefact can commit into one closed action class: `order`,
  `order_cancel`, `discharge_transfer` (admission, discharge and transfer
  events), `dose_change`, `score`, `observation_note`, `logistics`,
  `task_cancel` or `other_clinical`. The list is closed: a new class is a
  FerroTASK release, never a configuration value. The classification is
  part of the approval row and lapses with the hash.
- **The RM class it commits.** `INSTRUCTION` and `ACTION` are orders and
  performed care; `OBSERVATION` and `EVALUATION` are derived clinical data;
  `ADMIN_ENTRY` is administrative. The class is read from the artefact's
  output (a GDL2 `OUTPUT` binding's `model_id`, a TP `DEFINED_ACTION.prototype`,
  a capture data set's template) and from the composition at commit. It is
  the second check, run beside the action class and never instead of it.
- **Its trigger.** Every expression's free variables are classified at load as
  patient-derived (populated from the CDR: a GDL2 `INPUT` binding, an
  `EXTERNAL_VARIABLE` with a `QUERY_CALL`) or workflow (a timer, a transition,
  plan state). An A1 action whose trigger reads patient data is A2b, as MDCG
  2019-11 rev.1 Annex I f.1 qualifies "automatic reprioritisation of the order
  based on patient data" as medical device software. That example is from
  the laboratory information system context of Annex I f.1, and FerroTASK
  reads it as the closest guidance on reprioritising from patient values.

**The never-list fails closed.** An unattended commit is allowed only when
every check passes: the action class is one the action's automation class
permits (`logistics` for A1, `score` for A2b), the RM class matches it, and
the trigger fits the class. A built-in deny-list of action classes is
refused for every unattended commit whatever the RM class: `order`,
`order_cancel`, `discharge_transfer`, `dose_change` and `task_cancel`. An
output with no classification is treated as never-allowed for every
unattended commit: it can still be proposed (A2a) or committed by a
clinician in one action under their own identity. So an unattended discharge
written as an `ADMIN_ENTRY` is refused by its action class even though its
RM class alone would have passed as A1. Our own design.

### 10.2 Turning A2b on

A2b runs only when all three hold:

1. **A grant on the artefact.** An `automation_grant` row tied to the
   artefact's content hash, naming the A2b actions it covers, approved by a
   person holding the customer's clinical-approver role who is not the
   artefact's author, with the time, the reason and the customer's risk
   assessment reference. A new hash has no grant: any change to the artefact
   lapses it. **The author is whoever the artefact names as its author**:
   for GDL2 the `description` metadata of `AUTHORED_RESOURCE` (its original
   author and other contributors, GDL2 §2.3 example; `GUIDELINE` inherits it, §5.2.2.1), for TP the
   same `AUTHORED_RESOURCE` metadata, which `WORK_PLAN` inherits (TP
   §6.2.5.1). The store refuses an
   approver whose identity matches any of them, as recorded in the artefact
   as uploaded; an artefact that names no author cannot be granted. The
   uploader is recorded too and may be a different person from both; an
   approver equal to the uploader is refused as well, so one person never
   uploads and grants alone. Matching a token subject to an author named in
   free text uses a deployment table of author identities, our own design.
2. **The controller's recorded basis.** GDPR Art 22 allows a solely
   automated decision with legal or similarly significant effect only under
   Art 22(2), and Art 22(4) adds that one resting on health data needs "point
   (a) or (g) of Article 9(2)" and "suitable measures". A clinical grant is a
   safety control, never a legal basis. The grant row therefore carries, as
   recorded by the controller: the Art 22(2) ground, which is (b), Union or
   Member State law that lays down suitable measures, or (c), the data
   subject's explicit consent; the Art 9(2) ground, (a) or (g); a reference
   to the suitable measures; and the reference of the DPIA, which Art 35(3)(a)
   and (b) make mandatory for this processing. The engine refuses to enable
   a grant that lacks any of them. FerroTASK checks that the basis is
   recorded and keeps it with every use; it does not judge whether the basis
   holds, which is the controller's responsibility.
3. **The deployment switch.** `[automation] unattended_clinical = true` in
   the server configuration; the default is `false`.

Cadasto never sets a grant, and no artefact ships with one. Every use of a
grant writes a history record naming it.

### 10.3 Where the engine checks

- **At artefact load:** an artefact that can produce a never-list action is
  refused, with the action and its path. An artefact that can produce A2b
  actions loads, and its load report lists them.
- **At deployment and approval:** the approver assigns the action class of
  every output (10.1), and the approval shows the A2b actions the grant
  would cover. Enabling a grant is refused without the controller's recorded
  basis and DPIA reference (10.2).
- **At run time:** before an A2b action, the engine checks the grant for the
  current hash, its recorded basis and the deployment switch; without all
  three, the action becomes an A2a proposal (a worklist item or a card for a
  clinician to confirm).
- **At commit:** the commit point re-checks every entry in the composition
  against the policy, by its approved action class and by its RM class, so
  a template that differs from what the load saw cannot carry an
  `INSTRUCTION`, an unclassified output or a deny-listed class through.

### 10.4 Never allowed

The engine refuses each of these with a typed refusal, whatever the
configuration:

1. an unattended order, cancellation, discharge or dose change: an unattended
   commit of an output whose action class is on the deny-list (`order`,
   `order_cancel`, `discharge_transfer`, `dose_change`, `task_cancel`) or
   that has no classification, whatever its RM class, and, as the second
   check, any unattended commit of an `INSTRUCTION` or an `ACTION`;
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
   that removes tasks unattended (sections 7.3 and 7.4); a performer
   confirms each such selection as a proposal.

A clinician may still commit an `INSTRUCTION` through FerroTASK in one action
under their own identity; what is refused is the unattended commit.

Each item has engine-level negative tests at load, at run time and at
commit (section 16), including an unattended discharge written as an
`ADMIN_ENTRY`, which the action class refuses although its RM class alone
would pass.

### 10.5 Recording

Every evaluation and transition writes its decision record with its
automation class (section 8.4). CDS Hooks feedback (accepted, overridden, the
override reason) joins the record of the card it answers, and the console
shows acceptance and override rates per artefact: a rate near 100 % is the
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
| Artefacts | upload (parse, validate, compile, report), read, list, the load report, retire |
| Approvals and grants | approve, retire, grant A2b, list; each a separate person from the uploader where section 10.2 says so |
| Deployments | bind approved artefacts to hooks, guideline sets, triggers, timeouts and windows |
| Plan instances | materialise for an EHR, change before activation, activate, terminate, read state and history |
| Tasks | the Figure 13 verbs of section 7.3 that a performer may cause, with `If-Match` on the task's row version; claim and release |
| Worklist | the caller's open items, filtered by role and access (11.3) |
| Explanations | one decision record by reference (11.4) |
| Callbacks | `SYSTEM_NOTIFICATION` and `CALLBACK_NOTIFICATION` from configured systems, each authenticated as that system |
| Evaluations | evaluate a deployed guideline or set for an EHR, returning outputs and the decision record id |

The operator API, which the console reads, is a separate route group that
returns no EHR id and no clinical value (section 12).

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
  example fills `card.summary`): `summary` and `detail` as the artefact wrote
  them, `uuid` equal to the decision record id, `overrideReasons` from the
  artefact, `suggestions` only as proposals, `systemActions` only for A1
  actions, and a `links` entry to the explanation (a SMART launch where the
  EPD supports one).
- **`source.label`.** CDS Hooks 2.0.1 makes it "A short, human-readable label
  to display for the source of the information displayed on this card".
  Where the artefact's template sets `source` (the GDL2 §4.4 example names a
  NICE guideline and its URL), the template's `label` and `url` win, since
  the artefact's author knows the source of the content. Where it sets none,
  FerroTASK fills `label` with the customer's artefact id and version label.
  Neither path ever names FerroTASK as the source. Our own design.
- **Language.** CDS Hooks 2.0.1 carries no locale in a request, and GDL2
  requires translations (§3.2). The card text comes from the guideline's
  term definitions in the language configured for the calling CDS client
  (its `iss`), falling back to the deployment's default language and then
  to the guideline's `original_language`. Our own design (section 25.5).
- **Feedback** (`POST {base}/cds-services/{id}/feedback`) records accepted
  and overridden outcomes, with the override reason, into the card's
  decision record.
- **Trust:** every call's bearer JWT is checked as §Trusting CDS Clients
  sets out: `alg`, `kid` and `typ` in the header; `iss` on a configured
  allow-list ("CDS Services SHOULD limit the CDS Clients they trust by
  maintaining an allowlist of iss and jku urls"); the key from the JWK Set
  at a `jku` on that allow-list, or from the client's configured key set
  when the JWT names no `jku`; `aud` equal to the URL of the endpoint being
  invoked; `exp` and `iat` within a bounded clock tolerance; and `jti`
  unseen within the JWT's lifetime, held in the store against replay.
  `ferrohealth-smart` has generic JWS, `jku` and `jti` support and no CDS
  Hooks client profile; the profile is FerroSMART #1187 (section 24.5),
  and FerroTASK does not write its own.
- **Errors.** CDS Hooks lets a service return "4xx and 5xx HTTP error codes".
  FerroTASK answers `200` with an empty card list when it evaluated and
  nothing fired or when an evaluation failed closed (11.3), logging the
  reason, and `503` with `Retry-After` when the client is over its
  concurrency limit or the CDR is unreachable (section 25.6, 25.8).

### 11.3 Acting for the user, and EHDS Art 8

The worklist, the explanation and every CDS Hooks evaluation run on behalf of
the user, under that user's access. "The fact that a natural person has
restricted access … shall not be visible to healthcare providers" (EHDS
Art 8). **Our own design** for meeting it:

- **API calls.** The caller's SMART token is exchanged for a CDR token (RFC
  8693), and every read the evaluation makes uses it. Data the user may not
  see is then absent to the evaluation, and the trace says "not available"
  without saying why (section 6.3).
- **CDS Hooks calls: who the user is.** `fhirAuthorization` carries no user
  identity. Its `access_token` is "the OAuth 2.0 access token that provides
  access to the FHIR server", its `subject` is "The OAuth 2.0 client
  identifier of the CDS Service", its audience is the client's FHIR server,
  and it is optional ("If the CDS Client chooses not to pass along an access
  token, the fhirAuthorization parameter is omitted"). FerroTASK never uses
  it to read the CDR. The user is asserted by the trusted CDS client: the
  client's signed JWT, checked as 11.2 says (§Trusting CDS Clients, `iss` on
  the allow-list, the key from its allow-listed `jku` or from
  configuration), together with the hook's `context.userId`. A call with no
  `context.userId` names no user and is refused.
- **CDS Hooks calls: reading as that user.** Every CDR read of the
  evaluation runs as that user through an RFC 8693 token exchange at the
  CDR's authorisation server: the user as the subject, the client's verified
  JWT as the `actor_token` (§2.1), so the issued token names the user and
  its `act` claim names the client (§4.1), through `ferrohealth-smart`'s
  onward exchange (`client::onward`). The CDR's own access control then
  decides what that user may see. Today `client::onward` takes its subject
  only from a verified token the caller presented, which a CDS client does
  not hold for its user; the subject asserted by a trusted client is a
  FerroSMART issue (#1188, section 24.5), and FerroTASK's CDS Hooks
  evaluation is blocked on it.
- **Failing closed.** With no exchange configured, or when the exchange
  fails, the evaluation answers no cards and logs the refusal with the
  reason. FerroTASK never reads the CDR under its own identity for a
  user-facing evaluation. The cost is interoperability: an EPD whose CDR's
  authorisation server will not exchange for its users gets no cards from
  FerroTASK, and that is the intended outcome.
- **The worklist** shows an item only when the user's CDR token can read the
  item's EHR; an item that fails the check is left out silently, and no count
  or page size reveals it. A timer-driven evaluation with no user writes a
  worklist item only, and the item's output is evaluated again under the
  user's access when the user opens it.

This identification of the user is our own design, recorded in the
implementation profile, and the EHDS Art 8 argument of this section rests
on it.

The restriction mechanisms are Member State rules (Art 8, fourth paragraph),
so this design is checked per jurisdiction (owner call OC3).

### 11.4 The explanation endpoint

`GET /api/v1/explanations/{decision_id}` returns the decision record of
section 8.4 under the caller's access: the artefact and its hash, the engine
version, the instant, each input as EHR id, composition version uid, path and
digest, each rule with its outcome and reason, and the outputs. It returns
references, never values: the EPD resolves the values under its own access
control. It serves GDPR Art 15(1)(h) as the CJEU read it in C-203/22 *Dun &
Bradstreet Austria* (an explanation of "the procedure and principles actually
applied").

### 11.5 Authentication and access logging

The API is a SMART App Launch 2.x resource server through `ferrohealth-smart`,
as the family's other servers are: every token checked, each route mapped to
the scope it needs, refusals as typed errors. Every access to patient data
through FerroTASK, attended or unattended, writes one EHDS Annex II §3.2
access record (provider, natural person or the process and its approving
person, data categories, time, origin) through the family's `ehds-logging`
crate, and the BALP `AuditEvent` through `ihe-atna` to the deployment's audit
record repository, as FerroBRIDGE's audit lane does. The same record carries
the content of a logged event NEN 7513:2024 §5 asks for (who, which patient,
what action, when, from where). Request logs carry the route template and never a body.

## 12. The operator console

`app/ferrotask-console` is its own binary and image, a client of the operator
API only, drawn on its server with FerroUI (`ferrohealth-ui`, pinned exactly),
in the console discipline of FerroBRIDGE's console: each request read once, the
page its path names drawn whole from FerroUI components, forms posting to
their own page, no WebAssembly, no npm, no authored script or inline style,
the CSP `script-src 'self'; style-src 'self'`, sign-in through
`ferrohealth-session`. A missing component is a FerroUI issue, never a local
copy. A boundary test holds which workspace crates it links.

**It shows no patient data.** No patient name, identifier, EHR id or clinical
value appears on any page. It shows:

- artefacts with their state, hash, author, approver and grants, and the load
  report of each;
- deployments and the automation policy in force, including the deployment
  switch;
- the plan definition graph, drawn with TP-VML's iconography where its
  palette's terms allow (open question Q12);
- running instances by FerroTASK instance id, with the materialised graph,
  task states, timers and the history;
- queues, commit points in the `commit pending` state (section 25.8) with the
  CDR's error body, timers overdue and
  scheduler health;
- acceptance and override rates per artefact (section 10.5);
- the audit of operator actions.

An operator who needs the patient behind a stuck instance uses a logged
"open in EPD" action that hands the instance's EHR id to the customer's EPD,
where the operator's own rights and the EPD's logging apply.

Ground: owner decision 8 (2026-12-09), and the EHDS reading in section 13.3:
a screen that shows a named patient's plan state or a rule output shows
category (a) data ("medical alerts", "plan of care", EHDS Annex I with
Recital 25), which would make the screen an EHR system screen.

## 13. The regulatory frame

### 13.1 Intended purpose

Owner decision 1 (2026-12-09): FerroTASK is a generic engine; Cadasto ships no
clinical content and makes no medical claim. The intended purpose, in the
draft wording of the research pass, for a regulatory professional to review
(owner call OC1):

> FerroTASK is a general-purpose workflow and rule execution server for
> openEHR. It executes openEHR Task Planning work plans and GDL2 rule sets that
> the deploying organisation authors, validates and approves, reads the data
> those artefacts bind from an openEHR CDR, records task state and rule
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

The ground is MDCG 2019-11 rev.1 §3.1 ("Software must have a medical purpose
on its own to be qualified as a MDSW"; "the intended purpose, as described by
the manufacturer of the software is relevant for the qualification") and §7
(modules: "It is the responsibility of the manufacturer to clearly delineate
the boundaries and interfaces of the various modules"). FerroTASK publishes
the module boundary statement §7 asks for: the engine has no medical purpose,
and an artefact with a medical purpose is the deploying organisation's device.
§7 also says non-medical functions "should not be excluded from the MDSW
description if they are necessary for the operation of the MDSW", so a
customer building a device on FerroTASK treats it as SOUP under IEC 62304.
FerroTASK supports that with a manufacturer pack: the SOUP description, this
architecture, verification reports, known anomalies, the changelog with semver
discipline, the SBOM and the security advisories. The automation policy's
never-list (section 10.4) is the inherent-safety control (EN ISO 14971:2019
clause 7.1) a customer's risk file can cite.

### 13.3 EHDS

An EHR system is software that lets priority-category data "be stored,
intermediated, exported, imported, converted, edited or viewed", intended for
healthcare providers in patient care (Art 2(2)(k)). Plan state and rule
outputs can themselves be category (a) data: Annex I lists "Medical alerts"
and "Plan of care" among patient summary contents, and Recital 25 applies the
rules to individual entries processed apart from the summary. **Design:** the
console shows no patient data (section 12), so the screen is outside Art
2(2)(k), and clinicians see FerroTASK's outputs in their own EPD. The engine
API's exposure under "intermediated", which the Regulation does not define,
remains (owner call OC2).

Art 25(2) bears on that question: "This Chapter shall not apply to general
purpose software used in a healthcare environment." Chapter III holds the
EHR system obligations (the harmonised components, self-certification), and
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
gives the Art 25(2) reading weight without settling it; it is part of OC2. The fallback keeps the engine able to adopt the
family's two harmonised components without redesign: one `ehds-logging`
record per access is already built in (section 11.5), and an export of the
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
  controller's: FerroTASK enforces that it is recorded (an Art 22(2)(b) or
  (c) ground, an Art 9(2)(a) or (g) ground, the suitable measures and the
  DPIA reference) before the grant can be enabled, and keeps it with every
  use. FerroTASK does not hold or judge that basis (section 10.2).
- **Art 25:** FerroTASK reads only the paths an artefact binds, keeps no
  clinical value in its store by default, and logs no clinical payload.
- **Art 15(1)(h):** the explanation endpoint (section 11.4).
- **Art 35:** the deploying organisation runs the DPIA; FerroTASK ships a DPIA
  input pack (data flows, categories, roles, retention, safeguards). A DPIA
  is mandatory before A2b is enabled (Art 35(3)(a) and (b)), and the grant
  carries its reference.
- **Art 17:** erasure by crypto-shredding the per-EHR key, with the hash
  chain left verifiable (section 8.5).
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
after each release, shipped in the newest release only (Art 13(10)), with
the end month printed in each release's notes (Art 13(19)). Each security
update stays available after it is issued "for a minimum of 10 years or for
the remainder of the support period, whichever is longer" (Art 13(9)), so
released versions and their artefacts are never withdrawn.

NEN 7510, 7512 and 7513 (the current editions, NEN 7510-1:2024 and NEN
7513:2024) bind the hospital (Besluit elektronische gegevensverwerking door
zorgaanbieders); FerroTASK supports them through the access record of
section 11.5 and verified TLS on every connection.

## 14. Examples and conformance corpora

Owner decision 7 (2026-12-09): examples ship for development, testing and
demonstration only, never for production. Each corpus is vendored verbatim by
a committed `scripts/vendor/<corpus>.sh`, with a `PROVENANCE.md` recording its
source, commit, licence statements and the "not for clinical use" status. The
server binary carries no example; only the testkit loads them.

**Licences of example content (owner decision 14, 2026-12-09; OC6
closed).** The industry standard applies:

- Third-party archetypes and templates keep their upstream licence
  verbatim. openEHR CKM and Foundation content is CC BY-SA 3.0.
- Content with no stated licence is never committed. Its vendor script
  fetches it at build time into an ignored directory and writes its
  provenance beside it there. `openEHR/adl-archetypes` states no licence,
  so its TP material is handled this way.
- FerroTASK's own example archetypes, templates, task plans and guidelines
  are CC BY-SA 4.0.
- The code stays BUSL-1.1.

`openEHR/TP-examples` states CC BY-SA 3.0 in its `LICENSE` at the pin, so it
is vendored with that licence kept verbatim.

| Corpus | Pin | Licence | Use |
|---|---|---|---|
| `openEHR/gdl-guideline-models` | `f11cfd534d6fb4bd5def85b0c96d6ed17a5defe0` | Apache-2.0; README: "demonstration purposes only and should NOT be used to make medical decisions" | the main GDL2 corpus: 1150 guidelines, 694 `*.test.yml`, 88 fixtures, archetypes and OPTs |
| `bjornna/gdl2` test resources (the preserved Cambio GDL2 interpreter) | `139ce841b15cd9547737dc203ded3d2cf50cea2f` | Apache-2.0 | 29 language-feature cases |
| `openEHR/specifications-CDS`, `docs/GDL2/` | `99f5bb102e31d5ec76f041c9cac7930e21232d84` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the GDL2 text oracle and its four examples |
| `openEHR/specifications-PROC`, `docs/` | `4b367a8f305169b4477beb2d037c6b63c75f19ab` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the TP text oracle, the class tables for the diff test, the process examples |
| `openEHR/specifications-LANG` | `46406fe57c606aba7c0c7a9fd60a31bc7749c175` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the EL text |
| `openEHR/openEHR-antlr4`, `reader_common/src/main/antlr/` | `3494da942f3ed35963279837447b3039dd098e20`, the commit `openehr-lang` 0.8.1 parses (section 3) | Apache-2.0 | not vendored by FerroTASK: the grammar lives in `openehr-lang`, which vendors it, and FerroTASK records only the pin, which moves with `openehr-lang` (FerroEHR #7355) |
| `openEHR/specifications-ITS-REST` | `24058992d5fa96e8dfbd855d9c133f328387fc09` | CC BY-ND 3.0 (documents' `info.license`), Apache-2.0 (repository `LICENSE`) | the CDR wire, as FerroBRIDGE vendors it |
| `openEHR/adl-archetypes`, `Example/openEHR/task_planning/` and `ADL2-reference/validity/templates/openehr-TASK_PLANNING-*` | `093c77ea003742b9540e3dd377d615e2b26f2996` | none stated in the repository | never committed: fetched at build time into an ignored directory with its provenance (owner decision 14) |
| `openEHR/TP-examples` | `74a458e8573ced3301a02a7a9e939697994ddd9b` | CC BY-SA 3.0 (its `LICENSE` at the pin), kept verbatim | scenario input; its JSON does not conform to the TP model (upstream report 13), so FerroTASK writes its own TP cases from these scenarios and never edits the vendored files |

**Expected outputs are judged, never trusted.** The `*.test.yml` format is a
Cambio tooling convention defined in no openEHR specification, and its
expected outputs were produced by Cambio's engine, which is closed. Each case
FerroTASK fails is adjudicated against the GDL2 text and the semantics of
section 6: where the corpus is right, FerroTASK is fixed; where the corpus
encodes behaviour the text does not support or section 6 decides otherwise,
the case is recorded with its citation in the pass list's exceptions and, if
the text is at fault, as an upstream report. The pass list is held by
`scripts/checks/conformance.sh` (a regression fails, a new pass asks for the
list), and its count is a badge. The 64 guidelines that read
`$currentDateTime` need a pinned clock the format does not carry; FerroTASK
keeps a sidecar file per such case in its own conformance tree, never in the
vendored files.

### 14.1 Errata and patches

The vendored corpora stay verbatim under `docs/specs/<corpus>/`, fetched and
sha256-pinned as before (the vendored-inputs rule). **Decision:** FerroTASK
records every defect, contradiction and silence it meets in a specification
in one machine-readable file of its own, `docs/profile/errata.yaml`, written
in FerroTASK's words with no copied specification text. Each entry carries:

- an id (`ERR-TP-007`, `ERR-GDL2-018`);
- the specification and its pin (section 3);
- the section anchor;
- the defect kind: `typo`, `missing`, `contradiction`, `silent` or
  `broken-link`;
- a short description in FerroTASK's words;
- FerroTASK's behaviour at that point;
- the ids of the tests that pin that behaviour;
- the number of the `upstream-report` issue, where one is filed;
- the path of its patch, for an entry that corrects text.

**Patches correct text; a silence stays an entry.** Where a specification is
wrong (a typo, a wrong attribute name, a broken include path), FerroTASK
keeps a patch in its own repository, at
`docs/specs/<corpus>/patches/NNNN-<slug>.patch`, one defect per patch. Each
is a unified diff with zero context (`-U0`), so it carries only the lines it
changes. Each starts with a header naming the errata id and the FerroTASK
issue, and an attribution line: the text is © openEHR Foundation under
CC BY-ND 3.0, and the patch is a FerroTASK correction, not an openEHR
publication. Where a specification is silent, there is nothing to correct,
and the errata entry stands alone with no patch. FerroTASK does not send
these patches upstream for now; the `upstream-report` issues stay the
record.

**Applying them.** `scripts/vendor/apply-patches.sh` applies a corpus's
patches in order to a copy in an ignored build directory,
`target/specs-patched/<corpus>/`. The patched text is never committed and
never put in a release artefact, image, crate or book. The model diff tests,
the corpus runners and the grammar-derived tests read the patched tree;
everything else reads the verbatim one.

**The licence reasoning**, our own design: the verbatim text is
redistributed unchanged as the vendored-inputs rule requires; a patch holds
only the minimal changed lines, with attribution, and says it is not an
openEHR publication; and the patched text is never redistributed, since
CC BY-ND 3.0 allows no adaptation to be shared. The design is revisited
once the Task Planning licence decision is published (section 2.1).

**How the code uses the errata.** The model diff tests of section 4.1 read
the errata entries as declared, named exceptions: a difference between the
class tables and the Rust model that no entry declares fails, and so does an
entry that no longer matches a real difference. Engine code that applies an
entry cites its id in a `// NOTE:`. The errata file is the source of the
implementation profile (section 2.1), which is generated from it and from
the design decisions of this document, so the profile and the tests never
disagree. No specification governs this: our own design.

## 15. Workspace layout

`[workspace] resolver = "3"`, members `crates/*`, `app/*` and `tools/*`, with
the family's lint tables and release profile copied from FerroPIX.
**Decision:** the reusable library crates are published on crates.io as the
family publishes its crates, through Trusted Publishing from the release
lane, each holding its crates.io name at 0.0.0 until its first publish:
`ferrotask-tp`, `ferrotask-gdl2`, `ferrotask-engine`, `ferrotask-cds-hooks`
and `ferrotask-operator-api`. The store, the CDR adapter, the binaries and
the testkit are not published. Our own design, the family's practice.

| Path | Role | Layer |
|---|---|---|
| `crates/ferrotask-tp` | TP definition validation over `openehr-proc`'s generated model, the materialised runtime model (section 4.1), and the diff test against the patched class tables | hand-written over a generated model |
| `crates/ferrotask-gdl2` | GDL2 reading onto `openehr-cds`'s generated model (JSON and ODIN), the expression grammar of section 5.2, validation, the compiled program, and the diff test against the patched class tables | hand-written over a generated model |
| `crates/ferrotask-engine` | the core with no I/O: the GDL2 evaluator, the TP materialiser and executor, the `ElBuilder` FerroTASK gives `openehr-lang` and the expression tree it builds, the transition table, the automation policy, decision records as values, and the port traits (CDR, terminology, clock) | hand-written |
| `crates/ferrotask-store` | the PostgreSQL 19 store: migrations, artefacts, approvals, grants, instances, transitions, durable timers, history with its hash chain, commit points | hand-written |
| `crates/ferrotask-cdr` | the CDR port's ITS-REST adapter over `openehr-its` `rest-client`, the AQL compilation of bindings into `openehr-query` trees, composition building through `openehr-sdt`, the change-feed reader and the AQL poller, commit points with reconciliation | hand-written |
| `crates/ferrotask-cds-hooks` | CDS Hooks 2.0.1 discovery, request, response, card and feedback types and the service surface | hand-written |
| `crates/ferrotask-operator-api` | the operator documents as serde types, shared by the server and the console | hand-written |
| `app/ferrotask-server` | the binary `ferrotask`: `serve`, `config check`, `healthcheck`, `artefact check`, `migrate`; the REST API, CDS Hooks, the scheduler, the SMART resource server, the audit lane, on the family crates of section 24 | hand-written |
| `app/ferrotask-console` | the operator console of section 12 | hand-written |
| `tools/ferrotask-testkit` | the fixture CDR adapter, the corpus runners, the clock sidecars, containers (PostgreSQL 19 and the reference CDR, each image by digest) behind an end-to-end gate | test support |
| `docs/specs/` | the vendored corpora of section 14, and FerroTASK's own patches beside each (section 14.1) | vendored; patches hand-written |
| `docs/profile/` | `errata.yaml` (section 14.1) and the implementation profile generated from it | hand-written source, generated profile |

No FerroTASK crate is generated: the generated TP and GDL2 models come from FerroEHR's `openehr-proc` and `openehr-cds` (section 4.1). The engine core depends on no async runtime, database
client or HTTP crate; a boundary test holds that. The family crates FerroTASK
takes are listed in section 24.

## 16. Verification

- **Unit and property tests** per crate. The transition table is tested
  exhaustively: every state and verb pair, allowed or refused. GDL2 evaluation
  is property-tested for determinism (the same inputs in any read order give
  the same trace).
- **The model diff tests** of section 4.1, with the errata file of section
  14.1 as their only exception table.
- **The errata and patch guard**, `scripts/checks/errata.sh` in CI: every
  errata entry names at least one test id that exists; every open
  `upstream-report` issue on a specification has an errata entry and every
  entry with an issue number names an existing one, in both directions;
  every patch has an errata entry and a test, and every entry that corrects
  text has a patch; each patch applies cleanly to the pinned verbatim text,
  and a patch that no longer applies, or is already present (it
  reverse-applies), fails with "drop or rebase this patch", so an upstream
  fix is noticed.
- **The GDL2 load refusals** each have an asserted negative test: a `when`
  that reads a non-input variable outside the sequential dialect (6.2.1), a
  `FOR_ALL` over two bindings, a group with `execution_rules`, a next state
  Figure 13 cannot reach, and a timeout handler that names completed.
- **The corpus pass lists** of section 14: GDL2 guidelines, the GDL2
  interpreter's language cases, the EL examples, and FerroTASK's own TP cases.
- **The automation policy** has engine-level negative tests per never-list
  item, at load, at run time and at commit, among them an unattended
  discharge through an `ADMIN_ENTRY`, an unclassified output, each
  deny-listed action class, and a grant without a recorded basis or DPIA
  reference; and tests for A2b with and without the grant, the basis and
  the switch.
- **Retention and erasure:** the application role cannot delete history, a
  purge leaves a chain that verifies from its signed anchor, a deletion
  without an anchor is detected, and after an erasure no history row
  decrypts while every chain still verifies.
- **Timers** are tested for exactly-once effect across two schedulers on one
  store and across a kill and restart.
- **End to end**, behind the gate, against the reference CDR: a GDL2
  evaluation over committed compositions, a plan through to its commit points,
  reconciliation after a killed commit, the change feed and the poller.
- **Fuzzing** of the GDL2 JSON reader, the GDL2 expression parser and the TP
  JSON reader once each exists; the EL parser is fuzzed where it lives, in
  `openehr-lang`.
- **Performance** is measured against the previous release before v0.1.0
  and every stable release after it (the family's perf gate).

## 17. Supply chain and release

FerroTASK adopts FerroBRIDGE's release and CRA lane: a release cut from its
changelog section when a `v*` tag is pushed and its milestone is empty;
static binaries per target with per-target SBOMs and SLSA Build Level 3
attestations from reusable workflows; multi-platform GHCR images of the server
and the console on distroless static by digest; OpenVEX judgements under
`security/vex/` that a release is refused without; the scan-and-tag gate on
fixable HIGH and CRITICAL findings; `cargo deny`; the Keep a Changelog
Security rules; GitHub private vulnerability reporting and
`security@cadasto.com`; a GHSA per fixed vulnerability. `compose.yaml` is a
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
    U1["FerroEHR #7357, #7358<br/>EL type checker and evaluator"] -.->|"blocks"| C
    U2["FerroEHR #7361<br/>openehr-proc, openehr-cds"] -.->|"blocks"| B
    U2 -.->|"blocks"| C
    B --> D["v0.0.4<br/>CDR round trip:<br/>ITS-REST port, AQL bindings,<br/>commit points, change feed"]
    C --> D
    D --> E["v0.0.5<br/>CDS Hooks and worklist:<br/>REST API, SMART, cards,<br/>feedback, explanations, audit"]
    E --> F["v0.0.6<br/>operator console"]
    F --> G["v0.1.0<br/>first stable release"]
```

- **v0.0.1, the foundation.** The working discipline, the CI tier without
  Rust and the README (in flight), this record, then the Cargo workspace with
  every lint, the vendor scripts and `PROVENANCE.md` files with their
  `docs/VERSIONS.md` rows, the errata file with its guard (section 14.1),
  the store's first migrations with verified TLS,
  the server shape on the `ferrohealth-*` crates (`serve`, `config check`,
  `healthcheck`), the testkit skeleton, and the release lane (Dockerfile,
  compose, release workflows, the CRA documents).
- **v0.0.2, GDL2 evaluation.** The GDL2 reader onto `openehr-cds`'s
  generated model with the diff test (blocked on FerroEHR #7361), the expression grammar, compile at load, the evaluator with the
  semantics of section 6, the terminology port with `$subsumes`, decision
  records, `ferrotask artefact check`, and the corpus pass list with its
  badge.
- **v0.0.3, TP execution.** TP definitions over `openehr-proc`'s generated
  model with the diff test (blocked on FerroEHR #7361), TP conditions
  through `openehr-lang`'s EL with FerroTASK's builder, materialisation and
  activation, the transition table,
  groups and their aggregate state, waits, events and durable timers, resume,
  the automation policy at load, run time and commit, and FerroTASK's own TP
  cases. Everything that type-checks or evaluates an EL condition is blocked
  on FerroEHR #7357 (the type checker) and #7358 (the evaluator), and the
  `DECISION_GROUP.value` case also on #7354; the v0.0.3 issues carry those
  blocked-by edges, and no FerroTASK copy stands in. The TP model, the
  transition table, timers and the policy do not need them and go first.
- **v0.0.4, the CDR round trip.** The ITS-REST adapter, AQL compilation of
  bindings and stored queries, commit points with reconciliation, identity on
  every call with token exchange, the change-feed reader and the AQL poller,
  end-to-end tests against the reference CDR.
- **v0.0.5, CDS Hooks and the worklist.** The REST API with its OpenAPI
  document, the SMART resource server, CDS Hooks discovery, services, cards
  and feedback, the worklist under the user's access, the explanation
  endpoint, and the `ehds-logging` and ATNA lane. The CDS client JWT profile
  and the exchange for a user a trusted client asserts are FerroSMART
  issues (section 24.5), which the CDS Hooks issues are blocked on.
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
| TP licence change | watched; no fork now; the implementation profile answers the text's gaps; the pin moves to a republished version; OC8 after the outcome | openEHR Licensing Changes Policy v1.0 (approved 2026-07-08); outcome unpublished on 2026-12-09 (2.1) | taking a fork now; a modified copy of the text |
| TP and GDL2 models | generated by FerroEHR's `openehr-codegen` from FerroHEALTH-authored, unofficial P_BMM schemas into `openehr-proc` and `openehr-cds`; a diff test against the patched class tables with the errata as exceptions | owner decision 2026-12-09; no official BMM in ITS-BMM at `1c678406`; the family generates every openEHR model (4.1) | hand-written models; the archie PROC BMM; an XMI reader |
| RM | the published `openehr-*` crates, RM 1.1.0 | family rule; RM 1.1.0 is released (4.2) | a local RM model |
| TP serialisation | canonical JSON applied to the TP classes | no specification defines one: our own design (4.3) | an invented format |
| TP conditions | EL through `openehr-lang`'s parser and FerroTASK's `ElBuilder`; the missing pieces are FerroEHR features | TP §5.2 names EL; the family reuse rule (5.1, 24) | BEL; an ANTLR runtime; a `ferrotask-el` crate |
| Family crates | reuse every published family crate that covers a need, never a local copy | the owner's reuse rule (24) | local models, clients or parsers |
| Corpus dialects | `fired()`, `gdl_version 2.1`, `bindings`/`elements` and sequential `when` reads as documented extensions, read and never written, each with its tracker issue | the corpus uses them widely; GDL2 silent or self-contradictory: our own design, decided by the orchestrator under the owner's delegation (6.2.1, 6.7) | refusing them; writing them |
| Value snapshots | off by default, a per-deployment opt-in | GDPR Art 25(2): our own design (8.4) | always on; forbidden |
| Retention | configurable per table group, artefact kind and data category; default three years, never shorter; deleted only by a separate retention role, segment by segment behind signed anchors | our own design under GDPR Art 5(1)(e); EHDS Annex II 3.4; the period borrowed from Art 9(2) (8.1, 8.5) | unbounded history; deletion by the application role |
| Crates.io | the reusable library crates published as the family does | family practice (15) | publishing nothing |
| CRA support period | the family policy: five years after each release, fixes in the newest release | CRA Art 13(8), (10), (19) (13.6) | a FerroTASK-only period |
| FHIR exposure | through FerroBRIDGE later, never in FerroTASK | the family split of products (23) | FHIR resources in FerroTASK |
| Decision Language | not implemented; decision logic in GDL2 | DL PAUSED, execution model TBD (5.3) | an own language under DL's name |
| GDL2 grammar | our own, from the text and the corpus | the normative link is a 404 (5.2) | the GDL1 JavaCC file; the gdl-tools file |
| GDL2 semantics | priority descending and `when` reading only inputs (GDL2 §5.2.2.3); chaining across guidelines (§3.5); `round`, `ceil`, `floor`, `abs` per §5.3.2.7; our own design for the tie-break, the single pass, no re-firing, Kleene logic, `.precision`, `FOR_ALL`, absent never defaulted, guideline sets and the injected clock | GDL2 where it speaks, our own design where it is silent (6) | Drools-style forward chaining; hash order |
| Maths | binary64 with a pure-Rust `libm` | identical results on every target (6.6) | the platform maths library |
| Terminology | `$subsumes` on the terminology server | the family terminology rule (5.4) | an embedded code system |
| Plan storage | FerroTASK's store, never the CDR | RM 1.1.0 has no `WORK_PLAN`; TP §8.3 (7.1) | TP compositions in the CDR |
| Transition table | Figure 13 as a closed table, its names as API verbs | the only place the transitions exist (7.3) | an own vocabulary |
| Timeout and callbacks | a timeout abandons by default and never completes; callback edges per the §6.9.5.1 table; next states Figure 13 cannot reach refused at load; global timeout required at deployment | TP §6.9.4.3, §6.9.5.1; never-list (7.3, 7.5) | a default timeout; completion by timeout |
| Dispatch | hand-off to worklist, external request with callback, system request to configured systems with `cdr.aql` and `gdl2.evaluate` built in | TP §7.2 TBD: our own design (7.6) | |
| Store | PostgreSQL 19, verified TLS, `sqlx` | family line and TLS rule (8) | an embedded store |
| Timers | claim, effect and mark in one transaction with `SKIP LOCKED` | exactly-once effect across replicas and restarts (8.3) | an in-memory scheduler |
| History | append-only, hash-chained; ids and HMAC digests only, subject identifiers pseudonymised per EHR; one record serves audit, decision record and TP history | TP §10.1 permits history in the application (8.4, 8.5) | separate audit and history stores |
| Erasure | crypto-shredding the per-EHR key; chains stay verifiable | GDPR Art 17: our own design (8.5) | deleting rows and breaking the chain; no erasure |
| Input digests | HMAC-SHA-256 with a deployment key | a plain digest of a low-entropy value is reversible (8.4) | plain SHA-256; stored values by default |
| CDR access | one port; ITS-REST adapter; fixture adapter in the testkit | testability without a server (9.1) | direct client calls from the core |
| Change detection | the reference CDR's change feed as an extension, AQL polling as the baseline | ITS-REST has no feed (9.3) | polling only; feed only |
| Commit idempotence | intent with a deterministic key in `workflow_id`, reconciled by AQL | ITS-REST has no idempotency key (9.4) | blind retry |
| Identity | token exchange (RFC 8693) for people; for CDS Hooks the user the trusted client asserts (its JWT plus `context.userId`) as subject and the client's JWT as `actor_token`; FerroTASK's software party for A2b | EHDS Annex II §3.2; CDS Hooks 2.0.1 §Trusting CDS Clients; never-list: our own design (9.5, 11.3) | a shared service account; `fhirAuthorization` as a user token |
| Automation | owner decision 9; A2b exactly derived scores and reprioritisation; classified by approver-assigned action class, RM class and trigger, failing closed; A2b enabled only with the controller's recorded basis and DPIA reference; checked at load, run time and commit | GDPR Art 22(2), 22(4), 35(3); MDR Rules 11 and 22; TP "always advisory" (10) | configuration flags without engine checks; classification by RM class alone |
| `ADMIN_ENTRY` artefact reference | `LOCATABLE.feeder_audit` | RM 1.1.0 has `guideline_id` on `CARE_ENTRY` only: our own design (9.4) | `links`; `other_participations` |
| `wait = False` | accepted on any dispatchable task; completes in TP history only, commits nothing clinical | TP §6.5, §6.9.5 (7.3) | refusing spec-valid artefacts |
| Errata and patches | `docs/profile/errata.yaml` in FerroTASK's words, the diff tests' exception table and the profile's source; `-U0` patches with attribution under `docs/specs/<corpus>/patches/`, applied only to an ignored build copy | CC BY-ND 3.0 allows no shared adaptation: our own design, revisited after the licence decision (14.1) | editing the vendored copy; publishing a patched text |
| API | own REST API plus CDS Hooks 2.0.1 with Feedback | no openEHR API exists (11) | FHIR `PlanDefinition/$apply` in FerroTASK |
| Art 8 | evaluate under the user's exchanged token; fail closed with no cards and a logged refusal without one | EHDS Art 8 (11.3) | evaluating with a service identity |
| Console | FerroUI, server-drawn, no patient data | owner decision 8; EHDS Annex I and Recital 25 (12) | a clinical viewer |
| Examples | vendored verbatim, never in the binary, judged against the text | owner decision 7 (14) | treating Cambio's outputs as the oracle |

## 20. Open questions

Each becomes a tracker issue, settled by the work of its milestone.

- **Q1. Loading ADL2 `TASK_PLANNING` archetypes and templates.** TP §4.5
  expects definitions as archetypes and templates of the TP classes, and the
  only examples are ADL2 (`adl-archetypes` `093c77e`). The `openehr-*` crates
  model no TP class; reading them needs an ADL2 parser over a TP class model,
  which `openehr-adl`'s ADL2 parser and flattener give for the syntax.
  Settled in v0.0.3, reading the build-time fetch of section 14.
- **Q2. The EL subset.** Closed by the amendment of section 5.1: the subset
  is the one `openehr-lang` realises, and the missing productions and the
  typing are `openehr-lang` issues.
- **Q3. Units.** Whether quantity comparisons with different units convert by
  UCUM (and through which crate) or refuse; GDL2 is silent.
- **Q4. ODIN GDL2.** Settled: `openehr-lang`'s `v1_1::odin` reader reads the
  ODIN form GDL2 §4.3.1 admits (section 4.3).
- **Q5. `$subsumes` in `ferrobridge-term`.** Settled for the operation, which
  the crate carries (section 5.4); the behaviour when the terminology server
  lacks the code system remains, settled in v0.0.2.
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
  value forms (ordinals, coded text, quantities with precision), and the
  clock sidecar format.
- **Q11. External systems.** The configuration shape for `EXTERNAL_REQUEST`
  endpoints and `SYSTEM_CALL` systems beyond the two built in.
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
need, and each has an errata entry (section 14.1), with a patch where the
text is wrong. By owner decision of 2026-12-09 nothing goes upstream for
now: the reports and the patches stay in this repository, and the issue is
the record. Every report has a milestoned implementation issue carrying
FerroTASK's decided, cited and tested behaviour (owner decision 10).

1. **TP:** §7.3.1 and §7.3.2 return `Initial`, and §6.2.3.2 says each task
   "starts in the initial state"; `TASK_LIFECYCLE` has no `initial` value (it
   starts at planned = 0).
2. **TP:** §7.1.3 evaluates "DECISION_GROUP.test"; the attribute is `value`
   (§6.7.5.6).
3. **TP:** §8.1.1 creates "an instance of EXECUTION_HISTORY" and §10.1 calls
   `EXECUTION_HISTORY` the root; the class is `TASK_PLAN_EXECUTION_HISTORY`
   (§10.2.1).
4. **TP:** §11.4.3 and §11.4.4 repeat `I_WORK_PLAN_DEFINITION` and
   `I_TASK_PLAN_MATERIALISED`; `I_WORK_PLAN_DEFINITION.plan()` returns
   `I_TASK_PLAN_DEFINITION`, which is never defined.
5. **TP:** §5.3.3.1 `SYSTEM_CALL.definition` has the placeholder type `@@`;
   `PARAMETER_DEF.type` is `EL_TYPE_DEF` while §5.2 uses `EXPR_TYPE_DEF`.
6. **TP:** `TASK_NOTIFICATION_RECORD.reciever` is a misspelling of `receiver`.
7. **TP:** the lifecycle transitions exist only in Figure 13; the text has no
   enumeration or table of them.
8. **EL:** Appendix A includes
   `openEHR-antlr4/master/combined/src/main/antlr/ElParser.g4`, a path that
   does not exist, and the published page shows "Unresolved directive"; the
   grammar is at `reader_common/src/main/antlr/`.
9. **GDL2:** §6.1 links the grammar in `gdl-lang/gdl2`, a repository that
   answers 404; no normative GDL2 grammar is published.
10. **GDL2:** §5.2.2.4 names the attribute `DATA_BINDING.bindings`; every
    example in the specification and the corpus uses `elements`.
11. **GDL2:** the expression grammar on the specification site predates the
    GDL2 function set (no `log1p`).
12. **Licence statements:** the `specifications-*` repositories' `LICENSE`
    files say CC BY-SA 3.0; the published documents and the governance page
    say CC BY-ND 3.0 for specifications.
13. **TP examples:** the `openEHR/TP-examples` JSON does not conform to the
    model (`principal_performer` is a string where the model has
    `TASK_PARTICIPATION`; `description` a string where it has `DV_TEXT`).
14. **TP:** `CHOICE_GROUP.override_type = prohibited` conflicts with "the
    human (or other) performer always knows best" and "Tasks posted to be done
    by the system are always advisory" (§4.6.5).
15. **TP:** a `DISPATCHABLE_TASK` with `wait = False` is "Automatically
    advanced to completed" on dispatch (the §6.4.1 table; §6.9.5 says it
    "transitions to the completed state"), which records work as done with
    no confirmation that it happened, against §4.6.3's statement that task
    states are "entirely reliant on the system receiving input from
    performers".
16. **EL:** the precedence table (LANG EL §Precedence and Parentheses, with
    the operator tables of §Primitive Operators) puts `or` above `xor`; the
    grammar it includes as its normative syntax binds `xor` tighter than
    `or` at `3494da94` (the `elBooleanExpr` alternatives in that order) and
    puts them on one level at `767ce213` (`elOrBinop`). `openehr-lang`
    follows the table.
17. **TP:** `TASK_GROUP.execution_rules` is a list of `EXECUTION_RULE`, a
    class with no attributes and the text "TODO: define detail" (§6.3.7.4),
    while §7.3.2 says a group's state is "affected according to these
    rules".
18. **GDL2:** §5.2.2.3 says "The when assertions may only mention 'input'
    type variables", while §4.3.5 lets local variables be used "within
    assertions and assignments", and the class description of `RULE` admits
    "environment variables" in conditions.

## 22. Owner calls

The amendment of 2026-12-09 decided seven of the thirteen calls as
FerroTASK's own design, each recorded where it applies: OC4 and OC5, the
corpus dialects (section 6.7); OC9, value snapshots (section 8.4); OC10,
publishing crates (section 15); OC11, the CRA support period (section 13.6);
OC12, history retention (section 8.1); OC13, FHIR exposure (section 23).
The owner closed OC6, the example licences, by decision 14 (section 14). The
calls below remain the owner's; their numbers are kept so earlier references
stay valid.

- **OC1. The intended purpose and the qualification rationale.** Sign-off of
  the wording in section 13.1 and a written qualification rationale against
  MDCG 2019-11 rev.1 Figure 1 by a regulatory professional, and whether to ask
  the IGJ for a view.
- **OC2. EHDS scope of the engine.** Whether the engine API "intermediates"
  priority-category data (Art 2(2)(k)); whether FerroTASK is "general purpose
  software used in a healthcare environment", to which Chapter III "shall not
  apply" (Art 25(2), with Recital 38's "general-purpose middleware"), which
  section 13.3 weighs; and whether to declare FerroTASK an EHR system ahead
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
  (`PlanDefinition`, `Task`, `CarePlan`) goes through FerroBRIDGE later, never
  into FerroTASK; FerroTASK keeps its own API and CDS Hooks, and takes
  `fhir-types` only for the FHIR resources CDS Hooks carries. Our own design,
  the family's split of products by protocol.
- **A clinical viewer.** Clinicians see FerroTASK's outputs in their own EPD
  (section 12).
- **Clinical content.** Cadasto ships no guideline or plan for production use
  (owner decision 1); the examples are test material (section 14).
- **Resource allocation**, which TP leaves "TBD" (§8.2.3), and appointment
  booking, which TP places outside (§2.2.2).
- **Learned or statistical components** (owner decision 2).

## 24. Reuse

The owner's rule: FerroTASK reuses the family's published crates and never
duplicates them. A need a family crate covers is met through that crate; a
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
| `openehr-its` | the canonical JSON codec, and the generated ITS-REST 1.1.0 client (`rest-client`), which is the production CDR adapter of section 9.1 |
| `openehr-query` | the AQL lexer, parser, typed AST and canonical printer: GDL2 bindings built as AQL trees and printed, stored queries parsed (section 9.2) |
| `openehr-sdt` | the Web Template and FLAT formats and RM instance checks: compositions built through the customer's template and checked before commit (section 9.4) |
| `openehr-adl` | ADL2 parsing and flattening, for the TP archetypes and templates of Q1 |
| `openehr-am` | the OPT and AOM2 models, for resolving binding paths against an archetype or template at load (section 6.8) |
| `openehr-term` | the openEHR terminology and its code sets (composition category, setting, ISM states) used in committed compositions |
| `openehr-lang` | the EL parser through `ElBuilder` (section 5.1) and the ODIN reader for the GDL2 ODIN form (section 4.3) |
| `openehr-proc` | the generated Task Planning `definition` and `history` model, from FerroHEALTH's PROC BMM (section 4.1, FerroEHR #7361) |
| `openehr-cds` | the generated GDL2 model, from FerroHEALTH's CDS BMM (section 4.1, FerroEHR #7361) |

### 24.2 From FerroSYS, FerroSMART and FerroUI: the `ferrohealth-*` crates

| Crate | Home | What FerroTASK takes |
|---|---|---|
| `ferrohealth-config` | FerroSYS | the configuration tree: file, environment, `--set`, `deny_unknown_fields` |
| `ferrohealth-secret` | FerroSYS | `_file` secrets and secret strings for the store, CDR and terminology credentials and the HMAC key of section 8.4 |
| `ferrohealth-telemetry` | FerroSYS | the console and request log that carries the route template and never a body |
| `ferrohealth-health` | FerroSYS | the health indicator registry and lifecycle (store, CDR, terminology, scheduler) |
| `ferrohealth-server` | FerroSYS | the HTTP stack, TLS listener, bounded drain, `serve`, `config check` and `healthcheck` |
| `ferrohealth-usage-report` | FerroSYS | the FerroPULSE usage report |
| `ferrohealth-perf` | FerroSYS | the perf gate against the previous release (section 16) |
| `ferrohealth-smart` | FerroSMART | the SMART App Launch 2.x resource server, its JWS verification with `jku` and `jti` support (no CDS Hooks client profile yet, section 24.5), and the RFC 8693 onward exchange of sections 9.5 and 11.3 |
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
| `ferrobridge-term` | the FHIR terminology client: `CodeSystem/$subsumes` for GDL2 `is_a` (section 5.4) |
| `ferrobridge-fhirpath` | not taken: FerroTASK asks for no CDS Hooks `prefetch` (section 11.2); taken only if prefetch templates are adopted later |

### 24.5 The family crate features FerroTASK needs

Each gap below is an issue on the crate's owning repository, filed with the
backlog of section 18, and no FerroTASK copy stands in for it:

- `openehr-lang` (FerroEHR, milestone v6.0.0), all features of a parser
  crate and none a specification defect: a public entry point for a general
  EL expression (#7354, blocks `DECISION_GROUP.value`); the move to the
  openEHR-antlr4 grammar at `767ce2137eef5fbf4e74251280244a831c2c874c`
  (#7355); decision tables, the `matches` leaf and the quantifiers (#7356,
  not a FerroTASK blocker); a type checker (#7357, blocks v0.0.3); an
  evaluator over the BASE functions the BMM names, usable by FerroEHR's own
  ADL2 rules too (#7358, blocks v0.0.3).
- `openehr-proc` and `openehr-cds` (FerroEHR #7361, milestone v6.0.0): the
  FerroHEALTH-authored PROC and CDS BMMs and the crates generated from them
  (section 4.1), which block the GDL2 and TP model work of v0.0.2 and v0.0.3.
- `ferrohealth-smart` (FerroSMART, milestone ferrosmart-v0.12.1): a CDS
  Hooks 2.0.1 client JWT profile in the resource server (#1187: `aud` equal
  to the invoked endpoint URL, `iss` and `jku` allow-lists, required `kid`
  and `typ`, `jti` replay protection); and an onward exchange whose subject
  is a user a verified system caller asserts, with that caller's JWT as the
  `actor_token` (#1188). Both block the CDS Hooks work of v0.0.5.

## 25. Operations

No specification governs anything in this section: each decision is our own
design, recorded here so that the product is complete from its first
releases.

### 25.1 Backup and restore

The store is backed up with PostgreSQL point-in-time recovery: base backups
and the archived WAL, kept for a configured horizon. A restore brings back a
store that is behind the CDR, so the server runs a reconciliation before it
serves:

- **Timers** are recomputed from state: every due instant is derived again
  from the restored plan instances, their activation instants and their
  runtime windows (section 8.3), never trusted from the restored `timer`
  rows alone. Overdue timers then fire in due order, as after a restart.
- **Commit points** with an intent and no recorded outcome, and every commit
  point newer than the restore point that the CDR may hold, are reconciled
  by AQL against the CDR by their deterministic key (section 9.4): a found
  composition is recorded, a missing one is committed again.
- **Erasures** made after the restore point are applied again before
  serving. Each erasure also writes a record to the deployment's audit
  record repository through the ATNA lane (section 11.5), which a restore of
  the store does not roll back, and the restore procedure reads them from
  there.
- **Anchors and keys** come back with the store; the anchor and HMAC keys
  live in the secret store, outside the backup (25.9).

### 25.2 One deployment per tenant

FerroTASK has no in-process tenancy. One deployment serves one organisation:
its own store, artefacts, grants, deployment switch, keys and configuration,
the family pattern. A hosting operator runs one deployment per customer.

### 25.3 Time zones

Each deployment has one configured IANA time zone, and the tz database is
pinned with the release, so a rule change is a release, never a silent
host update. A timer is stored as a UTC instant together with the local rule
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
language configured per CDS client, falling back to the deployment default
and then to the guideline's original language (section 11.2). The REST API
takes the same per-client setting.

### 25.6 Rate limits

On top of `ferrohealth-server`'s request limits, each CDS client and each
API client has a concurrency limit on evaluations. A call over the limit
answers `503` with `Retry-After`. AQL polling (section 9.3) runs at a
configured interval with a bound on queries in flight, so FerroTASK's load
on the CDR has a ceiling.

### 25.7 Observability

Metrics and traces go out through `ferrohealth-telemetry` over
OpenTelemetry: evaluation counts and latencies per artefact, timer lag,
commit-point outcomes, CDR and terminology call latencies and errors, and
queue depths. No metric label, span attribute or log line carries a
clinical value, an EHR id or a token.

### 25.8 When the CDR or the terminology server is down

- Calls are retried with bounded exponential backoff and jitter, and every
  attempt is in the history.
- A commit point whose retries run out moves to a visible `commit pending`
  state, shown in the operator console with the last CDR error; it is never
  dropped, and it is retried on the next schedule or by an operator action,
  with reconciliation (section 9.4) before each new attempt.
- A CDS Hooks call answers no cards and logs the reason; a timer-driven
  evaluation is retried as a timer.
- Change events missed during an outage are recovered from the change
  feed's resume position, or from the AQL poll watermark, which only moves
  forward once the events behind it are processed.

### 25.9 Keys

Every HMAC digest and every anchor signature records the id of the key that
made it. A rotation adds a new current key; a retired key stays for
verification only, for at least the retention period of the records it
covers, and never makes a new digest or signature. A compromised key is
retired at once, and the records it covers are marked in the console as
digested with a compromised key. Keys live in the secret store through
`ferrohealth-secret`.

### 25.10 Running plans and new versions

There is no live migration. A running instance finishes on its immutable
artefact version, and a new version applies to new instances. An operator
may terminate an instance and start a new one on the new version; the old
instance is abandoned (section 7.2) and the two histories link to each
other. Retiring an artefact stops new instances and new evaluations;
instances already running continue to their end, and any A2b grant on the
retired hash stops with the retirement.
