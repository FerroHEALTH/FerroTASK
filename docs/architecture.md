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
        CORE["Engine core, no I/O<br/>GDL2 evaluator, TP executor,<br/>EL evaluator, automation policy"]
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
    CORE --> PORT
    CORE <--> STORE
    SCHED <--> STORE
    PORT -->|"AQL, composition reads,<br/>contributions"| CDR
    CDR -->|"change feed or AQL poll"| SCHED
    CORE -->|"is_a, $subsumes"| TERM
    API -->|"token checks, token exchange"| IDP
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
(section 14) and carries every correction it needs as an upstream report
(section 21), never as an edited copy.

**Watched question: a licence change for Task Planning.** The openEHR
Licensing Changes Policy v1.0 (approved 2026-07-08) sets how openEHR changes
the licence of a specification, and it applies to PAUSED specifications
only. Task Planning is PAUSED, so it is in scope. GDL2 is STABLE, so it stays
under CC BY-ND and the policy does not touch it.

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
   with its citation, exactly what FerroTASK does there. The profile is
   FerroTASK's text about the specifications, never a modified copy of
   theirs (CC BY-ND 3.0 allows no derivatives), and the upstream reports of
   section 21 stay as filed.

### 2.2 The two specification licences

Every `openEHR/specifications-*` repository's `LICENSE` file says CC BY-SA 3.0,
while every rendered document and the governance page say CC BY-ND 3.0 for
specifications (<https://openehr.org/governance/>, "What's covered"). The
governance page puts "computable artefacts" (UML, XSD, JSON, BMM) under
CC BY-SA. FerroTASK records both statements in each `PROVENANCE.md` and treats
the stricter one, CC BY-ND, as governing the text. Upstream report 12.

## 3. Pinned versions

The pins move into `docs/VERSIONS.md` with the issue that vendors each corpus;
this table records the ground. A corpus is pinned by commit, never by a moving
tag or a `latest` URL.

| Component | Pin | Ground |
|---|---|---|
| Task Planning (PROC) | Release-1.7.0, `openEHR/specifications-PROC` tag `Release-1.7.0` at `4b367a8f305169b4477beb2d037c6b63c75f19ab`; status RETIRED, development PAUSED | the last released text; section 2.1 |
| GDL2 (CDS) | Release-2.0.1, `openEHR/specifications-CDS` at `99f5bb102e31d5ec76f041c9cac7930e21232d84` (2024-07-31); GDL2 document 2.0.0, STABLE | the only STABLE text in scope; the development text is unchanged in content |
| Expression Language (LANG) | development, `openEHR/specifications-LANG` at `46406fe57c606aba7c0c7a9fd60a31bc7749c175`; EL DEVELOPMENT | TP conditions are EL strings (TP §5.2); no released EL text exists (LANG Release-1.0.0 predates EL) |
| EL grammar | the grammar `openehr-lang` vendors and parses: `openEHR/openEHR-antlr4` `reader_common/src/main/antlr/{ElParser,ElLexer}.g4` with their imports, at `3494da942f3ed35963279837447b3039dd098e20` in `openehr-lang` 0.8.1; the move to the restructured grammar at `767ce2137eef5fbf4e74251280244a831c2c874c` (2026-10-09) is an `openehr-lang` issue; Apache-2.0 | the grammar EL Appendix A names; its published include path is wrong (upstream report 8); FerroTASK takes the pin of the crate that parses it, section 24 |
| BASE | Release-1.2.0 (STABLE) | the foundation types TP and GDL2 use (`Iso8601_*`, `Hash`, `List`, `Interval`, `AUTHORED_RESOURCE`) |
| RM | 1.1.0, the released generation, through the `v1_1` module of the published `openehr-rm` crate | the RM TP's examples and GDL2's bindings name; the reference CDR emits RM 1.1.0 and 1.2.0 side by side and defaults to 1.2.0 (open question Q15) |
| AQL (QUERY) | Release-1.1.0 (STABLE) | the query language of input bindings and stored queries |
| ITS-REST | Release-1.1.0, `openEHR/specifications-ITS-REST` at `24058992d5fa96e8dfbd855d9c133f328387fc09` | the family's CDR wire; the published `openehr-its` `rest-client` is generated from it |
| HL7 CDS Hooks | 2.0.1 (STU 2 Release 2), <https://cds-hooks.hl7.org/2.0.1/> | the standard decision-time integration an EPD already speaks; GDL2 §4.4 output templates target it |
| SMART App Launch | 2.x, through `ferrohealth-smart` | the family's resource-server crate |
| PostgreSQL | 19 | the family's database line (the reference CDR refuses an older server) |
| Rust toolchain | as `docs/VERSIONS.md` pins it (1.99.1, MSRV 1.98, edition 2024) | the family toolchain rule |
| FerroUI | `ferrohealth-ui`, pinned exactly | the family's console library, section 12 |
| Family crates | as `docs/VERSIONS.md` pins them, set by the issue that adds each dependency; the `openehr-*` crates at 0.8.1 on 2026-12-09 | section 24 |

## 4. The models

### 4.1 Task Planning and GDL2: hand-written, never generated

**Decision:** the TP model (the `definition` and `history` packages) and the
GDL2 model are hand-written Rust. Ground: there is no official machine-readable
source for either. The official BMM repository (`openEHR/specifications-ITS-BMM`)
holds AM, BASE, LANG, RM and TERM only; ITS-JSON and ITS-XML hold no PROC or
CDS schema; the only computable PROC and CDS artefacts the openEHR
repositories publish are MagicDraw `.mdzip` UML files. An unofficial PROC BMM
for 1.0.0, 1.5.0 and 1.6.0 lives in the `openEHR/archie` implementation
repository at `171fce61`. It was rejected as a generator input: it is an
implementation repository's file with `schema_lifecycle_state =
"development"`, its included schema ids (`openehr_rm_ehr_1.1.0`) do not match
ITS-BMM's single `openehr_rm_1.1.0`, and its licence is unclear (an Apache-2.0
file header against the governance page's CC BY-SA for computable artefacts).
An XMI reader for the `.mdzip` was rejected as a large tool for two models of
modest size (GDL2 is about twenty classes).

The family rule that a model is generated where a machine-readable source
exists does not apply, because none exists. If openEHR publishes an official
PROC or CDS BMM, the decision is reopened.

**The diff test.** Each hand-written model carries a test that reads the
class tables of the vendored specification HTML (TP §5 to §6 and §10, GDL2
§5) and compares every class name, attribute name, multiplicity and type with
the Rust model, through a declared mapping from openEHR names to Rust names.
A class or attribute in the text and absent from the model, or the reverse,
fails the build. A deliberate difference (the spelling `reciever` in
`TASK_NOTIFICATION_RECORD`, upstream report 6) is listed in the test's
exception table with its upstream report number. No specification governs the
test: our own design.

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
`STATE_TRIGGER` and the repeat terminate condition. TP §5.2 names the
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

What FerroTASK reuses and what goes upstream:

| Piece | Where it lives |
|---|---|
| Lexing EL, parsing every boolean production, operator precedence from the EL tables, literals as Foundation Types | reused: `openehr-lang` 0.8.1 (`v1_1::el`, `v1_1::lexer`) |
| The FerroTASK expression tree, name resolution against context variables, the classification of free variables for the automation policy (section 10.1) | FerroTASK's own, in the `ElBuilder` it implements in `ferrotask-engine` |
| A public entry point for a general `elExpression`: only `parse_boolean_expression_with` is public, and `DECISION_GROUP.value` is not boolean | upstream issue on `openehr-lang` |
| The move to the restructured grammar at openEHR-antlr4 `767ce213` (2026-10-09): stratified expressions, the ternary `?`, `when` condition tables, `\|\|` comments | upstream issue on `openehr-lang` |
| Decision tables (`dlCaseTable`, `dlConditionTable`), the `matches` constraint leaf and the quantifiers, each refused today | upstream issue on `openehr-lang` |
| A type checker over EL trees against a caller's type environment | upstream issue on `openehr-lang` |
| An evaluator of EL trees against a caller's value environment, with absent values as section 6.3 defines them | upstream issue on `openehr-lang` |

Until the upstream pieces ship, FerroTASK accepts the boolean conditions the
released parser reads (`SUBJECT_PRECONDITION`, `CONDITION_BRANCH`,
`STATE_TRIGGER`, the repeat terminate condition) and refuses an artefact whose
`DECISION_GROUP.value` or other non-boolean expression it cannot parse; the TP
work that needs a piece waits for its release, and no FerroTASK copy stands
in (the family's shared-crate rule). Q2 is closed: the EL subset is the one
`openehr-lang` realises.

EL is DEVELOPMENT and its object model, the BMM3 expression package, is
PAUSED. FerroTASK records the `openehr-lang` version it parses with, and a
change upstream is a new pin, never a silent one.

**Typing.** TP §5.2 types context variables with `EXPR_TYPE_DEF`, which it
marks for replacement by a BMM equivalent that was never published.
FerroTASK types each context value with a BASE foundation type or an RM
`DATA_VALUE` type, declared by the variable's populating call (a stored AQL
query's select clause, or a GDL2 guideline's output), and type-checks every
expression at artefact load with the `openehr-lang` type checker, handing it
that type environment. An expression that does not type-check refuses the
artefact. The type environment is our own design.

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
proposed upstream with report 9. The two JavaCC files are read as prior art,
never as the grammar.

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
templates (§4.4). It does not define rule order beyond a `priority` integer,
re-firing, chaining, conflict resolution, null semantics or the treatment of
missing and repeated values (prior art: the two Cambio engines disagree, one
a Drools production system with salience and `no-loop`, the other a single
sequential pass with no tie-break). **Everything in 6.1 to 6.6 is "no
specification governs this: our own design"**, chosen for determinism and
traceability and checked against the corpus (section 14), where a
disagreement is adjudicated against the GDL2 text and never matched
silently.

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

Rules run in one pass, ordered by `priority` descending (the higher number
first), ties broken by the rule's gt-code in ascending numeric order. Each
rule is evaluated once against the state the rules before it left. When its
`when` holds, its `then` assignments run in declaration order and are visible
to every later rule. A rule never re-fires in the same evaluation, and a
later assignment never re-evaluates an earlier rule. An assignment to the
same variable twice keeps the last value; both are in the trace.

Ground for each choice: descending order is what both Cambio engines did (the
Drools mapping gives the higher priority the higher salience; the GDL2
interpreter sorts `o2.priority - o1.priority`), so the corpus was written
against it. A single pass is the GDL2 interpreter's model and makes the trace
a list a reader can follow. The gt-code tie-break replaces the reference
interpreter's hash-map order, the exact defect the prior art names.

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

GDL2 says nothing about running several guidelines together. FerroTASK runs a
**guideline set**, a deployment record that names its members: each member's
`OUTPUT` elements may feed another member's `INPUT` elements of the same
archetype and path. The order is the topological order of those
output-to-input edges, ties broken by guideline id; a cycle refuses the set at
deployment. Inside a set, an output is passed in memory, never committed to
the CDR to be read back. A guideline outside a set never sees another's
outputs. Our own design, replacing the reference interpreter's list order
with no dependency analysis.

### 6.6 Numbers, time and determinism

Magnitudes are IEEE 754 binary64. The transcendental functions (`exp`, `log`,
`log10`, `log1p`, `sqrt`, `sin`, `cos`) are computed with a pure-Rust `libm`
implementation, so a result is the same bit pattern on every target a release
builds for; the platform's maths library is never called. `round`, `ceil` and
`floor` follow their RM and BASE meanings, and `.precision` rounds half away
from zero. `$currentDateTime` is the evaluation instant the caller passed in,
as a `jiff` timestamp with its offset; the core has no other source of time.
Same program, same inputs, same instant: same outputs and same trace, byte
for byte.

### 6.7 Recorded extensions

Three corpus dialects fall outside the GDL2 text. **Decision:** FerroTASK
accepts each as a documented extension that it reads and never writes: no
artefact, export or document FerroTASK writes uses one, and the load report
of every artefact that uses one names it. No specification governs this: our
own design, taken because the corpus uses them widely (`fired()` in 119 and
`gdl_version 2.1` in 263 of the 1150 guidelines, `elements` in every example)
and refusing them would refuse working artefacts over a point the text does
not settle. The crate documentation lists each extension with the corpus
evidence.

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
whole life. A new artefact version never changes a running instance; moving a
patient to it is a termination and a new instance (TP §8.1.4).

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
| planned | `not_needed` | cancelled | a performer |
| planned | `cant_do` | abandoned | a performer |
| available | `commenced` | underway | a performer |
| available | `done` | completed | a performer |
| available | `not_needed` | cancelled | a performer |
| available | `cant_complete` | abandoned | a performer |
| underway | `suspend` | suspended | a performer |
| suspended | `resume` | underway | a performer |
| suspended | `cant_complete` | abandoned | a performer |
| underway | `finished` | completed | a performer, or a callback (§6.9.5) |
| underway | `not_needed` | cancelled | a performer |
| underway | `cant_complete` | abandoned | a performer, or a timeout (§6.9.5) |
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
performer may override it, as TP allows (§4.6.3: "the performer is always
allowed to override the external and subject pre-conditions").

**Timeouts never complete clinical work.** A timeout moves a task to
abandoned, as §6.9.5 says, and never to completed. A dispatchable task with
`wait = False` goes straight to completed on dispatch (§6.9.5); FerroTASK
accepts `wait = False` only on an A1 system request (section 10), because it
records work as done with no confirmation (upstream report T2).

### 7.4 Groups and aggregate state

- **Sequential groups** follow the §7.3.1 algorithm, **OR-joins** the §7.3.2
  algorithm, and parallel groups their `concurrency_mode` (`xor_one_path`,
  `and_all_paths`, `or_first_completed`, `or_all_started`). The work plan's
  state is the AND over its top-level task plans (§7.3.3). Choice groups
  behave as `xor_one_path`.
- **`CONDITION_GROUP`** is if, else-if, else, first match (§7.1.3); its
  branch conditions are EL. **`DECISION_GROUP`** is a case over
  `DECISION_GROUP.value` (the text's "DECISION_GROUP.test" in §7.1.3 is the
  attribute `value`, upstream report 2). Both are instantaneous in the text.
  Under the automation policy, a group whose conditions read patient data and
  whose branches remove tasks is A2b: without an A2b grant its selection is
  posted as a proposal the performer confirms, TP's "decision support" level,
  where "formal conditions are an attempt to provide support to users, but may
  be overridden" (§4 Conditional structures). Section 10.3.
- **`ADHOC_GROUP`** waits for a performer's choice and **`EVENT_GROUP`** for
  a branch event, each with its group or global timeout (§7.1.3).
- **`override_type`** (`allowed`, `allowed_with_reason`, `prohibited`) is
  honoured for branch selection; a performer can still cancel or abandon the
  task (§4 Adaptive Modification). FerroTASK refuses to load a `prohibited`
  group whose branches hold a care-changing task with no performer (upstream
  report T1).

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
unclaimed or inactive claim is released after a configured time. Worker task
lists are "not covered" by TP (§2.2.1); the worklist is FerroTASK's own index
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
| `approval` | artefact hash, state (`draft`, `approved`, `retired`), approver, role, time, reason, the customer's risk assessment reference | append only; the current state is the latest row |
| `automation_grant` | artefact hash, the A2b actions granted, approver, time, reason, risk reference | append only; lapses with the hash (section 10.2) |
| `deployment` | which approved artefacts serve which hooks, guideline sets, triggers, timeouts and runtime windows | versioned rows |
| `plan_instance` | instance id (a FerroTASK UUID), artefact hash, EHR id, plan state, materialised plan | optimistic concurrency by row version |
| `task_state` | instance, task path, lifecycle state, claim, row version | changed only through the transition table |
| `timer` | timer id, instance, kind, due instant, idempotency key, claim, firing record | section 8.3 |
| `history` | every event: transitions, evaluations, commits, overrides, feedback | insert only |
| `commit_point` | the intent and outcome of each CDR commit | section 9.4 |
| `subscription` | change-detection cursors and the expressions they re-evaluate | moved by the scheduler |

The store holds EHR ids, which are pseudonymous personal data, and never a
clinical value, name or other identifier (section 8.4 for the one opt-in
exception). Retention is configured per table group. **Decision:** the
default for history and decision records is the legal minimum the research
pass found, three years from the event, the period EHDS Art 9(2) sets for the
access information a natural person can see ("available for at least three
years from each date of access"); the access records of section 11.5 keep
`ehds-logging`'s own retention, which never goes under that floor. A
deployment may set a longer period where its own law asks for one, for
example where it files decision records with the medical record and the
Dutch WGBO period (Burgerlijk Wetboek Art 7:454(3)) applies, and may never set
a shorter one. A row past its period is deleted by the scheduler in a
transaction that keeps the hash chain verifiable from the oldest kept row.
The choice of default is our own design under GDPR Art 5(1)(e).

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
drive time explicitly. Ground in prior art: none of the FHIR reasoning engines
schedules anything after `$apply`; TP §8.1.2 asks for exactly this
conversion of plan time to clock time.

### 8.4 The history is the audit trail and the decision record

Every row in `history` is immutable and the store's application role holds no
`UPDATE` or `DELETE` privilege on it. Each instance's rows form a SHA-256 hash
chain, so a removed or altered row is detectable. The history's task rows
carry the fields of TP's `TASK_EVENT_RECORD` (§10.2: `task_id`,
`lifecycle_state`, `notifications_sent`, `entry_instances`,
`preconditions_satisfied`, `wait_conditions_satisfied`,
`lifecycle_transition_reason`) and its plan rows `TASK_PLAN_EVENT_RECORD`'s
(TP §10.1 lets history live in the TP application "in full", which FerroTASK
does).

Each evaluation, of a GDL2 guideline or of a TP condition, writes one
**decision record**:

- the artefact id, version label and content hash, and the engine version;
- the evaluation instant passed in;
- each input as a reference: EHR id, composition version uid, path, and an
  HMAC-SHA-256 digest of the canonical JSON of the value read, keyed with a
  deployment secret (a plain digest of a low-entropy value such as a boolean
  could be reversed by trying every value);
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
on, each input's canonical JSON is stored beside its digest, FerroTASK then
stores priority-category data, the server says so at start and in its health
document, and the retention of section 8.1 applies to the snapshots too. No
specification governs this: our own design, under GDPR Art 25(2) (only the
data each purpose needs, by default). This record serves GDPR Art 15(1)(h) ("meaningful information about
the logic involved"), the explanation endpoint (section 11.4) and the
evidence a customer's device file needs.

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
lane does, so the CDR's own logs and access control see the clinician. A commit made for a clinician names the clinician as the
committer in `AUDIT_DETAILS`. An unattended A2b commit names FerroTASK's own
software party as the committer, never a shared account and never a person who
did not act, and its audit description carries the decision record id, the
grant id and the approving person, so anyone reading the record sees that a
rule wrote it (section 10.5).

## 10. The automation policy

This section is the owner decision of 2026-12-09 (decision 9) as built. The
ground is the TP text ("Tasks posted to be done by the system are always
advisory", §4 Adaptive Modification), GDPR Art 22(4) (a solely automated
decision with significant effect may not rest on health data unless Art 9(2)(a)
or (g) applies), and MDR Rules 11 and 22 with MDCG 2019-11 rev.1 Annex IV
(removing the clinician moves the same logic from class IIa to III). How the
engine enforces it is our own design.

### 10.1 The classes

| Class | What | Default |
|---|---|---|
| **A0 bookkeeping** | materialising and activating plans on a person's request, transitions caused by performer input, timers, history, the worklist index | on |
| **A1 logistics** | notifications, reminders, worklist items, scheduling proposals, allocation, branching that only changes which advisory tasks are offered, `ADMIN_ENTRY` commits of an approved artefact; triggered by time or a workflow event only | on |
| **A2a proposals** | GDL2 outputs as cards and suggestions, proposed orders as drafts awaiting a clinician, proposals in the store | on |
| **A2b unattended derived data and value-triggered logistics** | an unattended commit of a computed score or classification (`OBSERVATION`, `EVALUATION`); reprioritising or cancelling tasks from patient values; branching from patient values that removes tasks | off; on only with a grant and the deployment switch (10.2) |
| **Never** | the list in 10.4 | refused in the engine |

An action is classified by two facts the engine can check without knowing any
clinical meaning:

- **The RM class it commits.** `INSTRUCTION` and `ACTION` are orders and
  performed care; `OBSERVATION` and `EVALUATION` are derived clinical data;
  `ADMIN_ENTRY` is administrative. The class is read from the artefact's
  output (a GDL2 `OUTPUT` binding's `model_id`, a TP `DEFINED_ACTION.prototype`,
  a capture data set's template) and from the composition at commit.
- **Its trigger.** Every expression's free variables are classified at load as
  patient-derived (populated from the CDR: a GDL2 `INPUT` binding, an
  `EXTERNAL_VARIABLE` with a `QUERY_CALL`) or workflow (a timer, a transition,
  plan state). An A1 action whose trigger reads patient data is A2b, as MDCG
  2019-11 rev.1 Annex I f.1 qualifies "automatic reprioritisation of the order
  based on patient data" as medical device software.

### 10.2 Turning A2b on

A2b runs only when both hold:

1. **A grant on the artefact.** An `automation_grant` row tied to the
   artefact's content hash, naming the A2b actions it covers, approved by a
   person holding the customer's clinical-approver role who is not the
   artefact's author (the store refuses an approver equal to the uploader),
   with the time, the reason and the customer's risk assessment reference. A
   new hash has no grant: any change to the artefact lapses it.
2. **The deployment switch.** `[automation] unattended_clinical = true` in
   the server configuration; the default is `false`.

Cadasto never sets a grant, and no artefact ships with one. Every use of a
grant writes a history record naming it.

### 10.3 Where the engine checks

- **At artefact load:** an artefact that can produce a never-list action is
  refused, with the action and its path. An artefact that can produce A2b
  actions loads, and its load report lists them.
- **At deployment and approval:** the approval shows the A2b actions the grant
  would cover.
- **At run time:** before an A2b action, the engine checks the grant for the
  current hash and the deployment switch; without both, the action becomes an
  A2a proposal (a worklist item or a card for a clinician to confirm).
- **At commit:** the commit point re-checks the RM class of every entry in the
  composition against the policy, so a template that differs from what the
  load saw cannot carry an `INSTRUCTION` through.

### 10.4 Never allowed

The engine refuses each of these with a typed refusal, whatever the
configuration:

1. an unattended order, cancellation, discharge or dose change: an unattended
   commit of an `INSTRUCTION` or an `ACTION`;
2. a commit under another person's identity, or under an anonymous or shared
   account where a person triggered it;
3. completing a task by timeout;
4. overwriting, amending or deleting a human-authored entry;
5. a pre-approved grant: a grant set by anyone other than a non-author
   clinical approver of the customer, or shipped with an artefact;
6. hiding an automated output from the explanation endpoint, or defaulting a
   missing input to a value.

A clinician may still commit an `INSTRUCTION` through FerroTASK in one action
under their own identity; what is refused is the unattended commit.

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
  them, `source.label` naming the customer's artefact and version (never
  FerroTASK), `uuid` equal to the decision record id, `overrideReasons` from
  the artefact, `suggestions` only as proposals, `systemActions` only for A1
  actions, and a `links` entry to the explanation (a SMART launch where the
  EPD supports one).
- **Feedback** (`POST {base}/cds-services/{id}/feedback`) records accepted
  and overridden outcomes, with the override reason, into the card's
  decision record.
- **Trust:** each CDS client is configured with its JWT issuer and key set,
  and every call's bearer JWT is checked as §Trusting CDS Clients sets out.

### 11.3 Acting for the user, and EHDS Art 8

The worklist, the explanation and every CDS Hooks evaluation run on behalf of
the user, under that user's access. "The fact that a natural person has
restricted access … shall not be visible to healthcare providers" (EHDS
Art 8). **Our own design** for meeting it:

- The caller's token (a SMART token for the API; the hook's
  `fhirAuthorization` token for CDS Hooks) is exchanged for a CDR token
  (RFC 8693), and every read the evaluation makes uses it. Data the user may
  not see is then absent to the evaluation, and the trace says "not available"
  without saying why (section 6.3).
- A CDS Hooks call with no user token answers no cards and logs the refusal:
  FerroTASK fails closed and never evaluates with a service identity.
- The worklist shows an item only when the user's CDR token can read the
  item's EHR; an item that fails the check is left out silently, and no count
  or page size reveals it. A timer-driven evaluation with no user writes a
  worklist item only, and the item's output is evaluated again under the
  user's access when the user opens it.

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
the fields NEN 7513 asks for (who, which patient, what action, when, from
where). Request logs carry the route template and never a body.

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
- queues, failed commit points with the CDR's error body, timers overdue and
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
remains (owner call OC2). The fallback keeps the engine able to adopt the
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

- **Art 22** is respected by design: outputs are proposals until a person
  acts, A2b is off by default and per-artefact, and the never-list refuses
  the rest (section 10).
- **Art 25:** FerroTASK reads only the paths an artefact binds, keeps no
  clinical value in its store by default, and logs no clinical payload.
- **Art 15(1)(h):** the explanation endpoint (section 11.4).
- **Art 35:** the deploying organisation runs the DPIA; FerroTASK ships a DPIA
  input pack (data flows, categories, roles, retention, safeguards).
- **Art 28:** where Cadasto hosts FerroTASK it is a processor (owner call
  OC7).

### 13.6 CRA and the Dutch standards

The CRA applies while FerroTASK is not a medical device (CRA Art 2(2)(a)).
BUSL-1.1 is not free and open-source software in the CRA's sense, so Cadasto
is the manufacturer of every release. FerroTASK is a default-category product
(self-assessment, module A). It adopts FerroBRIDGE's CRA lane unchanged
(section 17) and adds the support-period statement (Art 13(8)), the Annex VII
technical documentation and the Annex V declaration by 11 December 2027;
**decision:** the support period follows the family's policy, at least five
years of security fixes after each release, shipped in the newest release
only (Art 13(10)), with the end month printed in each release's notes (Art
13(19)), as FerroBRIDGE's `SECURITY.md` states it;
Art 14 reporting has applied since 11 September 2026. NEN 7510, 7512 and 7513
bind the hospital (Besluit elektronische gegevensverwerking door
zorgaanbieders); FerroTASK supports them through the access record of section
11.5 and verified TLS on every connection.

## 14. Examples and conformance corpora

Owner decision 7 (2026-12-09): examples ship for development, testing and
demonstration only, never for production. Each corpus is vendored verbatim by
a committed `scripts/vendor/<corpus>.sh`, with a `PROVENANCE.md` recording its
source, commit, licence statements and the "not for clinical use" status. The
server binary carries no example; only the testkit loads them.

| Corpus | Pin | Licence | Use |
|---|---|---|---|
| `openEHR/gdl-guideline-models` | `f11cfd534d6fb4bd5def85b0c96d6ed17a5defe0` | Apache-2.0; README: "demonstration purposes only and should NOT be used to make medical decisions" | the main GDL2 corpus: 1150 guidelines, 694 `*.test.yml`, 88 fixtures, archetypes and OPTs |
| `bjornna/gdl2` test resources (the preserved Cambio GDL2 interpreter) | `139ce841b15cd9547737dc203ded3d2cf50cea2f` | Apache-2.0 | 29 language-feature cases |
| `openEHR/specifications-CDS`, `docs/GDL2/` | `99f5bb10` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the GDL2 text oracle and its four examples |
| `openEHR/specifications-PROC`, `docs/` | `4b367a8` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the TP text oracle, the class tables for the diff test, the process examples |
| `openEHR/specifications-LANG` and `openEHR/openEHR-antlr4` | `46406fe5`, `767ce213` | CC BY-ND 3.0; Apache-2.0 | the EL text and grammar |
| `openEHR/specifications-ITS-REST` | `24058992` | CC BY-ND 3.0 | the CDR wire, as FerroBRIDGE vendors it |
| `openEHR/adl-archetypes`, `Example/openEHR/task_planning/` and `ADL2-reference/validity/templates/openehr-TASK_PLANNING-*` | `093c77ea` | unclear: no licence in the repository | vendored only after owner call OC6 |
| `openEHR/TP-examples` | `74a458e8` | CC BY-SA 3.0 | scenario input; its JSON does not conform to the TP model (upstream report 13), so FerroTASK writes its own TP cases from these scenarios and never edits the vendored files |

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
| `crates/ferrotask-tp` | the TP `definition` and `history` models, canonical JSON reading, the diff test against the class tables | hand-written |
| `crates/ferrotask-gdl2` | the GDL2 model, the JSON reader, the expression grammar of section 5.2, validation and the compiled program | hand-written |
| `crates/ferrotask-engine` | the core with no I/O: the GDL2 evaluator, the TP materialiser and executor, the `ElBuilder` FerroTASK gives `openehr-lang` and the expression tree it builds, the transition table, the automation policy, decision records as values, and the port traits (CDR, terminology, clock) | hand-written |
| `crates/ferrotask-store` | the PostgreSQL 19 store: migrations, artefacts, approvals, grants, instances, transitions, durable timers, history with its hash chain, commit points | hand-written |
| `crates/ferrotask-cdr` | the CDR port's ITS-REST adapter over `openehr-its` `rest-client`, the AQL compilation of bindings into `openehr-query` trees, composition building through `openehr-sdt`, the change-feed reader and the AQL poller, commit points with reconciliation | hand-written |
| `crates/ferrotask-cds-hooks` | CDS Hooks 2.0.1 discovery, request, response, card and feedback types and the service surface | hand-written |
| `crates/ferrotask-operator-api` | the operator documents as serde types, shared by the server and the console | hand-written |
| `app/ferrotask-server` | the binary `ferrotask`: `serve`, `config check`, `healthcheck`, `artefact check`, `migrate`; the REST API, CDS Hooks, the scheduler, the SMART resource server, the audit lane, on the family crates of section 24 | hand-written |
| `app/ferrotask-console` | the operator console of section 12 | hand-written |
| `tools/ferrotask-testkit` | the fixture CDR adapter, the corpus runners, the clock sidecars, containers (PostgreSQL 19 and the reference CDR, each image by digest) behind an end-to-end gate | test support |
| `docs/specs/` | the vendored corpora of section 14 | vendored |

No crate is generated. The engine core depends on no async runtime, database
client or HTTP crate; a boundary test holds that. The family crates FerroTASK
takes are listed in section 24.

## 16. Verification

- **Unit and property tests** per crate. The transition table is tested
  exhaustively: every state and verb pair, allowed or refused. GDL2 evaluation
  is property-tested for determinism (the same inputs in any read order give
  the same trace).
- **The model diff tests** of section 4.1.
- **The corpus pass lists** of section 14: GDL2 guidelines, the GDL2
  interpreter's language cases, the EL examples, and FerroTASK's own TP cases.
- **The automation policy** has one negative test per never-list item, at
  load and at commit, and tests for A2b with and without the grant and the
  switch.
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
    B --> D["v0.0.4<br/>CDR round trip:<br/>ITS-REST port, AQL bindings,<br/>commit points, change feed"]
    C --> D
    D --> E["v0.0.5<br/>CDS Hooks and worklist:<br/>REST API, SMART, cards,<br/>feedback, explanations, audit"]
    E --> F["v0.0.6<br/>operator console"]
    F --> G["v0.1.0<br/>first stable release"]
```

- **v0.0.1, the foundation.** The working discipline, the CI tier without
  Rust and the README (in flight), this record, then the Cargo workspace with
  every lint, the vendor scripts and `PROVENANCE.md` files with their
  `docs/VERSIONS.md` rows, the store's first migrations with verified TLS,
  the server shape on the `ferrohealth-*` crates (`serve`, `config check`,
  `healthcheck`), the testkit skeleton, and the release lane (Dockerfile,
  compose, release workflows, the CRA documents).
- **v0.0.2, GDL2 evaluation.** The GDL2 model and JSON reader with the diff
  test, the expression grammar, compile at load, the evaluator with the
  semantics of section 6, the terminology port with `$subsumes`, decision
  records, `ferrotask artefact check`, and the corpus pass list with its
  badge.
- **v0.0.3, TP execution.** The TP model with the diff test, TP conditions
  through `openehr-lang`'s EL with FerroTASK's builder, materialisation and
  activation, the transition table,
  groups and their aggregate state, waits, events and durable timers, resume,
  the automation policy at load, run time and commit, and FerroTASK's own TP
  cases.
- **v0.0.4, the CDR round trip.** The ITS-REST adapter, AQL compilation of
  bindings and stored queries, commit points with reconciliation, identity on
  every call with token exchange, the change-feed reader and the AQL poller,
  end-to-end tests against the reference CDR.
- **v0.0.5, CDS Hooks and the worklist.** The REST API with its OpenAPI
  document, the SMART resource server, CDS Hooks discovery, services, cards
  and feedback, the worklist under the user's access, the explanation
  endpoint, and the `ehds-logging` and ATNA lane.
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
| TP and GDL2 models | hand-written with a diff test against the class tables | no official machine-readable source (4.1) | the archie PROC BMM; an XMI reader |
| RM | the published `openehr-*` crates, RM 1.1.0 | family rule; RM 1.1.0 is released (4.2) | a local RM model |
| TP serialisation | canonical JSON applied to the TP classes | no specification defines one: our own design (4.3) | an invented format |
| TP conditions | EL through `openehr-lang`'s parser and FerroTASK's `ElBuilder`; missing pieces upstream | TP §5.2 names EL; the family reuse rule (5.1, 24) | BEL; an ANTLR runtime; a `ferrotask-el` crate |
| Family crates | reuse every published family crate that covers a need, never a local copy | the owner's reuse rule (24) | local models, clients or parsers |
| Corpus dialects | `fired()`, `gdl_version 2.1` and `bindings`/`elements` as documented extensions, read and never written | the corpus uses them widely; GDL2 silent or self-contradictory: our own design (6.7) | refusing them; writing them |
| Value snapshots | off by default, a per-deployment opt-in | GDPR Art 25(2): our own design (8.4) | always on; forbidden |
| Retention | configurable; default three years, never shorter | EHDS Art 9(2); GDPR Art 5(1)(e) (8.1) | unbounded history |
| Crates.io | the reusable library crates published as the family does | family practice (15) | publishing nothing |
| CRA support period | the family policy: five years after each release, fixes in the newest release | CRA Art 13(8), (10), (19) (13.6) | a FerroTASK-only period |
| FHIR exposure | through FerroBRIDGE later, never in FerroTASK | the family split of products (23) | FHIR resources in FerroTASK |
| Decision Language | not implemented; decision logic in GDL2 | DL PAUSED, execution model TBD (5.3) | an own language under DL's name |
| GDL2 grammar | our own, from the text and the corpus | the normative link is a 404 (5.2) | the GDL1 JavaCC file; the gdl-tools file |
| GDL2 semantics | one pass by priority descending, gt-code tie-break, Kleene logic, absent never defaulted, explicit guideline sets, injected clock | GDL2 silent: our own design (6) | Drools-style forward chaining; hash order |
| Maths | binary64 with a pure-Rust `libm` | identical results on every target (6.6) | the platform maths library |
| Terminology | `$subsumes` on the terminology server | the family terminology rule (5.4) | an embedded code system |
| Plan storage | FerroTASK's store, never the CDR | RM 1.1.0 has no `WORK_PLAN`; TP §8.3 (7.1) | TP compositions in the CDR |
| Transition table | Figure 13 as a closed table, its names as API verbs | the only place the transitions exist (7.3) | an own vocabulary |
| Timeout | abandons, never completes; global timeout required at deployment | TP §6.9.5; never-list (7.3, 7.5) | a default timeout; completion by timeout |
| Dispatch | hand-off to worklist, external request with callback, system request to configured systems with `cdr.aql` and `gdl2.evaluate` built in | TP §7.2 TBD: our own design (7.6) | |
| Store | PostgreSQL 19, verified TLS, `sqlx` | family line and TLS rule (8) | an embedded store |
| Timers | claim, effect and mark in one transaction with `SKIP LOCKED` | exactly-once effect across replicas and restarts (8.3) | an in-memory scheduler |
| History | append-only, hash-chained; one record serves audit, decision record and TP history | TP §10.1 permits history in the application (8.4) | separate audit and history stores |
| Input digests | HMAC-SHA-256 with a deployment key | a plain digest of a low-entropy value is reversible (8.4) | plain SHA-256; stored values by default |
| CDR access | one port; ITS-REST adapter; fixture adapter in the testkit | testability without a server (9.1) | direct client calls from the core |
| Change detection | the reference CDR's change feed as an extension, AQL polling as the baseline | ITS-REST has no feed (9.3) | polling only; feed only |
| Commit idempotence | intent with a deterministic key in `workflow_id`, reconciled by AQL | ITS-REST has no idempotency key (9.4) | blind retry |
| Identity | token exchange (RFC 8693) for people; FerroTASK's software party for A2b | EHDS Annex II §3.2; never-list (9.5) | a shared service account |
| Automation | owner decision 9, classified by RM class and trigger, checked at load, run time and commit | GDPR Art 22(4), MDR Rules 11 and 22, TP "always advisory" (10) | configuration flags without engine checks |
| API | own REST API plus CDS Hooks 2.0.1 with Feedback | no openEHR API exists (11) | FHIR `PlanDefinition/$apply` in FerroTASK |
| Art 8 | evaluate under the user's exchanged token; fail closed without one | EHDS Art 8 (11.3) | evaluating with a service identity |
| Console | FerroUI, server-drawn, no patient data | owner decision 8; EHDS Annex I and Recital 25 (12) | a clinical viewer |
| Examples | vendored verbatim, never in the binary, judged against the text | owner decision 7 (14) | treating Cambio's outputs as the oracle |

## 20. Open questions

Each becomes a tracker issue, settled by the work of its milestone.

- **Q1. Loading ADL2 `TASK_PLANNING` archetypes and templates.** TP §4.5
  expects definitions as archetypes and templates of the TP classes, and the
  only examples are ADL2 (`adl-archetypes` `093c77e`). The `openehr-*` crates
  model no TP class; reading them needs an ADL2 parser over a TP class model,
  which `openehr-adl`'s ADL2 parser and flattener give for the syntax.
  Settled in v0.0.3, after OC6.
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

Each becomes an `upstream-report` issue on FerroTASK's tracker with what the
specification says, what FerroTASK does and the resolution an upstream would
need, and is drafted for the upstream's own tracker. Posting upstream follows
the family rule: re-checked against the current text, de-duplicated, verified
by a second reader, and posted only with the owner's approval.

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
14. **T1, TP:** `CHOICE_GROUP.override_type = prohibited` conflicts with "the
    human (or other) performer always knows best" and "Tasks posted to be done
    by the system are always advisory" (§4 Adaptive Modification).
15. **T2, TP:** a `DISPATCHABLE_TASK` with `wait = False` is "automatically
    advanced to completed" on dispatch (§6.9.5), which records work as done
    with no confirmation that it happened, against §4.6.3's statement that
    task states rely "entirely" on input from performers.
16. **EL:** the precedence table (LANG EL §Precedence and Parentheses, with
    the operator tables of §Primitive Operators) puts `or` above `xor`; the
    grammar it includes as its normative syntax binds `xor` tighter than
    `or` at `3494da94` (the `elBooleanExpr` alternatives in that order) and
    puts them on one level at `767ce213` (`elOrBinop`). `openehr-lang`
    follows the table.

## 22. Owner calls

The amendment of 2026-12-09 decided seven of the thirteen calls as
FerroTASK's own design, each recorded where it applies: OC4 and OC5, the
corpus dialects (section 6.7); OC9, value snapshots (section 8.4); OC10,
publishing crates (section 15); OC11, the CRA support period (section 13.6);
OC12, history retention (section 8.1); OC13, FHIR exposure (section 23). The
calls below remain the owner's; their numbers are kept so earlier references
stay valid.

- **OC1. The intended purpose and the qualification rationale.** Sign-off of
  the wording in section 13.1 and a written qualification rationale against
  MDCG 2019-11 rev.1 Figure 1 by a regulatory professional, and whether to ask
  the IGJ for a view.
- **OC2. EHDS scope of the engine.** Whether the engine API "intermediates"
  priority-category data (Art 2(2)(k)), and whether to declare FerroTASK an
  EHR system ahead of time with the family's `eehrxf` and `ehds-logging`
  components.
- **OC3. EHDS Art 8 per Member State.** The restriction handling of section
  11.3 checked against the Member State rules, starting with the Netherlands.
- **OC6. The TP example archetypes.** Whether to vendor `openEHR/adl-archetypes`
  TP material before its licence is confirmed (the owner's examples ruling
  says only once confirmed), and asking openEHR to state it.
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
| `ferrohealth-smart` | FerroSMART | the SMART App Launch 2.x resource server, JWT checks for CDS clients, and the RFC 8693 onward exchange of section 9.5 |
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

### 24.5 What goes upstream

Each gap below is an issue on the crate's owning repository, filed with the
backlog of section 18, and no FerroTASK copy stands in for it:

- `openehr-lang`: a public entry point for a general EL expression; the move
  to the openEHR-antlr4 grammar at `767ce213`; decision tables, the `matches`
  leaf and the quantifiers; a type checker; an evaluator.
