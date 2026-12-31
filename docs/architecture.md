<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Architecture

FerroTASK is a generic engine that runs the work plans and decision modules
the deploying organisation authors, against an openEHR CDR it reaches over
the openEHR ITS-REST API, with a server and a console. The work
plans follow FerroHEALTH's Task Planning 2.0.0 draft
(`docs/drafts/proc/openehr_proc.adoc`) and the decision modules its CDS
3.0.0 draft (`docs/drafts/cds/openehr_cds.adoc`): the two drafts are the
design FerroTASK executes (owner decision of 2026-12-10). This document is
the design of record. Its sources are:

- the PROC 2.0.0 and CDS 3.0.0 drafts, and the openEHR LANG, BASE, RM, AQL
  and ITS-REST specifications they build on;
- HL7 CDS Hooks 2.0.1;
- the EU texts that frame a health product (MDR, AI Act, EHDS, GDPR, CRA),
  with the Commission's guidance on them;
- the prior art, and the setup the family products share.

Every decision below names its ground. Where a specification is silent, the
decision is labelled "no specification governs this: FerroTASK's own design". Where a
specification contradicts itself or another source, the contradiction is
filed as an upstream report (section 21). The official sources
lead: where this document adds what no source asks for, or disagrees with
one, the source wins and this document changes.

Section 18 gives the build order. A part this document describes that has
not been built names the open issue that builds it.

## 0. Contents

1. The picture
2. What FerroTASK implements, and the status of each text
3. Pinned versions
4. The models
5. Expressions
6. Decision module evaluation
7. Task Planning execution
8. The execution store
9. The CDR
10. The automation policy
11. The API surface
12. The console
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
        OPS["Operator, author"]
    end
    subgraph task["FerroTASK"]
        API["REST API<br/>artefacts, approvals, instances,<br/>worklist, explanations"]
        HOOKS["CDS Hooks 2.0.1<br/>discovery, services, feedback"]
        CORE["Engine core, no I/O<br/>CDS 3.0.0 evaluator, PROC 2.0.0 executor,<br/>automation policy"]
        LANG["openehr-lang<br/>EL parser, type checker<br/>and evaluator"]
        MODELS["openehr-proc, openehr-cds<br/>the drafts' generated models"]
        SCHED["Scheduler<br/>durable timers, change events"]
        PORT["CDR port<br/>reads, AQL, commits"]
        STORE[("Execution store<br/>PostgreSQL 18 or 19")]
        CONSOLE["Console<br/>definitions and operations<br/>FerroUI, no patient data"]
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
    CONSOLE -->|"operator API, definitions"| API
    API --> CORE
    HOOKS --> CORE
    SCHED --> CORE
    CORE -->|"conditions and module expressions"| LANG
    CORE -->|"artefact models"| MODELS
    CORE --> PORT
    CORE <--> STORE
    SCHED <--> STORE
    PORT -->|"AQL, composition reads,<br/>contributions"| CDR
    CDR -->|"change feed or AQL poll"| SCHED
    CORE -->|"$validate-code, $subsumes"| TERM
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
| Task Planning 2.0.0, FerroHEALTH draft (`docs/drafts/proc/`) | FerroHEALTH draft, written because PROC Release-1.7.0 is RETIRED and its development line PAUSED (SPECPROC-56) | the design FerroTASK executes, sections 4, 5 and 7 |
| Decision Language (DL), PROC | PAUSED; execution model "TBD" | not implemented; the Task Planning draft leaves it out and calls CDS decision modules, section 5.3 |
| TP Visual Modelling Language (TP-VML), PROC | PAUSED | not adopted; the console draws the PROC draft's own notation (its appendix "Visual notation"); no interchange format is taken |
| Expression Language (EL), LANG development | DEVELOPMENT | the language of TP conditions, parsed by the EL parser of the family's `openehr-lang` crate, section 5.1 |
| CDS 3.0.0, FerroHEALTH draft (`docs/drafts/cds/`) | FerroHEALTH draft | decision modules, their data requirements and their evaluation, sections 5, 6 and 9 |
| GDL2, CDS Release 2.0.1 | STABLE | not implemented; decision modules follow the CDS 3.0.0 draft (owner decision of 2026-12-10) |
| ITS-REST 1.1.0 | EHR, Query, Definition, System STABLE | the CDR wire, through the published `openehr-its` client, section 9 |
| HL7 CDS Hooks 2.0.1 | STU 2 Release 2 | the decision-time push to the EPD, section 11.2 |

### 2.1 Task Planning: the 2.0.0 draft

PROC Release-1.7.0 carries the status RETIRED on all five of its documents,
and its development line carries PAUSED. By the owner decision of
2026-12-10 FerroTASK does not implement it: FerroHEALTH writes its own Task
Planning 2.0.0 draft (`docs/drafts/proc/`), which FerroTASK implements,
beside the CDS 3.0.0 draft (`docs/drafts/cds/`). The store's history and
execution records are the draft model's. The weekly republication watcher
(`scripts/watch/tp-republication.sh`) reads the PROC tags, the licence
statements and the licensing consultation, and files an issue for each
signal, so a republished openEHR text is weighed against the draft by the
owner.

### 2.2 The two specification licences

The `LICENSE` files of `openEHR/specifications-PROC`, `-CDS`, `-LANG`,
`-BASE`, `-RM` and `-QUERY` say CC BY-SA 3.0, and the `LICENSE` file of
`openEHR/specifications-ITS-REST` is the Apache License 2.0. Every rendered
document, the ITS-REST OpenAPI documents' `info.license` and the governance
page say CC BY-ND 3.0 for specifications (<https://openehr.org/governance/>,
"What's covered"). The governance page puts "computable artefacts" (UML,
XSD, JSON, BMM) under CC BY-SA. FerroTASK records both statements in each
`PROVENANCE.md` and treats the stricter one, CC BY-ND, as governing the text.
The upstream report is #110.

## 3. Pinned versions

`docs/VERSIONS.md` holds every pin; this table records the ground. A
corpus is pinned by commit, and no moving tag or `latest` URL is used.

| Component | Pin | Ground |
|---|---|---|
| Task Planning | FerroHEALTH's PROC 2.0.0 draft at the commit of `docs/drafts/proc/`, with its computable form `openehr_proc_2.0.0-draft.bmm.json`; it pins the BASE, RM, LANG and CDS versions it builds on in its "Base versions" | the design of record for execution; section 2.1 |
| Decision support | FerroHEALTH's CDS 3.0.0 draft at the commit of `docs/drafts/cds/`, with its computable form | the design of record for decision modules; GDL2 Release-2.0.1 is not implemented |
| Expression Language (LANG) | development, `openEHR/specifications-LANG` at `46406fe57c606aba7c0c7a9fd60a31bc7749c175`; EL DEVELOPMENT | Task Planning conditions are EL text (the PROC draft's "The expression profile"); no released EL text exists (LANG Release-1.0.0 predates EL) |
| EL grammar | the grammar `openehr-lang` vendors and parses: `openEHR/openEHR-antlr4` `reader_common/src/main/antlr/{ElParser,ElLexer}.g4` with their imports, at `767ce2137eef5fbf4e74251280244a831c2c874c` (2026-10-09), parsed by `openehr-lang` `0.19.0`, the version FerroTASK pins; FerroTASK records the pin and keeps no second copy (the family reuse rule); Apache-2.0 | the grammar EL Appendix A names; its published include path is wrong (upstream report #106); FerroTASK takes the pin of the crate that parses it, section 24 |
| BASE | Release-1.2.0 (STABLE), `openEHR/specifications-BASE` tag `Release-1.2.0` at `fba868df1fad9fe15ae0483f3e3ac1c3fa94d735` | the foundation types both drafts use (`Iso8601_*`, `Hash`, `List`, `Interval`, `AUTHORED_RESOURCE`); the drafts' "Base versions" name what they take from the development line |
| RM | 1.1.0, the released generation, through the `v1_1` module of the published `openehr-rm` crate | the generation FerroTASK commits and reads; the drafts build on RM 1.2.0, and the reference CDR emits RM 1.1.0 and 1.2.0 side by side and defaults to 1.2.0 (Q15, answered for RM 1.1.0 in section 20) |
| AQL (QUERY) | Release-1.1.0 (STABLE), `openEHR/specifications-QUERY` tag `Release-1.1.0` at `b03c48000d17eeae1e4f8868bfba3dfb59df8b3f` | the query language data requirements compile to, and of stored queries |
| ITS-REST | Release-1.1.0, `openEHR/specifications-ITS-REST` at `24058992d5fa96e8dfbd855d9c133f328387fc09` | the family's CDR wire; the published `openehr-its` `rest-client` is generated from it |
| HL7 CDS Hooks | 2.0.1 (STU 2 Release 2), <https://cds-hooks.hl7.org/2.0.1/> | the standard decision-time integration an EPD already speaks; the CDS draft renders its cards to it (master09, "Card rendering to CDS Hooks") |
| SMART App Launch | 2.2.0 (STU 2.2), <https://hl7.org/fhir/smart-app-launch/STU2.2/>, through `ferrohealth-smart` | the family's resource-server crate, which FerroSMART builds to that release |
| PostgreSQL | 18 and 19 | the family's database lines: 19 the default, 18 the oldest the store runs on, refused below at connect and migrate |
| Rust toolchain | as `docs/VERSIONS.md` pins it (1.100.1, MSRV 1.99, edition 2024) | the family toolchain rule |
| FerroUI | `@ferrohealth/ui`, pinned exactly | the family's console components, section 12 |
| Family crates | as `docs/VERSIONS.md` pins them | section 24 |
| Post-quantum algorithms | X25519MLKEM768 (RFC 10024) for every TLS 1.3 key exchange; ML-DSA-65+Ed25519, RFC 9980 algorithm ID 30, for FerroTASK's OpenPGP signatures through `ferrohealth-openpgp-pq`, pinned exactly; ML-DSA-44, ML-DSA-65 and ML-DSA-87 (RFC 9964 §5) for JOSE through `ferrohealth-smart` | owner decision 17 and the family's choices, section 26 |

## 4. The models

### 4.1 Task Planning and CDS: generated from the drafts' computable forms

**Decision (owner, 2026-12-10):** the Task Planning and CDS models are
FerroHEALTH's PROC 2.0.0 and CDS 3.0.0 drafts, each with its computable
form beside it: a P_BMM 2.4 schema (`openehr_proc_2.0.0-draft.bmm.json`,
and the CDS draft's) derived from the draft's class and enumeration tables.
`tools/ferrotask-draft-bmm` generates both schemas from those tables, and
`scripts/checks/draft-bmm.sh` refuses a schema that drifts from its text,
so the two never disagree. openEHR publishes no PROC or CDS BMM of its own.

FerroEHR's `tools/openehr-codegen`, the generator of every `openehr-*`
crate, emits the schemas as the `draft::proc_2_0` module of `openehr-proc`
and the `draft::cds_3_0` module of `openehr-cds`, each behind its crate's
`draft` feature, with the generated-file banner, the drift check and
byte-determinism. FerroTASK takes both from crates.io at the pins of
`docs/VERSIONS.md`. A generated type that is wrong or missing is fixed in
the draft's table or in FerroEHR's emitter, never by a type of FerroTASK's
own.

**The execution records are the draft's.** The draft defines the execution
model (`WORK_PLAN_EXECUTION`, `TASK_PLAN_EXECUTION`, `ITEM_EXECUTION` and
its subclasses, `PROPOSAL`, `HOLD`) and the history model, so FerroTASK
keeps no materialised model of its own: an execution names definition items
by id and copies nothing of the definition (the draft's "Phases").

### 4.2 The openEHR RM: the published crates

The RM types, the canonical JSON codec, the OPT models, the ITS-REST
client, AQL, the template formats, ADL2 and the Expression Language come from
FerroEHR's published `openehr-*` crates, as in FerroBRIDGE. Section 24 lists
each one and what FerroTASK takes from it. Nothing in FerroTASK re-models a
class those crates define; a missing feature is an issue on the crates'
owning repository (the family's shared-crate rule).

### 4.3 The serialised forms FerroTASK reads

- **Task Planning definitions** are read as canonical JSON onto the
  generated `draft::proc_2_0` model, the draft's "Serialisation":
  `ferrotask_tp::read` reads a `WORK_PLAN` or a `TASK_DEFINITION`, and
  `ferrotask_tp::rules` checks the definition rules of the draft's
  Conformance chapter, each refusal naming its rule, its invariant and its
  JSON pointer. `ferrotask_tp::library` holds the loaded versions, each
  immutable and keyed by the SHA-256 of its content.
- **Task Planning archetypes and templates:** ADL2
  archetypes and templates of the draft's definition classes go into a
  definition library, an `openehr-adl` `ArchetypeRepository`, each
  validated against the RM extended by the draft's class table and each
  template compiled to its OPT2 (`ferrotask_tp::template`). The
  definition itself stays the canonical-JSON instance above. A definition
  whose `archetype_details.template_id` names a template is checked against
  that template's OPT2 by `openehr-adl`'s instance check (the draft's rule
  D7), and every finding refuses it with its JSON pointer; a template that
  is not loaded refuses it too. FerroTASK writes no ADL parser, validator,
  flattener or instance checker (section 24.5). FerroTASK's own example
  archetypes and templates are its own content under BUSL-1.1.
- **CDS decision modules** are read as canonical JSON onto the generated
  `draft::cds_3_0` model (section 6.8).
- **Unknown members are refused.** A member the model does not define is a
  load error with its JSON path, in every format, under the strictness rule
  of `.claude/rules/spec-adherence.md`, with no exception.

## 5. Expressions

### 5.1 Task Planning conditions: the Expression Language

The Task Planning draft keeps every condition and selector as EL text:
`CONTEXT_EXPRESSION.expression` and its `BOOLEAN_CONTEXT_EXPRESSION`
subtype, used by `START_SPEC.preconditions`, `EXIT_SPEC.condition`,
`CHOICE_BRANCH.condition` and `value_constraint`, `CHOICE_GROUP.selector`,
`REPEAT_SPEC.until_condition` and `instances`, `STATE_TRIGGER`, and a
discretionary item's `applicability`. Both drafts restrict EL to one
profile (the PROC draft's "The expression profile", the CDS draft's
expression chapter): no procedures, assignments or agent calls, every
expression type-checked at load, and an outcome classified as true, false,
absent-driven or unknown, so each place a condition is read says where each
leads (section 7.4).

**Decision:** TP conditions are parsed, type-checked and evaluated by
the family's `openehr-lang` crate (FerroEHR), and FerroTASK has no EL
parser, tree, type checker or evaluator of its own. Ground: the family rule
that a published crate is reused and never duplicated. `openehr-lang`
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
At load it walks the tree for the automation policy: every `Feature` with no
scoper and no arguments, other than a name a `Quantified` node binds, and
every `BoundVariable` is a free variable. Each is resolved against the
plan's context variables and classified as patient-derived or workflow
(section 10.1). A production the parser does not realise is a typed refusal
(`ElError::Unsupported`), and FerroTASK refuses an artefact that meets one.

What FerroTASK reuses and what it writes. None of the reused pieces is a
specification defect.

| Piece | Where it lives |
|---|---|
| Lexing and parsing every `elExpression`, operator precedence from the grammar (the tables patched to it, #114), literals as Foundation Types, decision tables, the `matches` leaf and the quantifiers, into `ast::Expr` | reused: `openehr-lang` (`v1_1::el::ast`, `v1_1::lexer`) |
| Type checking an `ast::Expr` against a caller's type environment | reused: `openehr-lang` (`v1_1::el::check`, `v1_1::el::types::TypeEnv`) |
| Evaluating an `ast::Expr` against a caller's value environment | reused: `openehr-lang` (`v1_1::el::eval`, `v1_1::el::value::ValueEnv`) |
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
the text is patched to it (the upstream reports #114, #232 to #240, #287
to #291 and #299 to #301). Where both are silent, FerroTASK adopts the
decision `openehr-lang` implements, each recorded once in its `errata`
issue: the decided silences of FerroEHR #7362, #7373, #7377, #7381 and
#7383, from the nesting bound to the three-valued logic. The numbers
follow BASE `foundation_types`: `Integer` and `Real` are 32-bit,
`Integer64` and `Double` 64-bit.

**The subset.** `openehr-lang` publishes all three functions with the
grammar's precedence and the BASE number sizes. FerroTASK checks every
expression through it in its `expression` module and evaluates through its
`condition` module, so the EL subset FerroTASK runs is the one
`openehr-lang` realises under the drafts' expression profile.

EL is DEVELOPMENT and its object model, the BMM3 expression package, is
PAUSED. FerroTASK records the `openehr-lang` version it parses with, and a
change upstream is a new, recorded pin.

**Typing.** A context variable is typed by its declaration in the
definition, a BASE foundation type or an RM `DATA_VALUE` type, and a
populating call's result is checked against it. `ferrotask_engine::expression`
is the one check both loaders call: `openehr-lang`'s parse and type check
in the caller's scope with `DECISION_CONTEXT` and the RM 1.2 features
behind it, and the profile, name, shadow, temporal, quantity and interval
refusals of the CDS draft, each with its byte offset. An expression that
does not type-check refuses the definition or the module, and FerroTASK
never runs an expression it has not type-checked. The type environment is
FerroTASK's own design.

### 5.2 Decision module expressions

Decision module expressions follow the CDS 3.0.0 draft's expression chapter
(`docs/drafts/cds/master04-expressions.adoc`) and go through the same
`expression` check as plan conditions (section 5.1). FerroTASK reads no
GDL2 2.0.1 guideline (owner decision of 2026-12-10).

### 5.3 The Decision Language is not implemented

**Decision:** FerroTASK does not implement the Decision Language. Ground: DL is
PAUSED, its execution model is "TBD" (DL §2.2), its output section is "TBD"
(§3.10), its requirements are "only very rough for now" (§2.1), and it has no
grammar, only an abstract syntax. An implementation would be FerroTASK's own
language wearing DL's name. The Task Planning draft leaves DL out ("What PROC 1.7.0
had that this draft leaves out"): decision logic lives in CDS 3.0.0
decision modules, which a plan calls through a `DECISION_CALL` from a
`DECISION_TASK` or to populate an `EXTERNAL_VARIABLE` (the draft's
"Decision calls"). If DL is resumed upstream with an execution model,
the decision is reopened.

### 5.4 Terminology

The CDS 3.0.0 draft governs the terminology functions (master07, "The
terminology functions"), and `ferrotask-cds` evaluates them through a port
of its own. FerroTASK reads no GDL2 term binding.

**The functions and their questions.** A module names each code system by
a `CODE_SYSTEM_REF` with its canonical URI, its version and the
`openehr_ids` openEHR data uses for it, and each value set by a
`VALUE_SET_REF` with its canonical or implicit URL and version (master07,
"Terminology references"). A coded value read from the EHR matches a code
system reference by its `defining_code.terminology_id` among those
`openehr_ids`, so the module states its own matching. Each call is one
`Question` to the `TerminologyServer` port: the function, the codes with
their system and pinned version, and for `in_value_set` the value set with
its pinned version.

| Function | Operation (FHIR R4) | `True` for |
|---|---|---|
| `in_value_set(c, vs)` | `ValueSet/$validate-code` | `result` true |
| `subsumes(a, b)` | `CodeSystem/$subsumes`, `codeA` = `a`, `codeB` = `b` | `equivalent`, `subsumes` |
| `subsumed_by(a, b)` | `CodeSystem/$subsumes`, `codeA` = `a`, `codeB` = `b` | `equivalent`, `subsumed-by` |
| `equivalent(a, b)` | `CodeSystem/$subsumes`, both codes in one system | `equivalent` |

**The port.** `TerminologyServer::ask` takes a `Question` and returns an
`Answer`, the truth and the version that answered, or the server's typed
error. It is a CDS port beside the engine's `TerminologyPort`, since
master07 pins a version on every call and the engine port carries none.
A module's own test suites answer it from their `TERMINOLOGY_FIXTURE`s
(master11) through `suite::Fixtures`, and in the server the adapter over
the family's `ferrobridge-term` client answers it (`terminology`). That
adapter reads a `$validate-code` `result` of `false` by master07's "Not a
member" rule, its issues included, and turns every other response into the
server's error.

**Repeat until answered.** An evaluation is a pure function of the module,
the request, the data and the terminology answers (master02, "Execution
model"), so a run of the module never awaits a call. A run that reaches a
question it holds no answer for gives unknown for that call and records
the question. When the run ends, the driver asks every recorded question,
keeps the answers, and runs the module again from the start with them. The
first run that records no question gives the result, and no earlier run's
outcome reaches it. Every round adds at least one answer, and a module
over one subject's data can ask only finitely many questions, so the loop
ends. No specification governs how an evaluation meets an asynchronous
server; this is FerroTASK's own design.

**Outcomes the functions share** (master07):

- a value whose `terminology_id` matches no code system reference gives
  unknown with no call, and the result carries a `terminology_unmatched`
  message naming the identifier;
- `subsumes`, `subsumed_by` and `equivalent` of two codes in different
  systems give unknown with no call;
- a `DV_TEXT` with no `defining_code`, or an absent value, gives absent
  with no call, so a condition over it is not satisfied and a selection
  leaves its row out under the absent element rule (master06);
- a failed call ends the evaluation at once with status `failed` and a
  `terminology_failure` message naming the operation and the reference
  (master10, "Evaluation message codes"). A failure is never read as
  `False`.

Every answer the final run used is a `TERMINOLOGY_ANSWER` of the result,
with the system or value set and the version that answered (master10).

## 6. Decision module evaluation

Decision module evaluation follows FerroHEALTH's CDS 3.0.0 draft
(`docs/drafts/cds/`). `ferrotask-cds` loads a decision module and evaluates
it for one subject at one instant and zone into its `EVALUATION_RESULT`.
FerroTASK evaluates no GDL2 2.0.1 guideline (owner decision of 2026-12-10).
The sections below record how the evaluator meets the draft, and the few
choices the draft leaves open.

### 6.1 One evaluation

The CDS 3.0.0 draft governs this (master02, "Execution model"): one
evaluation reads the request, the data its requirements retrieve and the
terminology answers, and gives one result.

### 6.2 Rule order: one pass by priority

The CDS 3.0.0 draft governs this (master08, "Rule sets").

### 6.2.1 What a rule may read and assign

The CDS 3.0.0 draft governs this (master08, "Rule sets").

### 6.3 Absent and unknown values

The three value states, present, absent and unknown, and every rule over
them are the draft's (master04, "Absent and unknown values"), with the
consequences at each decision point in master02 (applicability), master08
(table cells, hit policies and rule outcomes) and master13 (`A-VALUE`, an
absent or unknown output is never acted on without a person). The
evaluator holds each value as `State::Present`, `State::Absent` or
`State::Unknown` from the retrieve to the result, and decides the left
operand of a logical operator first, reading the right one only when the
left leaves the answer open.

Two readings are FerroTASK's own:

- A list input or a `collect` output that would hold an absent or unknown
  item is unknown as a whole, never a shorter list: an item left out would
  change a count or a sum with no trace (master04 rules 2 and 8).
- A value the CDR withholds from the caller reads as absent, as one it does
  not hold, so a result never reveals an EHDS Art 8 restriction (section
  11.3).

### 6.4 Lists, quantifiers and aggregates

A data requirement of cardinality `many` gives a list of rows in the order
its order keys set, and one of cardinality `one` gives the row its
reduction picks (master06). The retrieve steps 3 to 8 run through
`ferrotask_engine::retrieve::rows`, and every row left out is counted by
reason in an `EXCLUSION_RECORD`. Quantifiers and aggregates over the list
follow master04 rules 7 and 8, and a `collect` table with an aggregation
applies them to the matching rows' output entries (master08).

### 6.5 Chaining across modules

The CDS 3.0.0 draft governs this (master03, "Imports and visibility"): a
module reads another through an import pinned by version and digest. The
imported module runs inside the same evaluation, over the same instant,
data and terminology answers.

### 6.6 Numbers, time and determinism

**Numbers** follow master04, "Numbers". `exp`, `ln`, `log10`, `power`,
`sqrt`, `sin` and `cos` are computed with the pure-Rust `libm`, so a result
is the same bit pattern on every target a release builds for. A result
that overflows, is not finite or divides by zero gives unknown with an
`arithmetic_undefined` message naming the operation.

**Quantities** follow master04, "Quantities": UCUM 2.2 conversion through
the engine's `quantity::convert` over the `ucum` module of FerroBRIDGE's
`ferrobridge-fhirpath`, with a `unit_not_convertible` message where units
do not convert. Multiplying or dividing two quantities is refused at load
(`L-EXPR-QUANTITY`).

**Time** follows master05. The request's instant and IANA zone are admitted
into a `jiff` zoned date-time, the one clock the evaluation reads; the core
has no other source of time. The result records the engine's IANA time
zone database version (`tzdb_version`).

**Determinism.** Two evaluations of the same module over the same request,
data and terminology answers give equal results, apart from the result's
`uid` and the version 5 UUIDs of its emitted items derived from it
(master02, "Execution model"); the suite holds this.

### 6.7 Constructs beyond the text

The CDS 3.0.0 draft leaves three things to the engine, each FerroTASK's own
design:

- how an evaluation meets an asynchronous terminology server: the run is
  repeated until it asks nothing new (5.4);
- the terminology port, a CDS port that carries the pinned versions,
  separate from the engine's `TerminologyPort` (5.4);
- a list that would hold an absent or unknown item is unknown (6.3).

### 6.8 Compile at load

A decision module is read, checked and compiled once, when it is loaded,
by every check of the CDS draft's load refusals (master13, "Load
refusals"); a Task Planning definition is loaded the same way by the PROC
draft's definition rules (section 4.3). `ferrotask_cds::set::ModuleSet::load`
does it with no I/O, from the sources a `LoadContext` hands it:

- the JSON form read onto the generated `draft::cds_3_0` model, an unknown
  member, a wrong shape or an unknown language version refused (master12,
  "JSON form");
- the identifier, lifecycle state and version modifier checked, and a
  `published` module's digest and signature verified under
  `[[keys.artefact_trust]]` (master12, "Digests and signatures");
- every import resolved by its pin and digest, with no cycle, and its
  inputs bound (master03, "Imports and visibility");
- the dependency manifest checked against the templates the CDR serves:
  every operational template pin's digest equal to the OPT the CDR returns
  for its template id (`L-MANIFEST`);
- every expression parsed, held to the profile and type-checked through
  the shared check of section 5.1;
- every data requirement's archetype, element, anchor and target paths
  resolved against the archetype or operational template, ending at a data
  value of a conforming RM type (master06);
- every term code given text in the original language and every language
  the module claims, and every code system and value set reference held to
  master07;
- every table, rule set, output, action and card held to its invariants
  (master08, master09), a card summary under the CDS Hooks limit of 140
  characters, and the automation rules of master03 (section 10.3).

The loaded module keeps its canonical bytes, its resolved imports and every
expression as typed, so an evaluation never parses. The compiled program is
immutable and keyed by the artefact's content hash and the SHA-256 content
hash of every OPT it compiled against. The store keeps the artefact's
canonical bytes and those OPTs by hash (section 8.1), and no compiled form:
a restart or a new replica compiles them again, without the CDR. An approval covers the artefact hash and those OPT
hashes together, and so does an A2b grant (section 10.2), as the CDS draft
binds a grant to the module's digest and the digest of every operational
template pin (master03). The engine reads the CDR's OPT for each template id
at load and at recompile. If its hash differs from the stored one, the
artefact is refused like a retired one until it is compiled against the new
OPT and approved again. FerroTASK's own design: a changed template is a
changed program, so it needs its own approval. An artefact that fails any
check is refused with every failing check, its code and its JSON pointer
(master13); nothing loads with a warning. Ground: the drafts' load rules,
the prior art (Better validates plan templates at deploy; the CQF engine
caches its compiled form keyed by artefact version), and the rule that a
silent partial load is worse than a refusal.

## 7. Task Planning execution

Section 7 executes the PROC 2.0.0 draft
(`docs/drafts/proc/openehr_proc.adoc`) and names its sections.

### 7.1 Where definitions and executions live

Definitions and executions live in FerroTASK's store, never in the CDR. The
EHR holds what the work produces: RM `ENTRY` instances, each with
`ENTRY.workflow_id` naming the task execution that produced it (section
9.4), and an execution names the orders that authorise it in
`WORK_PLAN_EXECUTION.based_on`. Ground: the draft's "Relationship to the
openEHR RM", since the RM has no class that holds a definition or an
execution.
A definition is stored as its canonical form, RFC 8785 over its JSON form with
`authentication` left out (`ferrotask_tp::canonical`, shared with the decision
modules), and its `authentication` beside it. A `published` one loads only
with that form's digest, an approval and a signature verified under
`[[keys.artefact_trust]]` (`L-SIGNATURE-SIGNER`, `L-SIGNATURE-FORM`,
`L-SIGNATURE`); none loads in `rejected` (rule D9), and `create_execution`
refuses one with no approval of its digest (`P-NOT-APPROVED`). The state in
use is the latest `set_lifecycle_state` move, else the description's:
`create_execution`, `replace_execution` and a work plan's deployment admit
`published` and `release_candidate` (the draft's "Execution operations") and
answer `P-DEFINITION` to the rest. A module deploys in `published`, and in
`development` or `release_candidate` for testing only (master03, "Lifecycle";
`R-NOT-CLINICAL`); a `rejected` module is refused (`L-LIFECYCLE-REJECTED`), a
`deprecated` one keeps its deployments and takes no new one (`L-DEPRECATED`).
Evaluation reads it too: a `rejected` module is never evaluated (`R-MODULE`),
a `deprecated` one warns `module_deprecated`. No specification governs a
deployment's states: FerroTASK's own design.

### 7.2 The three phases

A definition version is immutable once loaded (section 4.3). An execution
runs one version for one subject, to its end. Its records are flat and name
one another by `HIER_OBJECT_ID`. A `WORK_PLAN_EXECUTION` names its
definition, manifest and modules by complete identifier and copies nothing
of them (rule E1). Its `TASK_PLAN_EXECUTION`, `GROUP_EXECUTION` and
`TASK_EXECUTION` records are created only when execution reaches their
item (rule E2). `ferrotask_engine::phase` holds the three phases of the
draft's "Phases" as pure functions over the generated records; each returns
the records it creates or changes, with their history events in order.

- **Creation.** `create` is `create_execution` for one subject. It refuses
  a halted, unloaded or unusable definition, a subject of the wrong kind or
  EHR, and a parameter that is unknown, supplied twice, ill-typed or
  missing. It creates the execution in `planned`, with its first event and
  one `RECORD_EVENT` per parameter's `CONTEXT_VALUE`, never the value. Until
  activation, `update_execution` may change the parameters, `based_on`,
  `encounter` and `timeline_origin`, each change recorded.
- **Activation.** `activate` moves a `planned` execution to `active`. It
  keeps a `timeline_origin` set before activation, else the value of
  `WORK_PLAN.timeline_origin`, else the activation time. It creates a task
  plan execution per top-level plan, `active` with its body reached, or
  `planned` while its `start` waits. `reach` creates only what execution
  reaches: a task group that starts reaches its first member when
  sequential and every member when parallel; a group with a `start`, and a
  choice group before its choice, reach none; a repeat reaches its first
  iteration. The size of an execution grows with the work done, never with
  the length of the plan's schedule.
- **Termination.** An execution ends when every top-level plan has ended
  and no hand-off it started is open: `completed` when every top-level
  plan completed (a cancelled plan counts as success, as a cancelled member
  does for a group), otherwise `abandoned` or `failed` as the first plan
  that ended so. This is an engine move recorded with `source` `system`.
  `cancel_execution`, `abandon_execution` and `replace_execution` end it
  too (section 7.3, "Ending an execution").

`ferrotask_store::executor` runs each phase as one transaction over the
stored records: it reads the halts in force (section 25.10), so a halted
definition is neither created nor activated, hands the records to the pure
function, and stores what it returns with its events. Creation stores
each supplied parameter as a `CONTEXT_VALUE`, sealed under the subject's
key for an individual. A discretionary item a performer adds is recorded
by the `RECORD_EVENT` of the group's `added_items` naming that performer, and
its execution is created when the group reaches it: at once in a
parallel group, after the members before it in a sequential one.

**Focus.** Each task execution a reach creates gets its focus and its
patient's EHR when it is created (the draft's "Group subjects", "Patient
focus"): `ferrotask_engine::focus` evaluates `TASK.focus` over the plan
context, asks the CDR for the EHR of a focus that names a person, and
writes both into the item execution and its creation event. A focus whose
EHR the CDR does not resolve creates the task in `planned` and fails it at
once with the coded reason `focus_unresolved`.

### 7.3 The task lifecycle: one closed transition table

The lifecycle is the PROC 2.0.0 draft's ("Task lifecycle"): the nine
states of `TASK_STATE`, the closed Transitions table ("no transition
between task states exists but these"), retry and entered in error. The
section names in this section are the draft's.

**One table.** `ferrotask_engine::lifecycle` encodes the Transitions table
as one table of 29 rows over the generated `TASK_STATE` and
`TASK_TRANSITION` of `openehr_proc::draft::proc_2_0`, `mark_in_error`
written out once per state it leaves. Each row admits only the causes its
"Caused by" column names, as typed values: a performer, a callback
outcome, one of the engine's own moves with the generated outcome it
carries (an `EXIT_OUTCOME`, a `TIMEOUT_OUTCOME`, an `EVALUATION_STATUS`, an
`EXECUTION_STATUS` or a `HOLD`'s outcome verb), or an engine move a
performer confirmed through a `PROPOSAL` (`Cause::Confirmed`). So an exit
with outcome `cancelled` can only cancel, a timeout with outcome `notify`
moves nothing, and a `HOLD` ends only by its own outcome. Every other move
is a typed refusal that names the state, the verb and the cause. Whether a
performer holds the right a row asks for, and whether `start.override`
allows a `start_early`, are checked by the caller before it asks the
table. A group execution takes its state from "Aggregate state" (section
7.4) and moves by `mark_in_error` only.

**The engine's own moves and the never-list** are the draft's ("Engine
moves, confirmation and the never-list"). The table enforces the three rules
a single move can break: no engine `complete` of a task that commits to an
EHR (a non-blocking dispatch's `complete` applies only to a task that
commits nothing), no engine move to `entered_in_error`, and no engine move
of a person's started task except when a `HOLD` ends ("Interruption of
underway work"). The other rules are kept where those acts happen (sections
7.7, 9.4 and 8). A move derived from patient data always waits for a person:
the loader refuses `confirmation = none` on a `START_SPEC`, `EXIT_SPEC`,
`CHOICE_GROUP`, `STATE_TRIGGER` (its own or the one it takes from its spec)
or `DISPATCH_TASK` whose condition, guards or arguments read a
patient-derived variable (PROC 2.0.0 draft, rule D10), so no deployment and
no definition can let such a move run without a person. The only unattended
acts on patient data are the two of section 10.1, each under a grant.

**Proposals and holds.** `ferrotask_engine::moves` holds both records over
the generated `PROPOSAL` and `HOLD`, by the draft's class rules.
`confirm_move` and `reject_move` are refused for a caller who is not a
performer of the target. A confirmation is refused when the table no longer
admits the move in the target's state. Each step returns the `RECORD_EVENT`
of its change, and `ferrotask_store::moves` writes the record and its
history records in the caller's transaction. Every proposal, of any kind, is made through one
store path, which names in `basis` the patient-derived variables the move
reads and in `results` the `uid` of each `EVALUATION_RESULT` they were set
from: the value of the `result_variable` of the decision call that binds
one, when it names one (PROC 2.0.0 draft, `PROPOSAL`).

**Callbacks** move the task by the table's callback causes, and any other
outcome in the task's state is refused: the engine never chains two rows to
reach a state (section 7.6).

**Retry, entered in error and the end of an execution** follow the draft's
"Retry", "Entered in error" and "Ending an execution". The cascade of
`mark_execution_in_error` is the calling performer's act, and each of its
events names that performer. Under `cancel_execution`, `abandon_execution`
and `replace_execution` the table's engine move is `ExecutionEnded`, which
only cancels; a person's started task is held (section 7.8).

### 7.4 Groups, choices and aggregate state

The plan tree is the PROC 2.0.0 draft's: a `TASK_GROUP` with `ordering`
`sequential` or `parallel` and `join` `all`, `any` or `count`, a
`CHOICE_GROUP` of `CHOICE_BRANCH`es, and the tasks of section 7.6. A
group's state follows from its members by "Aggregate state", and a group
moves by `mark_in_error` only (section 7.3). `ferrotask_engine::group`
holds the rules as pure functions over the generated classes; the executor
applies what they return through the lifecycle table. `Inv_sequential_join`
and `Inv_join_count` are checked when a group is read.

**FerroTASK's readings.** Three cells of the aggregate rules name no state
in the draft, and FerroTASK reads them as follows, each marked in the code:

- a sequential group before any member started is `available` while its
  current member is, and `planned` otherwise;
- "every open member is suspended" counts only the members offered or
  started, since a member not yet reached is open and never suspended;
- a join a cancellation made unreachable ends `cancelled`.

The members a group's end closes are cancelled when they have not started;
a person's started member gets a `HOLD` of cause `join`, and a dispatch
waiting for its callback is ended at once ("Interruption of underway
work", section 7.5).

**Choosing a branch** follows the draft's `CHOICE_GROUP` rules by
`choice_kind`, with each condition classified true, false, absent-driven or
unknown ("The expression profile"). A choice derived from patient data is a
`PROPOSAL` of kind `choice` unless the group's `confirmation` is `none`.

**A choice decides once.** The executor records a choice through
`ferrotask_store::scope::choose`: in one transaction it sets the branch on
the group's scope under the scope's row lock and row version, so a second or
concurrent choice is refused, and leaves the unchosen branches' scopes,
which disarms their arms (section 7.5). The history records a
`RECORD_EVENT` that sets the group's `chosen_branch`, with the reason of an
override. FerroTASK's own design for the store mechanics.

**Discretionary items** are admitted by the draft's `DISCRETIONARY_ITEM`
rules (`applicability`, `authorised_roles`, `max_additions`) through
`add_discretionary_item`, and recorded by the `RECORD_EVENT` of the group's
`added_items` with the performer as actor.

### 7.5 Timing, events, scopes and timers

Time and events follow the draft's "Timing and events". Every instant is
computed by the CDS draft's temporal semantics in the execution's
`time_zone`, and compared on the UTC time line; time comes from the clock
port, never the wall clock (section 6). Each work plan execution has a
timeline whose origin is its `timeline_origin`.

**Arming.** A timer, a trigger or a watch is armed when the item that holds
it is reached and disarmed when that item ends. Nothing of an item not yet
reached is armed, so the armed timers of an execution stay bounded by its
open items. A timer fires once; one that fell due while the engine was down
fires on restart and records both the instant it was due and the instant it
fired. Timers are durable rows of the store, claimed by one scheduler at a
time (section 8.3).

**Events.** The draft's events map onto FerroTASK as follows:

| Event | Source in FerroTASK |
|---|---|
| `TIMELINE_EVENT`, `CLOCK_EVENT`, `DURATION_EVENT` | the durable timer table |
| `APPOINTMENT_EVENT` | the durable timer table, at the points of the appointment its expression names. A scheduling system reports them through `notify`: the kind `appointment_set`, `appointment_moved` or `appointment_cancelled`, with the appointment's `OBJECT_REF` and its start and end beside it. Each report is kept in the `appointment` table, and the execution's timers are derived again in the notification's transaction (`ferrotask_store::appointment`); a timer already claimed or fired is left as it is. No scheduling standard is named: FerroTASK's own design over the draft's "when the scheduling system notifies it" (E21) |
| `ITEM_EVENT` | the engine's own transition records |
| `NOTIFICATION_EVENT` | the `notify` operation of the API, from a person or system its `from` admits |
| `STATE_TRIGGER` | CDR change detection (section 9.3) through the watch index of data requirements, re-evaluating the condition |

**Start, exit, timeout and repeat** follow the draft's `START_SPEC`
("Availability"), `EXIT_SPEC`, `TIMEOUT_SPEC`, `REPEAT_SPEC` and
`RELATED_TIMING`. A repeat creates each iteration or instance only when its
rule reaches it, never in advance, so a 90-day, four-times-daily task holds
one open iteration at a time. Each is an engine move under the confirmation
rule and the never-list when it reads patient data (section 7.3).

**Conditions at run time.** The store evaluates a task's preconditions
when the rest of its gate is open, and every open item's exit condition and
state triggers when the item is reached, after every move, and when a
variable a condition reads changes (`ferrotask_engine::condition::armed`,
`ferrotask_store::timing::conditions`). A list of preconditions is a
conjunction. A false or unknown member keeps the task `planned`, and when
every member that is not true is absent-driven, the engine raises a
`data_absent` proposal on the task. A state trigger keeps its last value in
its scope's `occurrence` rows, so `becomes_true` occurs only on a change to
true after arming. A trigger's proposal follows the `confirmation` of the
`START_SPEC` or `EXIT_SPEC` whose events hold it, since `STATE_TRIGGER` has
none. `confirm_move` of an exit ends the item's scope as the person's act.
`confirm_move` of a trigger lets occur each trigger of the item whose
condition is true when the person confirms, because a `PROPOSAL` names its
move by kind and target alone. A pending proposal is withdrawn when the
condition no longer gives the move, or when its target ends. FerroTASK's
own design over the draft's rules.

`ferrotask_engine::exit` applies an exit that triggered, or that a person
confirmed through its `PROPOSAL`, to the open tasks of the exited item's
scope by the scope-exit table below, and settles the exited item with its
`OCCURRENCE_EVENT` of kind `exit` once nothing in its scope is open; an exit
armed on a task plan ends the whole plan.
`ferrotask_engine::repeat::instances` creates the instances of a parallel
repeat when it is reached, and a parallel repeat with fewer instances than
its `join_count` ends `failed` with the coded reason `join_unreachable`, and
`ferrotask_engine::repeat::sequential` creates a sequential repeat's next
iteration when the one before it ends, its start gated by the repeat's
period or schedule, one at a time. Timeouts, timer events, relative timing
and item, notification and appointment events are armed with their item.

**Scopes and arms.** Every timer, trigger, watch, callback expectation,
pending proposal, hold and offered work item of an execution is an *arm*,
and each arm belongs to exactly one live scope. A scope belongs to one
execution record, named by its uid, or to one branch of a choice group's
record: the write that creates the record opens its scope inside the scope
of the record that encloses it, and the write that ends the record leaves
it, disarming what is armed in it in the same transaction:

- **a task execution**, from its creation until it is terminal or a scope
  enclosing it is left;
- **a branch** of a parallel group or of a choice group, from the group's
  start until the branch ends or the group's choice or completion leaves
  it;
- **a group**, from its start until it ends;
- **a task plan**, from its creation until it ends;
- **the work plan execution**, from activation until it ends.

| Arm | Its scope |
|---|---|
| a task's start events, preconditions and related timing, its exit, its timeout, and the callback expectation and `callback_timeout` of a blocking dispatch | the task execution |
| a group's own start, exit and timeout, and a choice's guards and events | the group, or for an event branch's event, the branch |
| a repeat's schedule, `until` and `until_condition` | the scope of the repeated item |
| the timer that ends a deferred `until_condition` at the timeout of the iteration that ended | the scope enclosing the repeated item |
| a watch on a data requirement | the scope of the trigger, exit, choice, precondition or condition that needs it |
| a pending `PROPOSAL` | the scope of the move it proposes |
| an open `HOLD` | the held task's execution |
| the offered worklist item of an available task | the task execution |
| a hand-off's work, a sub-plan's task plan | the hand-off's or sub-plan task's execution |

Leaving a scope leaves every scope inside it and disarms every arm in all of
them, in the transaction of the move that causes it. An event, a timer or a
callback that reaches a disarmed arm is recorded and does nothing, and a
disarmed proposal or work item is withdrawn from the worklist. No arm
outlives its scope and no scope outlives the scope that encloses it: section
8.3 holds that in the store and section 16 tests it. The scopes, the arm
table and the invariant are FerroTASK's own design.

**What leaving a scope does to its tasks.** A cause that ends a scope ends
each open task in it by the draft's rules ("Interruption of underway work",
"Ending an execution" and the `EXIT_SPEC`, `TIMEOUT_SPEC` and join rules):
a task nobody started is cancelled, abandoned or failed by the cause's
outcome; a person's started task gets a `HOLD` with the cause's outcome; a
dispatch waiting for its callback is ended at once with a cancellation sent.
These are `ferrotask_engine::lifecycle`'s engine moves, and the never-list
holds every one of them (section 7.3).

**Suspending an execution.** `suspend_execution` suspends each underway task
of a person and records which; a dispatch waiting for its callback and a
decision task stay underway so their outcomes apply. While the execution is
suspended the engine enables nothing, creates no item execution, fires no
timer and evaluates no trigger, choice, exit or `until_condition`; it still
applies callbacks, performers' own transitions and context refreshes.
`resume_execution` resumes exactly the tasks the suspension suspended that
are still suspended, fires each timer that fell due meanwhile with the
instant it was due, then evaluates every armed trigger and waiting
condition once.

**Change detection.** The data requirements an execution watches, and the
one index across executions keyed by EHR and archetype id, are the draft's
"Data requirements and change detection"; section 9.3 is how FerroTASK
reads the CDR's changes into that index.

### 7.6 Dispatch tasks and calls

A `DISPATCH_TASK` has its work done by another party or system. A blocking
one stays underway until the work reports its outcome through a callback,
bounded by its `callback_timeout`; a non-blocking one completes on dispatch,
which records only that the work was sent, and the never-list keeps that
completion off a task that commits to an EHR (section 7.3).

The subtypes are the draft's: `HAND_OFF_TASK`, `EXTERNAL_REQUEST_TASK`,
`SYSTEM_REQUEST_TASK`, `SUB_PLAN_TASK` and `DECISION_TASK`. The engine
commences a sub-plan task and a decision task at once. No lane of the server starts these two or a hand-off yet, nor makes a `DECISION_CALL` (#1492): the task stays `available`, as `artefact check`, the `not_started` of the API and the console say.

A sub-plan or hand-off task ends in the state of the plan it started, by
the draft's plan status table (section 7.3). `ferrotask_engine::dispatch`
resolves a dispatch task with its task definition, makes each dispatch
through the deployment's channel, applies its callbacks and ends a task
that waits for one, each step returning the `DISPATCH_EVENT`s it records.
`dispatch::decision` makes a `DECISION_CALL` through the CDS
`DECISION_SERVICE` port, which the server's evaluation service implements,
and maps the result's status onto the decision task by the draft's table.

**Callbacks.** Each dispatch carries a correlation id that FerroTASK
generates and no other dispatch shares, a retry's included. A
`CALLBACK_NOTIFICATION` is matched to its task execution by that id alone
(PROC 2.0.0 draft, rule E11), at the callback endpoint, authenticated per
system (section 11.1). It is accepted only from the system or organisation
endpoint the dispatch was sent to, so one configured system cannot report
on another's dispatch: FerroTASK's own design, since the draft leaves
authentication to the binding. One whose id names no open dispatch, or that
comes from another sender, is refused and recorded nowhere in an execution,
and an accepted one's outcome moves the task as section 7.3 gives. A matched one that would have ended the wait and is refused leaves its time and refusal code on the dispatch, for the operator (section 12). Entries a callback reports
join the task execution's `reported_entries`, held to one EHR.

The binding is FerroTASK's own design. A callback is a `POST` to
`/callback_notification` (section 11.1) behind the guard of section 11.5, with the scope
`system/task-*.u`, counted only for a client of the `systems` setting. Its body is an object whose `notification`
is the draft's `CALLBACK_NOTIFICATION`; with a `completed` outcome, a
`SYSTEM_REQUEST_TASK` that commits to an EHR may add `output`, a FLAT
document of the task's template, which becomes the task's commit point
(section 9.4) in the transaction that finishes the task, and any system
request may add `outputs`, its outputs by name: each `output_map` variable
takes its output's value, or `unknown` when it is left out, and an output
the operation does not declare refuses the callback. The sender is
named by the OAuth 2.0 `client_id` of its access token, which the
`systems` setting gives each system and organisation, one each. A client
no system or organisation has gets `403`; an unknown correlation id, an
ended dispatch and another sender all get the same `404`, so no sender
learns of another's dispatch. FerroTASK records each dispatch with its
correlation id and its target in the `dispatch` table (section 8.1), and
closes it when its task ends by any move, so a callback after a timeout,
an exit or the end of the execution is refused.

**The `systems` setting.** It is an object of `services` and
`organisations`. A service has the `name` a `SYSTEM_CALL.service` gives,
the `client_id` its callbacks come from, and `operations`, each with the
`name` a `SYSTEM_CALL.operation` gives, its `https` `endpoint`, its
`class` and its `parameters` and `outputs`. An organisation has the
`namespace` and `id` of the `PARTY_REF` an `EXTERNAL_REQUEST_TASK`'s
`recipient.organisation` names, its `https` `endpoint` and its
`client_id`, and no operation or class. The settings validation refuses
an operation with no class or a class outside section 10.1's list, a URL that is not `https`, a name or `PARTY_REF`
given twice, and a `client_id` two senders share.

**Every external operation is classified.** A configured system declares, in
the `systems` runtime setting, each operation FerroTASK may call on it: its
name, its endpoint, its signature and exactly one action class of section
10.1. `systems` is a security-class setting, so a second administrator
approves each declaration (section 25.11), and an artefact's approval lists
every operation it calls with its class. A `SYSTEM_CALL`'s parameters are
checked at load against the operation's signature, and a call that
disagrees is refused with the element's path. One system is built in:
`cdr.aql` runs a `QUERY_CALL` as the stored query its `query_name` and
`query_version` name (PROC 2.0.0 draft, `QUERY_CALL`: a definition never
holds AQL text). FerroTASK's own design.

**When the engine calls by itself.** A dispatch whose arguments or start
read a patient-derived variable is a `PROPOSAL` of kind `dispatch` unless
its `DISPATCH_TASK.confirmation` is `none` (PROC 2.0.0 draft,
`DISPATCH_TASK`, rule E30). The proposal holds the evaluated inputs in
`arguments`, its `source` is `<item_id>/call` and its `basis` names the
variables the inputs read. Confirming it (`confirm_move`) sends exactly
those arguments, evaluating none again, as the confirming person's move, and
records the decision with the dispatch in one transaction. The policy checks
the operation again at the confirmation, and a dispatch it now refuses sends
nothing: the lane withdraws the proposal with the refusal, and proposes
again with the arguments then once the operation is approved again.
Otherwise the engine calls a built-in system, and a configured operation of
class `logistics` (A1, section 10.1). Every other dispatch the engine sends
nothing for: the task stays `available` with the coded reason in
`TASK_EXECUTION.dispatch_refusal`, which `WORKLIST_ENTRY.dispatch_refusal`
shows, and a person starts the work by hand from the worklist. A refused
dispatch holds no person's work, so it is no `HOLD`. The deny-list classes
are never called unattended. An `EXTERNAL_REQUEST_TASK` is a person's
dispatch, made inside that person's own request under their identity: their
`commence` of a blocking one, or `complete` of a non-blocking one, posts it
and is recorded as their move, and a post that fails fails the task by the
engine's `fail`. FerroTASK's own design under owner decision 9.

**The dispatch on the wire**, FerroTASK's own design: a `DISPATCH_REQUEST` and
its owed `DISPATCH_CANCELLATION`, posted through the target's
`[[credentials.systems]]` client and only within that table's origin.

**Refusals.** An artefact naming an operation or an endpoint `systems`
does not configure is refused at load. The store marks each task that
becomes `available` in `dispatch_due`, and the dispatch lane checks each
marked system request against the current snapshot. A missing operation,
one whose class or signature differs from what the approval confirmed, a
class that needs a person, and an `input_map` that does not evaluate each
set `dispatch_refusal` to their code of the governance profile. The lane
holds the mark of a refused or proposed dispatch until the settings move
or a context value of its execution changes, then decides again; a send
clears `dispatch_refusal`. A performer's start of an external request whose
organisation the setting no longer configures is refused and the task
stays `available`. A dispatch or call that cannot be made moves its task
to `failed` by the table's `fail`. FerroTASK's own design.

### 7.7 Allocation and the worklist

Claiming and assigning are allocation, not lifecycle: they set or change a
task execution's `owner` and record an `ALLOCATION_EVENT` of kind `claimed`,
`assigned`, `reassigned` or `released` (the draft's "Worklist operations").
A performer claims an `available` task that has no owner; a performer with
the right to assign assigns or reassigns one. The engine assigns no task:
a `DEPLOYMENT` carries no assignment rule. Releasing an `available`
task clears its owner; releasing an `underway` or `suspended` one is the
lifecycle's `release` (section 7.3). The engine never claims or assigns a
task to a person by itself (never-list). The right to assign and reassign is
held by a caller whose token carries the `assigner` claim of the `roles`
runtime setting, and the right to correct records by one whose token
carries its `record_corrector` claim. FerroTASK's own design: the draft
leaves both rights to the deployment.

`ferrotask_engine::allocation` holds the four operations, each
changing only the owner, and the state for the release of a started task,
with its `ALLOCATION_EVENT` and the draft's refusals typed. FerroTASK holds
no directory of people, so an `assign` or `reassign` matches the new owner
against the task's `PERFORMER_SPEC` by the roles the caller states in
`UPDATE_ALLOCATION.owner_roles`, refuses a mismatch `P-PERFORMER`, and
records those roles in the event's `owner_roles` (rule W6).

A task execution's priority is the plan's own expression (PROC 2.0.0 draft,
"Task priority"): `TASK.priority`, else its task definition's, an EL
expression of type `Terminology_code`, checked at load by rule D4. The PROC
profile admits the openEHR form only as `[openehr::<code>]` for the four
`task priority` codes. A constant such as `[openehr::urgent]` is set when the
reach creates the task; an expression over variables is evaluated when the
execution settles and when a variable it reads changes
(`ferrotask_engine::priority`, `ferrotask_store::timing::priority`). A value
from workflow facts applies at once. A patient-derived value applies without
a person only under a grant on the work plan definition: an
`automation_grant` row with the action `priority` that names the task's item
in `tasks`, under the switch and approver rules of section 10.2; the event
records the grant as its `authorisation`. Otherwise it is a `PROPOSAL` of
kind `priority`. `set_priority` pins a person's code, which the engine leaves
alone; a `null` priority clears the pin and the expression applies again.
Absent or unknown data gives no priority; the task keeps its own.

The worklist is a view over the open task executions across executions and
subjects; it stores nothing of its own. `query_worklist` orders entries by
priority (`stat`, `asap`, `urgent`, `routine`, then any other code and none),
then `due_time`, then `available_time`, then the task execution's uid, so two
queries over the same state return the same order. `bulk_transition` and
`bulk_assign` act on coordination tasks only, all or none.

A performer is identified by the subject of their SMART access token, and a
`PERFORMER_SPEC`'s role is matched against the role claims the deployment
names: the `performers` list of the `roles` runtime setting maps each role
claim to a role code (terminology and code), and a caller holds every role
whose claim their token carries. A role matches by terminology and code,
never by its text. FerroTASK's own design: the draft leaves identity to the
deployment.

`query_worklist` (`ferrotask_server::worklist`) selects the tasks the
caller may be offered in one statement, opening no key: by role or by an
HMAC of the owner under a key derived from the key-encryption key, without
a task whose subject key an erasure destroyed, and for a `patient/`-only
token within its launch EHR's keys, found by `subject_key.ehr_index`
(section 8.5). It walks `item_execution_worklist_order`, an index on the
draft's order with each `NULLS LAST` column folded into a sentinel, from
the place a continuation names by one row-value comparison, and stops at a
slice of `fetch` tasks, so a deep page costs what the first one does; only
the slice's keys open, with their EHRs, and the CDR is asked once per EHR
per request whether the caller's token reads it (11.3). An unread EHR's
task is dropped and a short page refilled, at most 5 slices, then answers
short; `openehr-continuation` names an opaque token for the place after the
last task considered, and the worklist takes no `offset`. `count=true` counts the same
tasks, an upper bound. A proposal whose `basis` names patient-derived
variables shows only once each reads again under the caller's token as
stored. FerroTASK's own design.

A claim lapses: a `claim` arms a timer in the task's scope, due once the
`claim_lapse_minutes` of the `worklist` runtime setting have passed, and
every later allocation disarms it. If the task is still `available` with an
owner when it fires, the engine clears the owner, recorded as an
`ALLOCATION_EVENT` of kind `released` with `source` `system`. The
never-list forbids the engine a claim, an assignment and moving a started
task; a lapse does none of these, and a started task keeps its owner.
FerroTASK's own design for the draft's inactive allocation, which it leaves
to the deployment.

### 7.8 Retry, replacement and the end of an execution

Work is done again through `retry` of a terminal task execution, and an
execution is ended or replaced through the execution operations, as the
draft's "Retry", "Ending an execution" and "Running executions and new
definition versions" give them (section 7.3). A running execution keeps
the definition version it was created for to its end; `replace_execution`
abandons it and creates a new execution for the new version from its
beginning, the history of each naming the other (rule E16).

`ferrotask_store::executor` runs `retry`, `end` and `replace` as one
transaction each over the execution records, with the holds the end opens.
An end and a replacement leave every open scope of the old execution, so
no timer or subscription of it fires afterwards. `mark_execution_in_error`
moves an execution and every open record in it to `entered_in_error` and
cancels its timers.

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
| `artefact` | kind (`cds` for a CDS 3.0.0 decision module, `tp` for a Task Planning definition), declared id and version label, SHA-256 content hash of the canonical bytes, canonical bytes (at most 1 MiB; a larger upload is refused), the artefact's `authentication` as RFC 8785 JSON, which its canonical form leaves out (`ferrotask_tp::canonical`) and a module's signature is verified with, uploader, upload time | insert only; the hash is the key |
| `template` | each OPT an artefact compiled against: template id, SHA-256 content hash, bytes | insert only; the hash is the key |
| `artefact_template`, `artefact_dependency` | which OPTs each artefact compiled against at its upload, by the two hashes, which an approval covers; and each definition a Task Planning definition's `dependencies ()` names (PROC 2.0.0 draft, `PROC_DEFINITION`), recorded with its upload and its journal entry | insert only |
| `artefact_lifecycle` | a Task Planning definition's `set_lifecycle_state` move (PROC 2.0.0 draft, "Versioning"): artefact hash, the state moved to (`deprecated`, `rejected`), who, when | append only; the state is the latest row, the description's while there is none |
| `approval` | artefact hash and the OPT hashes it covers, state (`draft`, `approved`, `retired`), approver, role, time, reason, the customer's risk assessment reference, the action class of every output (section 10.1) | append only; the current state is the latest row |
| `automation_grant` | the governance profile's `AUTOMATION_GRANT`, posted as an approval row of its definition: the artefact hash of the module or work plan and the set of OPT hashes the grant was approved against, its actions (`score` on a module naming its outputs, `priority` on a work plan naming its tasks), approver, time, reason, risk reference, the controller's GDPR Art 22(2) and Art 9(2) grounds, the suitable-measures reference and the reference to the controller's Art 35 assessment, and its withdrawal with who withdrew it and when, a row of its own naming the grant it withdraws | append only; the latest row on a program is in force; lapses when the artefact hash or any OPT hash changes, and never revives (section 10.2) |
| `deployment` | the approved artefact a deployment serves and the governance profile's `DEPLOYMENT` of it, one class for a module and a work plan: its parameter values, data category, a module's triggers, card language and automation ceiling (CDS master03, never above the module's), and the stored queries its data requirements registered (9.2), with the person who deployed it and when, whom a grant's approver may not be (the governance profile, `AUTOMATION_GRANT`, `Inv_approver_independent`) | versioned rows |
| `work_plan_execution` | each `WORK_PLAN_EXECUTION` (section 7.2): its uid, the definition version's artefact hash, the deployment version it was created through and that deployment's data category, which every event of its history is retained as (the governance profile, "Deployments"), subject kind, status, when its status became terminal by the database clock (`ended_at`, which the operator counts), `replaces` and `replaced_by`, and the record as canonical JSON, sealed under the subject key with the seal's algorithm for an individual (8.5, 26), in the clear for a group; never any content of the definition (rule E1) | optimistic concurrency by row version; keeps its definition, subject and key for life |
| `task_plan_execution` | each `TASK_PLAN_EXECUTION`: its uid, execution, plan id, execution number, `started_by`, status, the record as canonical JSON | created when its plan starts; optimistic concurrency by row version |
| `context_value` | each `CONTEXT_VALUE`: execution, variable, the item execution it belongs to, value state, and the record as canonical JSON, sealed under the subject key for an individual's execution | one row per variable and scope, replaced in place; never in the history (the draft's rule 4) |
| `item_execution` | each `GROUP_EXECUTION` and `TASK_EXECUTION`: its uid, execution, task plan execution, item id, execution number, parent and `retry_of` in the same plan execution, state, and the record as canonical JSON, sealed under the subject key when it names a patient (a focus, an EHR, entries) | created only when execution reaches its item (rule E2); changed only through the transition table, the aggregate state and the allocation operations; a terminal one never changes state but by `mark_in_error` (rule E5) |
| `scope` | each execution scope of section 7.5: scope id, execution, kind (task execution, branch, group, task plan, work plan), the uid of the record it belongs to and, for a branch, the branch's id, the enclosing scope, the chosen branch of a choice group, live or left with the history sequence of the transaction that left it, row version | a scope is opened live with its record and left once with its record's end, never reopened; a retry's new record opens a new scope |
| `change_set` | each `CHANGE_SET` of the REST binding (rule R4): its uid, the caller as `actor`, the instant it was applied and its number of members | inserted once, with its members, in the transaction that applies them all; never changed |
| `change_set_member` | each `CHANGE_SET_MEMBER`: its change set, position, the execution it changed or created, and the record as canonical JSON with its `result`, sealed under that execution's subject key for an individual subject | inserted with its change set; never changed; deleted by an erasure with its execution |
| `proposal` | each `PROPOSAL` of section 7.3: its uid, execution, target, the move it stands for (kind, verb, branch), state, the record as canonical JSON, row version | inserted `pending`, at most one per move of a target; decided or withdrawn once under its row version, never reopened |
| `hold` | each `HOLD` of section 7.3: its uid, execution, task execution, state, `hold_until`, the record as canonical JSON, row version | inserted `open`, at most one per task execution; ended once under its row version, never reopened |
| `suspension` | the task executions a `suspend_execution` suspended, which its `resume_execution` resumes while they stay suspended (PROC 2.0.0 draft, "Aggregate state") | rows live only while the execution is suspended |
| `dispatch` | each dispatch FerroTASK made (7.6): its correlation id, execution, task execution, the system operation or organisation it went to, its state and times, and the time and code of the last refused callback; no patient | inserted with the dispatch, `open` while its task waits for a callback, at most one open per task execution; closed when the task ends, never reopened; erased with its subject's executions |
| `dispatch_due` | each task execution that became `available` and waits for the dispatch lane (7.6): its id, when it was marked, and for a proposed or refused dispatch the settings version it is held under, cleared when a context value of its execution changes; no patient | inserted by a trigger on `item_execution`; deleted by the lane once dispatched or not the engine's to dispatch, and with its task execution |
| `timer` | timer id, execution, the scope it is armed in, kind, due instant, the local rule of a clock time (section 25.3), idempotency key, claim, firing record, disarmed mark | section 8.3 |
| `history` | every event: transitions, evaluations, commits, overrides, feedback; ids and references only in the clear, with every subject identifier pseudonymised and every evaluation result sealed (8.5) | insert only for the application role; whole segments deleted only by the retention role (8.5) |
| `history_segment` | the `HISTORY_SEGMENT` records of each work plan execution: the range of sequence numbers, the segment before it, and whether its close ended the execution (8.4) | insert and close once, by the application and privacy roles; deleted by the retention role once its rows are gone (8.5) |
| `history_anchor` | one signed checkpoint per deleted segment: instance, the range of deleted sequence numbers, the chain head hash at the cut with its hash algorithm, the signing key's fingerprint, the signature with its algorithm id (section 26) | insert only, by the signer role (8.5) |
| `head_checkpoint` | each signed aggregate head of 8.5: the time, every active chain's head as a leaf, the Merkle root, the previous root, the hash algorithm, the signing key's fingerprint, the signature with its algorithm id (section 26) | insert only, by the signer role (8.5) |
| `restore_epoch` | each signed restore epoch of 8.5: the restore point, the restored chain heads with their root, the checkpoint it falls behind, the roots of the published heads it supersedes, the previous published head it chains to, the lost window, its journal entry, the hash algorithm, the signing key's fingerprint, the signature with its algorithm id (section 26), the published mark; and each lost-instance record: the lost instances, sorted, with the root over them | insert only, by the signer role, and the published mark set once (8.5) |
| `lost_instance` | each work plan execution the recovery of a safe mode found lost (25.1, step 6): the safe mode, the execution id, the time | insert only, by the application role; read by `restore-anchor --lost-instances` |
| `timer_rearm` | once per safe mode, the recovery that recomputed the timers from state (25.1, step 5): the safe mode, how many executions it read and how many timers it armed, the time | insert only, by the application role; the restore report states it |
| `erasure_replay_missing` | each erasure entry of a safe mode's replay window whose subject key the restored store does not hold (25.1, step 3): the safe mode, the entry's sequence, the key id, the time | insert only, by the privacy role's `erasure replay`; the restore report lists them |
| `lookup_key` | one row: the id of the current lookup key (8.5) | changed only by `keys rotate-lookup`, under the subject-key lock in exclusive mode (8.5, 25.9) |
| `subject_key` | one pseudonymisation key per EHR: a random key id, an HMAC index of the EHR id under the lookup key with that lookup key's id, the EHR id encrypted under the row's own key, and the key wrapped under the key-encryption key held outside the store, each naming its algorithm (8.5, 26) | insert by the application role under its per-subject lock (8.5), after a search under every retained lookup key finds no row for the EHR; index re-written only by a lookup-key rotation (25.9); deleted only by the privacy role's erasure (8.5) |
| `subject_key_link` | a party-keyed subject (a focus that resolved to no EHR) linked to the EHR's subject it later resolved to, so erasing the EHR erases the party's key with it (8.5) | insert only; goes with either key |
| `erasure_request` | pending erasures: the random `subject_key` id of the EHR to erase, the origin (a privacy-role request, a confirmed candidate, or a CDR `erase` event), the time | insert by the application and privacy roles; drained by the privacy role (8.5) |
| `erased_member` | each group member an erasure ended, until the scheduler has run the engine's step after the move so its group's aggregate state follows (8.5) | deleted once the step ran |
| `erase_event_pending` | CDR `erase` events the feed reader read while the sink could not be written (8.5): the random `subject_key` id of the event's EHR, the feed position of the event, the time | insert by the application role's feed reader; deleted by it in the transaction that journals the event's erasure request once the sink can be written; not a control-plane table |
| `event_subscription`, `event_subscription_subject`, `event_delivery` | the event subscriptions (11.1): the subscriber, the `https` endpoint, the filter without its subjects, the definitions the subscriber's `execution-` scopes cover, made and ended times; each filter subject by its `subject_key` id with its `PARTY_REF` sealed under that key; per execution, the last sequence answered `2xx` and the next attempt | insert by the application role; a subscription is ended once and never deleted, a subject goes with its key on an erasure, and the delivery lane moves its rows on; not a control-plane table |
| `erasure_candidate` | EHRs the daily reconciliation found `deleted` or `unknown` on the CDR's existence check: the random `subject_key` id of the EHR, the existence status read, the CDR's deletion time and audit reference where it gave them, the time, and the privacy role's decision (confirmed or dismissed, by whom, when, why, and the CDR reference a confirm cites) | insert and decision only by the privacy role (8.5) |
| `user_mapping` | the CDS Hooks user mapping of section 11.3: client `iss`, `context.userId`, CDR subject, who set the row and when | versioned rows; every change audited |
| `cds_jti` | the `jti` of each admitted CDS client JWT, as the base64url SHA-256 `ferrohealth-smart` keys it by, until the end of its window (section 11.2) | one row per `jti`; a row whose window ended is dropped and its key may be used again; no token and no subject |
| `hook_card`, `hook_suggestion` | each card and suggestion UUID a CDS Hooks call issued, with its decision record's `uid`, the artefact, the service, the client `iss`, the hook instance and the CDR subject the user mapping named (sections 8.4 and 11.2) | insert only; purged with the decision record; no patient identifier |
| `hook_feedback` | each feedback item recorded for a card: its outcome, the accepted suggestions, the override reason's code and the outcome time; the item joins the decision record's chain as the `CARD_FEEDBACK` it reads as, its comment sealed with it, as feedback by the native route does (section 11.2) | insert only; goes with its card |
| `unattended_act` | the decision record each `UNATTENDED_ACT_RECORD` joins, by the act's `uid`; the act itself is sealed on that record's chain (section 10.1) | insert only |
| `action_offer` | each action of an accepted suggestion, offered once on the worklist of the clinician the card was issued to, with its state (section 11.2) | one row per card, suggestion and action; only the state changes |
| `setting` | the runtime settings of section 25.11: one row per settings group and settings version, with the schema version, the value, its state (`proposed`, `approved`, `refused`, `withdrawn`), the proposer, the approver or the refuser, the times and the journal entry | append only; the current value is the latest approved row per group |
| `halt` | the per-artefact and global halt switches of section 25.10, with who set them, when and why | append only; the current state is the latest row |
| `safe_mode` | the safe mode of section 25.1: entered or lifted, the journal sequence of the entry that did it, for an entry the replay window (the store's `journal_head` and the sink's highest sequence when it was entered) and what entered it (a replica's check, a restore epoch, a fork record or an accepted gap), who lifted it and when | append only; the current state is the latest row, and only a lift entry ends it |
| `journal_head` | one row: the sequence number and hash of the newest journal entry the store has committed with its hash algorithm (8.5, 26), and the store's cluster identity at that commit | updated in the same transaction as each control-plane change |
| `journal_outbox` | one row per control-plane journal entry (8.5): the gap-free sequence number, the previous entry's hash, the cluster identity, the entry with the time of its change (8.5), signed by the acting role, with the signing key's fingerprint, the signature's algorithm id and the hash algorithm (section 26), when the publisher appended it to the sink, and the superseded mark: the id of the fork record of the `journal resolve-fork` that superseded it, empty for a live row. A live row is unique by sequence and a superseded row by (sequence, fork record id), so a superseded row and the sink's entry replayed at the same sequence (8.5) are two rows, a second fork can supersede a row at a sequence that already holds a superseded row, and at most one row per sequence is live | insert by the role making the change, in the change's own transaction; the published mark set only by a publisher: the server's, or the one a CLI runs before it exits (8.5); the superseded mark set only by the signer's `journal resolve-fork` (8.5) |
| `journal_refused` | each sink entry of a safe mode's replay window that the replay refused (25.1): the safe mode it belongs to, the sequence, the entry hash and the reason (a signature under another role's key, under a key no certificate here names, once a person accepted the entry by name, or of another algorithm, a broken chain, an entry type its role may not write, a frame that does not read, an artefact upload whose OPT the CDR now serves with another hash, which names the artefact); the restore report lists them, and the window is replayed once every sequence in it holds a live outbox row or a refusal | insert only, by the application role's replay |
| `sink_reading` | the last reading of the whole sink in a safe mode (8.5, "A gap in the journal"; 25.1, "Leaving safe mode"): the safe mode, the digest of the sink's last record, its highest journal entry, the subject keys its erasures name, and why the lift is refused when it is, the time | one row per safe mode, replaced by each later reading, by the application role |
| `commit_point` | the intent and outcome of each engine commit (section 9.4), one row per commit key, belonging to a work plan execution or, for an unattended score, to its decision record, with the act's `UNATTENDED_ACT_RECORD` sealed under the EHR's key: the EHR and the composition sealed under the EHR's key, the committed version sealed the same way, its state (`intent`, `committed`, `commit pending`, `held`, `discarded`), the attempts made and, for the last failed one, the CDR status, the typed refusal class and the request id, never the CDR's error body | sections 9.4, 25.8 and 25.10 |
| `worklist_item` | the worklist index of section 7.7: the uid of the open task execution or pending proposal it offers and which of the two, its role, state and priority | rebuilt from runtime state; the priority is the task execution record's own |
| `reevaluation` | each pending re-evaluation of section 10.1: the subject key, the artefact hash of the module to evaluate (none for every module of the subject) and when it was marked; no patient identifier | inserted by the change lane and by a trigger on `item_execution`, at most one per subject and module; deleted by the scheduler once evaluated; deleted with the subject key |
| `contest` | each contest of an A2b output under GDPR Art 22(3) (10.2): the decision record, the output contested (`score`), who recorded it and when; the data subject's statement joins the decision record's history chain sealed under the EHR's key, so no column holds it | insert only, by the application role, once per decision record and output, with its journal entry |
| `contest_outcome` | the reviewing role's outcome on a contest: `upheld`, or `superseded` with the version uid of the entry the reviewer committed, the reviewer and when; the reason joins the decision record's chain sealed like the statement | insert only, by the application role, at most once per contest, with its journal entry |
| `subscription` | the AQL poll watermarks and the expressions each change re-evaluates, each with the scope it is armed in and its disarmed mark | moved by the scheduler; disarmed with its scope (8.3) |
| `occurrence` | what occurred in a live scope since its record was reached and a later timer or move reads: an event of its `start` (`start/<n>`), an exit that fired while work in the scope was open (`exit/<n>`), and a `before_*` relative timing checked once (`related/<n>`) | written by a fired timer and the step after a move (8.3); an exit's mark is deleted when it settles |
| `appointment` | the points of each appointment an external scheduling system reported to an execution through `notify`, by the appointment's `OBJECT_REF` (section 7.5) | one row per appointment; a cancelled one keeps its row with no point |
| `watch` | the watch index: per requirement of an `on_change` external variable, the EHR's `subject_key` id, the archetype id, the optional template id and the variable, with the scope it is armed in and its disarmed mark | armed with the item that needs it; disarmed with its scope (9.3) |
| `watch_reread` | a change a live watch matched, once per watch and contribution: the variable to read again | written by the change lane's sink (9.3) |
| `feed_position` | FerroTASK's own position on the CDR's change feed, per feed domain: the last `seq` processed, the last `seq` acknowledged, the last `seq` a safe mode scanned for `erase` events and, after a safe mode, the acknowledgement floor or that it is still to be read (section 9.3) | moved by the feed reader only after the events up to it are processed |
| `poll_position` | FerroTASK's own position on the AQL poll over `commit_audit/time_committed`: the commit instant the next poll reads from, one row (section 9.3) | moved by the poller only after the versions up to it are processed |

Every column in any table that resolves to the subject (the EHR id, a
composition version uid, a subject id from a hook) is stored encrypted under
that EHR's key from `subject_key`, and so is every execution record that
names a patient, whole. The other operational tables reach the EHR only
through the execution records. The engine opens the record, and with it
the EHR id, when a running execution calls the CDR.
`WORK_PLAN_EXECUTION.history_head` is read from `history_segment`, since it
is always the segment that holds the newest event. These identifiers are pseudonymised personal
data (GDPR Art 4(5), Recital 26). No table holds a clinical value, name or
other direct identifier (section 8.4 for the one opt-in exception).

The control-plane tables are `artefact`, `approval`, `automation_grant`,
`deployment`, `user_mapping`, `setting`, `halt`, `safe_mode`,
`erasure_request`, the decisions on `erasure_candidate`, an operator's
decision on a held `commit_point`, `contest` and `contest_outcome`.
Every change to them writes its entry of the control-plane journal of
section 8.5 into `journal_outbox` in the same transaction, and each row
names its journal entry.

**Retention.** Retention is configured per table group, and within the history
and decision records per artefact kind (`cds` or `tp`) and per data category
the artefact's data requirements read. That granularity follows EHDS Annex II
3.4, which asks the harmonised components of an EHR system that store health
data to "support different retention periods and access rights that take into
account the origins and categories of electronic health data". FerroTASK is
not declared an EHR system (section 13.3), so this is a design choice that
keeps it able to meet that requirement. **Decision:** the default period for
history and decision records is three years from the event, and the default
floor is the same three years. The settings validation refuses a shorter
period unless the deployment lowers the floor (the `floor` of the `retention`
runtime setting, section 25.11). Lowering it needs the reference of the
controller's Art 5(1)(e) assessment that calls for it, which the setting row
holds and the change's access record names. A longer period needs nothing. No
law sets a period for these records, so the default period and the default
floor are FerroTASK's own design under GDPR Art 5(1)(e). The three years
borrow the period EHDS Art 9(2) sets for the access information a natural
person can see ("available for at least three years from each date of
access"). A decision record is what explains such an access, although Art 9(2)
itself governs only that access information. The access records of section
11.5 keep `ehds-logging`'s own retention, which applies the Art 9(2) floor. A
deployment that files decision records with the medical record sets the period
its own law asks for, for example the Dutch WGBO period (Burgerlijk Wetboek
Art 7:454(3)). A history row's period is the longest of every `retention`
entry whose set table group (`history` or `decision_record`), artefact kind
and data category all match the row, or the default period when none matches.
The store's `history_expired` reads the approved setting each time the purge
or the signer's anchor check runs, so a changed period applies to the next run
with no restart, and value snapshots, which live in the decision records,
follow the same periods. Deletion past the period is the retention role's job
(8.5). The out-of-store sink keeps its entries and published heads for the
default history period too, in segments that expire whole (8.5).

### 8.2 Transitions

A task transition is one database transaction: read the item execution,
check the verb against the table of section 7.3, check the automation
policy, write the record as it becomes with the row version compared, and
append its history events. A concurrent transition on the same task loses
the version check and is refused with a conflict, so it is applied once.
`ferrotask_store::executor::transition` is the draft's `transition` for a
performer's verb: `ferrotask_engine::perform` checks the verb against the
table and the checks its "caused by" column leaves to the caller
(`start.override` with a reason for `start_early`, `required` for a
performer's `cancel`, the owner or the right to reassign for `release`,
the right to correct records for `mark_in_error`) and
`Inv_entries_need_commit`, and a move that ends a held task releases its
`HOLD` in the same transaction. `ferrotask_server::task::transition`
commits a performer's entries first (section 9.4) and places every entry
in the task's patient's EHR (`Inv_entries_per_patient`).

Every operation of `ferrotask_engine::phase` and
`ferrotask_engine::execution` is stored the same way, through
`ferrotask_store::execution`: the records it creates or changes and their
events, admitted by the history model, in one transaction. The store folds
each target's events with `ferrotask_engine::history::apply`, the fold a
reader rebuilds every record with (`ferrotask_engine::history::read::Rebuilt`,
at any sequence number, through `ferrotask_store::rebuild`), and refuses a
write whose fold disagrees with what it stores: a record created whose fold
is not the record, a record changed that lacks an attribute its events set
or keeps one they cleared, or an event naming a record the write does not
hold (rule H1).

### 8.3 Durable timers

A timer's due instant is computed once, when the timer is armed, and
stored. A timer is armed in the scope of the record that holds it, in the
transaction that reaches the item: one per timer event of the item's
`start` and `exit` and one for its `timeout`, each kind named by its place
in the item (`start/<n>`, `exit/<n>`, `timeout`), and the
`earliest_start` timer a relative timing gives once its related point is
known (section 7.5), and a repeat's next iteration as the repeat's
schedule gives it. Several server replicas share the store, and each scheduler loop
claims due timers with `SELECT ... FOR UPDATE SKIP LOCKED`, in batches of up
to 64 per transaction. The timer's effect (the transition, the evaluation,
the history record, any commit-point intent) and its `fired_at` mark are
written in the same transaction as the claim; when one effect of a batch
fails, the batch is fired again with each timer under a savepoint of its
own, so the failing timer stays unclaimed and the others fire. A timer therefore takes effect exactly once, whichever replica claims
it, and a replica that dies mid-transaction leaves the timer unclaimed for the next loop.
No CDR call runs while a claim's transaction is open: an effect reads the CDR through the answers fetched before (`scheduler::answers`), and a call it has no answer for defers the timer, which rolls its effect back to its savepoint and releases its claim at the commit; the scheduler then makes the calls with no transaction open and claims the timer again. The subject keys of a batch are opened in one statement. A tick fires at most 256 timers, in up to four batches side by side, and ends the holds whose `hold_until` passed; while a tick stops at that limit, `run` starts the next at once, and it waits for the next tick only once a tick drains. FerroTASK's own design. After a restart, overdue timers fire in due order with their
original due instant in the history. The clock is a port (`jiff`), so tests
drive time explicitly. In production the port reads PostgreSQL's clock. A
timer is due when its instant is not after the database's
`clock_timestamp()` in the claiming statement. Every replica therefore
claims by the same clock, and no replica's skew can fire a timer early or
twice (section 25.4).

**Effects.** `serve` applies each fired timer through the store
(`ferrotask_store::timing::fire`), as the PROC 2.0.0 draft's "Timing
and events" gives it, after the timer's `timer_fired` event:

- a start event occurs and the task's gate is read again;
- an `earliest_start` timer reads the gate again;
- a timeout applies its outcome to its item's open tasks, ending those
  nobody started and holding a person's started ones;
- an exit ends its scope, and settles at once or once its underway work
  ends.

Every task move, a performer's or the engine's, runs one step after it in
the same transaction (`executor::after_move`). That step lets the move's
`ITEM_EVENT`s occur, creates a sequential repeat's next iteration when one
ends, with its skipped slots, reads the relative timing and gate of each
waiting task of the plan again, and settles a waiting exit. It then makes
the engine's own moves of the draft's "Phases" and "Aggregate state"
(`ferrotask_store::advance` over `ferrotask_engine::advance`): each
enclosing group takes its aggregate state, a completed join cancelling its
open members or holding a person's started one, a sequential group reaches
its next member, the task plan follows its body, and the work plan execution
terminates with its last top-level plan. A reached task with no `start` and
no `earliest_start` is enabled in the write that reaches it, at activation
as after a move. A reach after a move resolves what only the CDR resolves as
activation does, through the CDR port acting for the service identity
(section 9.4) and inside the move's transaction: each reached focus, failing
a task whose patient's EHR does not resolve, and each parallel repeat's
instances. The step repeats until no further task moves. What has occurred
in a scope is kept in `occurrence`. The records are opened with the
subject's key under the key-encryption key. A record FerroTASK creates on
its own, such as a repeat's next iteration, is attributed to its service
identity, named by its `client_id` as the committer of section 9.5 is.
Without a configured service identity the scheduler applies no timer, and
such a step is refused (`NoServiceIdentity`). A timer evaluates no
precondition, so a task with preconditions becomes available through their
evaluation.

**Disarming.** A timer can be disarmed. Every arm of section 7.5 names
the scope it is armed in: a `timer`, `subscription` or `watch` row by its
scope column, a callback expectation by the correlation id on the task
execution's `item_execution` row, and a pending proposal, a work item or a
held call by its worklist item. The transaction that leaves a scope
writes that `scope` row and every live scope inside it, found through
the enclosing-scope column, as left with their row versions compared,
sets the disarmed mark on every timer, subscription and watch of those scopes,
clears the expectations, withdraws the proposals, work items and held
calls, records each task it closes (section 7.5) and the disarming in the
history, and raises the notices the scope-exit table of section 7.5 gives. The claiming statement selects only timers with no disarmed
mark, so a disarmed timer never fires. Leaving a scope and claiming one of
its timers both write the timer row, so they serialise on its row lock:
either the timer fires first and the leaving transaction finds it fired,
or the scope is left first and the timer is never claimed. An event or a
callback that reaches a disarmed arm is recorded and changes nothing. Ground:
the PROC 2.0.0 draft's "Timing and events" computes every instant in the
execution's zone and compares instants on the UTC time line, and none of
the FHIR reasoning engines schedules anything after `$apply`, so the
durable timer is FerroTASK's own design.

### 8.4 The history is the audit trail and the decision record

Every row in `history` is immutable and the store's application role holds no
`UPDATE` or `DELETE` privilege on it; only the retention role of 8.5 may
delete, and only whole segments behind a signed anchor. Each instance's rows
form a SHA-256 hash chain, each row naming its hash algorithm (section 26),
so an altered row, or a row removed from inside
the chain, breaks the chain. A row's chain hash is the hash, under the
algorithm it names, of one frame: the algorithm id, the instance id's 16
bytes, the sequence number, the previous row's chain hash (32 zero bytes at
sequence 1, where every chain starts), the event kind, the recording instant in microseconds since the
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
signed restore epoch (8.5). The history holds no clinical value in the
clear: only ids and references, with every subject identifier pseudonymised
and every decision record sealed under its EHR's key (8.5).

A work plan execution's chain is the PROC 2.0.0 draft's history ("History
model"): each row is one `EXECUTION_EVENT` of the generated
`openehr_proc::draft::proc_2_0` classes as canonical JSON, the row's event
kind its class name and its sequence number the event's `sequence`, so the
sequence starts at 1 with no gap (rule H2). Every event names the record it
changes in `target` and carries the attributes it set in `change` and those
it made absent in `cleared` ("History model", rules 5 and 6): a
`RECORD_EVENT` for a plain change, creation included, an event of its own
class for a move with a verb, and an `OCCURRENCE_EVENT` for what changed no
record. `ferrotask_engine::history` builds every change the same way, by
comparing a record's canonical JSON before and after the move, so a new
attribute of a record class needs no new event code; the lifecycle move is
checked against the transition table first. The store fills the sequence
number under the append lock. An event whose change sets an attribute that
names a patient (`ehr_id`, `focus`, `entries`, `reported_entries`,
`based_on`, `encounter`, or a context value's `source`) is sealed under the
subject's key, so an erasure shreds exactly those (8.5); every other event
is stored in the clear and names records by id only. A `CONTEXT_VALUE` has
one uid per variable and scope, `<root>::<variable>`, so every set of it
changes the same record. The `history_segment` table holds the draft's
`HISTORY_SEGMENT` records: the first opens at sequence 1, each closes when
the next opens at 10,000 events or when the execution's terminal status
event is appended, each names the one before it, and a closed segment never
changes (rule H3). The verify step checks the segments and each clear
event's sequence beside the chain. The draft lets an engine archive or sign
a closed segment as one unit and delete history only under its retention
rules, once the execution has terminated, and only the whole history or a
prefix of whole segments ("History model", rule on segments). FerroTASK
keeps the full history after the execution ends, as its archive, and deletes
it past the retention period of 8.1, oldest segment first (8.5).

Each evaluation of a decision module writes one **decision record**: the
CDS 3.0.0 draft's `EVALUATION_RESULT` (master10, "The evaluation result"),
the generated `openehr_cds::draft::cds_3_0::result::evaluation_result`
class, as its RFC 8785 canonical JSON. That covers a module evaluated
through the API or a hook and a Task Planning `DECISION_CALL`, which
evaluates through the same evaluation service and keeps the result's
`uid` (PROC 2.0.0 draft, "Decision calls"). The record holds the module's
complete identifier and digest, the engine, the instant and time zone, the
parameters in force, the supplied inputs, each `INPUT_RECORD` (requirement,
composition version, entry and event position, anchor time, and the
`sha-256` `CONTENT_DIGEST` of the entry's canonical JSON), the exclusions,
the requirement states, the applicability, each rule and table outcome with
its reason, the outputs, actions and cards, the terminology answers by
reference and version, the unattended acts, and the messages. The store
writes it as one history row in a chain of its own, sealed whole under the
EHR's key of 8.5 (`ferrotask_store::decision`). The record of a CDS Hooks
call is also indexed by each card and suggestion UUID it issued, beside the
calling client's `iss`, the hook instance and the CDR subject the user
mapping named, which is what feedback joins by (section 11.2); the index
holds no patient identifier. FerroTASK's own design.

**Decision:** an input digest is the draft's plain `CONTENT_DIGEST`, with no
deployment key. A keyed digest guarded a digest stored where someone who
cannot read the EHR could see it: a plain digest of a low-entropy value
can be reversed by trying every value. The record is sealed whole under the
EHR's key and opened only for a caller who reads that EHR (`get_result`,
master10), and erased with the key, so no unsealed digest exists to reverse.
A Task Planning condition (a precondition, a guard, an exit) is no module
evaluation and writes no result: the draft records it in the execution's
history, through the `CONTEXT_VALUE` it read and the event or `PROPOSAL`
its outcome caused ("History model"). FerroTASK's own design.

An engine keeps a result when its request sets `record`, when it emits a
card or an action, or when an output of it is committed without a person,
and answers every other result without keeping it (CDS 3.0.0 draft,
"Kept results and decision records"). A plan's `DECISION_CALL` with a
`result_variable` sets `record`, and the re-evaluation keeps a result
whose `score` is committed or proposed. A kept result lives as long as the
deployment keeps decision records, and at least as long as any task plan
that holds its `uid` runs. A kept result is the decision record of its
`uid`, so it follows the decision record periods of
section 8.1. A context value that is a `HIER_OBJECT_ID` of a UUID, the
form a `result_variable` receives, keeps that UUID in the clear beside the
sealed value, and while a work plan execution in no terminal status holds
it, its decision record is not past its retention: the signer does not
anchor it and the purge does not delete it. Once no running execution
holds it, the normal period applies at the next run. A hold never delays
an erasure: the erasure destroys the key the record is sealed under and
clears every context value's reference to the subject's decision records,
a group-subject execution's included. A group-subject execution's value
keeps the result's `uid` it holds as plan state, which identifies no one:
it is a random id of a record whose key is destroyed.

The input records hold references, not values: an openEHR composition
version is immutable, so a version uid and an entry position reproduce the
value as long as the CDR keeps the version, and the digest proves what was
read. **Decision:** value snapshots are off by default and a deployment may
turn them on with `value_snapshots` in the `decision_record` runtime
setting (section 25.11), a per-deployment opt-in. Turned on, each input's
canonical JSON is stored beside its digest, encrypted under the EHR's key
of 8.5 so that an erasure removes it with the key. FerroTASK then stores
priority-category data, the server says so in its health document (a
`value_snapshots` readiness indicator, degraded and so still ready), and
the retention of section 8.1 applies to the snapshots too. No specification
governs this: FerroTASK's own design, under GDPR Art 25(2) (only the data
each purpose needs, by default). This record serves GDPR Art 15(1)(h)
("meaningful information about the logic involved"), the explanation
endpoint (section 11.4) and the evidence a customer's device file needs.

### 8.5 Retention, anchors and erasure

No specification governs this: FerroTASK's own design, under GDPR Art 4(5),
Art 5(1)(e) and Art 17.

**Four roles.** Each runs with its own database role and its own credential
(a `_file` secret through `ferrohealth-secret`). A compromise of one role
cannot do another's work:

| Role | Runs as | Holds |
|---|---|---|
| application | `ferrotask serve` and `ferrotask keys rotate-lookup` | exactly: `SELECT` and `INSERT` on `artefact`, `template`, `artefact_template`, `artefact_dependency`, `artefact_lifecycle`, `approval`, `automation_grant`, `deployment`, `user_mapping`, `setting`, `halt`, `safe_mode`, `history`, `subject_key`, and `subject_key_link`; `UPDATE` of the index and lookup key id columns of `subject_key`, for a lookup-key rotation; `SELECT` and `UPDATE` on `journal_head` and `lookup_key`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published mark; `SELECT` and `INSERT` on `journal_refused`, `lost_instance` and `timer_rearm`; `SELECT`, `INSERT` and `UPDATE` on `sink_reading`; `SELECT` on `erasure_replay_missing`; `EXECUTE` on `pg_control_system()`, `journal_entry_superseded()` and `result_held()`; `SELECT`, `INSERT` and `UPDATE` on `work_plan_execution`, `task_plan_execution`, `item_execution`, `scope`, `proposal`, `hold`, `dispatch`, `commit_point`, `feed_position` and `poll_position`; `SELECT` and `INSERT` on `history_segment`, and `UPDATE` of its `last_seq` and `ends_execution`; `SELECT`, `INSERT`, `UPDATE` and `DELETE` on `timer`, `subscription` and `worklist_item`; `SELECT`, `INSERT`, `UPDATE` and `DELETE` on `cds_jti`; `SELECT` and `INSERT` on `hook_card`, `hook_suggestion` and `hook_feedback`; `SELECT` and `INSERT` on `action_offer`, and `UPDATE` of its state; `SELECT` and `INSERT` on `watch`, and `UPDATE` of its disarmed mark; `SELECT`, `INSERT` and `DELETE` on `watch_reread`, `occurrence` and `reevaluation`, and `UPDATE` of the mark time of `reevaluation`, which locking a mark needs; `SELECT`, `INSERT` and `DELETE` on `dispatch_due`, and `UPDATE` of its held version; `SELECT` and `INSERT` on `change_set` and `change_set_member`; `SELECT`, `INSERT` and `DELETE` on `erase_event_pending`; `SELECT` and `DELETE` on `erased_member`, and `UPDATE` of its `erased_at`, which locking a member needs; `SELECT` and `INSERT` on `event_subscription`, and `UPDATE` of its end and row version; `SELECT` and `INSERT` on `event_subscription_subject`; `SELECT` and `INSERT` on `event_delivery`, and `UPDATE` of its delivered sequence, attempts and next attempt; `SELECT` on `history_anchor`, `head_checkpoint` and `restore_epoch`; `INSERT` on `erasure_request`; nothing on `erasure_candidate`; the key-encryption key, the lookup keys, the service identity's client key, which also signs the user assertions of section 11.3, and the application journal key; append and read access to the published-head sink, and no delete |
| signer | `ferrotask anchor sign` (a scheduled job), `ferrotask restore-anchor`, `restore-anchor --lost-instances`, `journal resolve-fork` and `journal accept-gap` | the anchor signing key, outside the store; `SELECT` on `history` and `history_segment`; `SELECT` on `approval`, `automation_grant`, `deployment`, `halt`, `setting` and `user_mapping`, for the state checkpoint; `SELECT` and `INSERT` on `history_anchor`, `head_checkpoint` and `restore_epoch`, and `UPDATE` of the published mark of `head_checkpoint` and `restore_epoch`; `SELECT` on `lost_instance`; `SELECT` and `INSERT` on `safe_mode`; `SELECT` and `UPDATE` on `journal_head`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published and superseded marks; `SELECT` on `journal_refused`; `EXECUTE` on `pg_control_system()`, `journal_entry_superseded()` and `result_held()`; the signer journal key; append and read access to the published-head sink, and no delete; nothing else |
| retention | `ferrotask retention run`, a scheduled job | `SELECT` on `history_anchor` and `setting`, for the periods of section 8.1, and `EXECUTE` on `journal_entry_superseded()`, which tells a setting row a fork record superseded, and on `result_held()`, which tells a decision record a running execution holds; `SELECT` and `DELETE` on `history` and `history_segment` under the row-level policies below, and on `hook_card`, `hook_suggestion`, `hook_feedback` and `action_offer`, whose rows go with their decision record; no key and no `INSERT` on any anchor table |
| privacy | `ferrotask erasure run` (`--ehr <id>` and `--pending`), `erasure reconcile`, `erasure confirm`, `erasure dismiss` and `erasure replay`, run by the customer's privacy role | exactly: `SELECT` on `subject_key`, `work_plan_execution`, `history` and `setting` (the CDR's URL for `erasure reconcile`); `SELECT` and `DELETE` on `subject_key_link`; `DELETE` on `subject_key`; `EXECUTE` on `hold_erasing_keys()`, which locks the keys it destroys, and on `erasing_keys()`, `erasing_members()` and `tombstone_member()`, which read and end the erased patient's members of group executions and nothing else; `INSERT` on `erased_member`; `UPDATE` of the status and row version columns of `work_plan_execution`, to abandon executions; `DELETE` on `task_plan_execution`, `item_execution`, `scope`, `timer`, `commit_point`, `subscription`, `occurrence`, `watch`, `watch_reread`, `worklist_item`, `proposal`, `hold`, `dispatch` and `change_set_member`, each limited by a row-level policy to the executions of the subject being erased; `UPDATE` of `names_uid` on `context_value`, limited by a row-level policy to the values naming a decision record of the subject being erased, which it clears; `SELECT`, `INSERT` and `DELETE` on `erasure_request`; `SELECT` and `INSERT` on `erasure_replay_missing`; `SELECT`, `INSERT` and `UPDATE` of the decision on `erasure_candidate`; `INSERT` on `history`; `SELECT` and `INSERT` on `history_segment`, and `UPDATE` of its `last_seq` and `ends_execution`; `SELECT` on `safe_mode`; `SELECT` and `UPDATE` on `journal_head`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published mark; `SELECT` on `journal_refused`; `EXECUTE` on `pg_control_system()`, `journal_entry_superseded()` and `result_held()`; the lookup keys; the key-encryption key, used only by `erasure reconcile`; the privacy journal key; append and read access to the published-head sink, and no delete; and its own CDR client credentials holding only the CDR's existence-check scope |

`ferrotask migrate` runs under the schema owner's credential, which owns
every table, and takes the application journal key for the settings
entries it commits (section 25.11). It holds append and read access to the
sink, and no delete, for the publisher it runs before it exits.

The signer reads `history` because it builds each anchor and each
checkpoint from the chain rows, and because the row-level policy checks
its inserts against them. It reads `approval`, `automation_grant`,
`deployment`, `halt`, `setting` and `user_mapping` because the state
checkpoint restates every row of them in force, and it writes none of
them. The application, privacy and signer roles read and update
`journal_head`, insert into `journal_outbox`, read `safe_mode` and execute
`pg_control_system()` because each commits journal entries and runs the
check below; none reads another role's tables for it. Each reads the
outbox, sets its published mark and appends to the sink because each runs
the publisher below. The signer inserts into `safe_mode` because a restore
epoch and a fork record enter safe mode (below), and sets the superseded
mark because it resolves a fork. The retention role reads `history_anchor`
because its delete policy tests each row against an anchor.

**Segments and signed anchors.** History is deleted in whole segments only.
A segment is, for one instance, the contiguous run of its oldest rows whose
events are all past their retention period. For a work plan execution it
ends where a closed `HISTORY_SEGMENT` ends, and only once the execution has
ended: the PROC 2.0.0 draft's rule 2 deletes a terminated execution's
history as a prefix of whole segments, and the signer's insert policy holds
it to that. The signer writes one `history_anchor` row per segment before it
goes. The row holds the instance, the range of sequence numbers, the chain
hash of the last row in the range (the chain head at the cut) and the time.
It also holds an OpenPGP v6 signature over those fields by the deployment's
anchor key, the composite ML-DSA-65+Ed25519 of RFC 9980 (algorithm ID 30)
through `ferrohealth-openpgp-pq`, with that key's fingerprint and the
signature's algorithm id (section 26). Every other signature of this
section, on a checkpoint, a restore epoch, a lost-instance record, a journal
entry or a fork record, is made the same way. A row-level security policy,
written by the migrations, limits the retention role's `DELETE` to rows that
meet three conditions:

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
(hourly by default), the signer writes one `head_checkpoint`. It lists
every active chain's head (instance, sequence number, chain hash), sorted
by instance id, and the Merkle root over that list (SHA-256, RFC 6962 §2.1
tree hashing). The signer signs the root, the time, the leaf count and the
previous checkpoint's root, and publishes that signed aggregate head, one
per interval and not one per instance. The leaves stay in the store. A
leaf's bytes are the 16 bytes of the instance id, the sequence number as
eight big-endian bytes and the 32 bytes of the chain hash. Every signed
record (an anchor, a checkpoint, a restore epoch, a lost-instance record, a
fork record, a journal entry) is one JSON object, every hash lower-case
hexadecimal and every time RFC 3339 in UTC with six fractional digits, the
database clock's resolution, which an auditor reads unconverted (EHDS Annex
II §3.2(d)). The signer commits a checkpoint, appends it to the sink under
the sink lock, and only then sets its published mark, once; a run that
cannot reach the sink leaves the checkpoint unpublished, and the next run
publishes it first. FerroTASK's own design.
The destination is a configured append-only sink outside the store: a file
on a file system that enforces append-only (for example `chattr +a` on
Linux), or an object store with object lock in compliance mode, written in
segments that expire with the sink's retention (below). The audit lane of
section 11.5 is no checkpoint sink: `ehds-logging` writes access records
and nothing else. A verifier checks the latest published root against the
stored leaves, and each leaf against the chain row at its sequence number.
Rows deleted from the newest end of a chain then fail the leaf check, and
a changed leaf list fails the root. Rows newer than the latest checkpoint
are covered at the next one, so the interval is the detection window.

**The control-plane journal.** The same sink holds a journal of every
control-plane change (8.1). Each entry type is accepted only under the
journal key of the role allowed to make it:

| Role and key | Entry types |
|---|---|
| application | each artefact upload, with its canonical bytes, a decision module's `authentication` and the hashes of the OPTs it compiled against; each approval and retirement; each grant enabled or withdrawn; each definition's lifecycle move; each halt and its release, the global halt included; each operator's release or discard of a commit point a halt held (25.10); each commit that ended after its subject's erasure (below); each operator's retry of a `commit pending` point (`commit_point_retry`: the commit id, the artefact hash, the operator and the time), whose replay changes no point; safe mode entered and its lift; each `deployment` change, with the version's settings whole; each `user_mapping` proposal, approval and retirement; each runtime setting's proposal, approval, refusal and withdrawal, and each settings migration (25.11); each erasure request from a CDR `erase` event; each contest and each reviewer's outcome on a contested score |
| privacy | each privacy-role erasure request; each confirmation and dismissal of a candidate; the completion of `erasure replay` |
| signer | each restore epoch, which enters safe mode when it is not yet set, and its lost-instance record (below); each fork record of `journal resolve-fork` (below); each gap accepted with `journal accept-gap` (below); each segment anchor and the state checkpoint after it (below) |

The three journal keys are ML-DSA-65+Ed25519 keys (RFC 9980 algorithm ID
30, section 26) distinct from each other and from the anchor key. Each
names its role in its user ID, `FerroTASK <role> journal key`, which
`ferrotask keys journal-key --role <role>` writes. `serve` verifies a
replay, and `verify` the sink's journal chain, against the three roles' certificates, which `ferrotask keys
journal-certificates` writes from the keys into one file the bootstrap
`[keys] journal_certificates_file` names; they are public halves, and the
start is refused when the file does not read, a certificate does not parse
or names no one role, or a role is missing or the same certificate stands twice. A replay refuses an entry signed under any other role's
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
`journal_outbox` row and the new `journal_head`. The outbox row carries
the next sequence number, the previous entry's hash, the store's cluster
identity, the time the change was made and the entry, signed together with
the acting role's own journal key inside that role's process before the
commit. The sequence comes from one transaction-level advisory lock
(`pg_advisory_xact_lock`), taken before the transaction reads
`journal_head`. That lock is the sequence allocator and nothing else, and
the commit releases it. Sequence numbers are therefore gap-free, and
journal order is commit order. A transaction that fails leaves no row and
no entry, and a failed outbox write refuses the change. The cluster
identity is the `system_identifier` of `pg_control_system()` and the
timeline of the current WAL file
(`pg_split_walfile_name(pg_walfile_name(pg_current_wal_lsn()))`). The time
is the database clock's (section 25.4) in the one form of every signed
time (above), `made_at`, signed with the entry, as EHDS Annex II §3.2(d)
and GDPR Art 5(2) ask; a replay and `verify` refuse an entry without it,
and the operator audit (section 12) shows it, unconverted.

**The publisher.** Every server replica runs a publisher. It takes a
second advisory lock, the sink lock, so one replica appends at a time. It
reads the unpublished outbox rows in sequence order, appends each to the
sink and marks it published. It runs right after each control-plane commit
on its replica, on each outbox row any replica or job writes (the
`journal_outbox` notification, section 25.4), again after the
`publish_interval` of the `journal` runtime setting (section 25.11) when a
pass failed, and once a minute at rest. The sink therefore holds only
committed changes, and while a server runs and the sink can be written it
lags the store by the notification's delay, at most a minute when a
notification is lost. Before each append the publisher compares the row
with the sink entry at the row's own sequence:
- no entry at that sequence: the normal case. The publisher appends the
  row when the sink's entry one sequence below has the hash the row names
  as its previous; when it does not, the row is a fork (below);
- the same entry: an earlier publish ended before its mark, or a restore
  lost the mark, so the publisher marks the row and appends nothing;
- a different entry at that sequence: a fork (below).

A store restored to a point between a commit and its mark, or a standby that
lags by the mark, therefore holds rows the sink already has; the publisher
marks them one by one and moves on, so a restore that loses published marks
never wedges it. An entry that enters safe mode is allocated above the
sink's highest and names that entry's hash as its previous, so it appends
once the rows below it are marked. A replayed change (section 25.1) is
applied under its original sequence and its row written already marked; it
never writes a new journal entry, so the sink holds each change once.

Every CLI that writes a control-plane change (`restore-anchor`,
`restore-anchor --lost-instances`, `journal resolve-fork` and the segment
anchor of `anchor sign`, the erasure commands, `keys rotate-lookup` and
`migrate`) commits its entry through the outbox and runs the publisher
before it exits, under the same sink lock. In sequence order that publishes
every unpublished row up to its own, other roles' rows included, each
already signed, so the loss bound holds while no server runs. While the sink
cannot be written, the server retries, reports the backlog in its health
document and refuses every control-plane change except a halt and a safe
mode entry, and a CLI refuses the same changes before it commits. A command
whose append fails after its commit exits with a typed error naming its
unpublished row, which the next publisher run appends. A CDR `erase` event
the feed reader reads during the outage goes to `erase_event_pending` (8.1),
which is no control-plane change, and the reader moves its position past it
and keeps going, so later clinical triggers are not held behind it. Once the
sink can be written, the server journals each pending event's erasure
request in feed order and deletes its pending row in the same transaction.
The unpublished backlog therefore stays within one interval plus the halts
made during the outage. No entry reaches the sink without its store commit,
so the journal has no orphan and needs no void. FerroTASK's own design.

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

- **Segments.** The sink is written in segments, one per `segment_interval`
  of the `journal` runtime setting (a calendar month by default). When the
  interval turns, `ferrotask anchor sign` commits a segment anchor through
  the outbox under the signer journal key, allocated in sequence like any
  entry. The publisher appends each row to the newest segment, and an
  anchor opens a new one. The anchor names the previous segment's sequence
  range, the hash of its last entry and the root of the newest published
  checkpoint, signed as every record of this section is.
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
  sequence, role and entry type. A row of a control-plane table that names
  a superseded entry no longer takes effect, and the publisher skips every
  superseded row. The sink's entry replayed at a superseded row's sequence
  is a row of its own beside it, under the outbox key of section 8.1, and a
  later fork that supersedes that row adds no duplicate key, since its own
  fork record id tells the two superseded rows apart;
- the command signs a fork record under the signer journal key, listing
  every superseded entry, and publishes it to the sink, allocated above
  the sink's highest. A superseded entry that entered safe mode is not
  needed: the fork record enters safe mode when the sink does not yet
  record it, as a restore epoch does.

The operator re-applies through the normal API any superseded change that
is still wanted, and the privacy role makes a superseded erasure request
again before the lift, as the restore report lists it. The publisher then
resumes, and the lift can be published. FerroTASK's own design.

**A gap in the journal.** The sink can be lost, be an older copy, or hold an entry that does not verify. Nothing then says which erasures were made, and the lift is refused. The one way past it is `ferrotask journal accept-gap --by <name> --reason <text> --apply`, which the signer role runs; without `--apply` it says what would be accepted and changes nothing.
Its signed `gap_accepted` entry holds the name as typed, which nothing verifies, the reason, the time from which the sink says nothing, each entry that does not verify with the type it claims, each that verifies and that a replay refused before, so its change is in force nowhere, and each entry a replay refused that the sink has lost too. It enters safe mode when the store is not in it, and it counts for that safe mode alone: a later restore asks again.
The journal then begins again in the sink with the entries the store published and still holds. No chain goes over an entry a replay refused, since the store holds its hash alone: an empty sink begins above the last one, at the first segment anchor there, or at a new one with the state checkpoint after it. FerroTASK cannot see that a sink is an older copy when it still holds every entry the restored store published. The lift then goes through, and the erasures made after the copy are not known. Object lock in compliance mode prevents this. FerroTASK's own design.

**The check.** At every start, on every publisher pass and every scheduler
tick that fires, and in the transaction of every acting request (an evaluation, a timer claim, a
commit, an A2b application, a control-plane change, and each privacy or
signer command), the role compares:

- the store's current cluster identity with the identity `journal_head`
  recorded at the last control-plane commit;
- the store's `journal_head` with the sink's highest sequence. The start
  and the tick read the sink. A request compares with the highest sequence
  its replica last read, which the publisher and the tick refresh; the
  sink only grows, so a stale value never finds a false difference;
- at the start and the tick, the highest entry the store published with the sink's highest sequence. The sink is read first, then the store; when the sink lacks the entry, the start and the publisher read the sink once more, since another process may have published it in between.

The start and the tick also check that the store holds every chain head of
the newest published checkpoint. The check reads the sink's highest
sequence first and `journal_head` after it, in a statement of its own, so
a change published between the two is already visible in the store and
never looks lost; it takes no lock. The same identity, with the
store at or ahead of the sink, no published head missing and no published entry missing from the sink, means no
change was lost. Any difference is a restore:

- a new timeline: a point-in-time recovery, or the promotion of a standby,
  even after lossless synchronous replication;
- a new cluster, which a dump and restore into another cluster also gives;
- a store behind the sink, or a published head the store lacks: a
  file-system snapshot or a base backup recovered without archive
  recovery, which keep the identity;
- a sink that is empty or lacks an entry the store published, as when a snapshot is restored beside another sink.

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
committed changes, each of them in the sink, and section 25.1 replays every
sink entry above the store's `journal_head`. A change committed on the lost
store and not yet published when the store was lost is in neither, and is
gone: at most one publish interval of changes while a server runs (a CLI
publishes its own change before it exits), plus the halts made while the sink
could not be written. Safe mode covers that window. Its global halt holds
wherever a halt was lost, A2b stays suspended, and the restore report states
the window, from the newest published entry to the loss. A lost approval,
grant, upload or mapping change is made again; a lost withdrawal or retirement
is held by the global halt until the operator makes it again before the lift. A privacy-role erasure or a candidate's confirmation lost this way is made again by the privacy role from its own register of requests, before the lift: the restore report states the window to check. A request a feed event queued is read again from the restored position.
A CDR `erase` event parked in `erase_event_pending` during a sink outage is in
neither the sink nor the journal. The reference CDR serves a feed read from a
named position (`?after=`, section 9.3), so the restored `feed_position` lies
below the event and the feed serves it again, and it is not lost. On a CDR
without a positioned feed, a store lost during a sink outage loses that event
until a reconciliation or a privacy-role request finds the EHR again, so a
production deployment needs a CDR with a positioned feed (section 25.1).

**Restore epochs.** A point-in-time restore (section 25.1) brings back
chains whose heads lie behind the last published checkpoint, and new rows
then fork them. After the restore, the signer runs `ferrotask
restore-anchor`: before the server serves, or, when a running server found
the restore itself, once that server is in safe mode (section 25.1). Its
journal entry commits through the outbox like any other. Run before the
server, the entry enters safe mode as the server's would, with the same
allocation and replay window, so the server starts in safe mode even after
a snapshot that kept the cluster identity and left nothing behind the
sink. It reads the published-head sink, which is why the signer holds read
access to it, and finds two heads there: the last checkpoint at or before
the restore point, and the newest published head of any kind. It then
writes and publishes a signed `restore_epoch` with these fields:

- the restore point, the newest instant the restored store holds (a
  history row, a signed head, a safe mode or a setting), so the lost
  window is never shorter than the real one;
- the restored chain heads and their Merkle root;
- the last published checkpoint the restore falls behind: the newest
  checkpoint in the sink that the store still holds;
- the root of every head published after that one that the store lacks,
  which the epoch supersedes;
- the previous head, the root of the newest published head, which the
  epoch chains to as a checkpoint chains to its predecessor;
- the lost window, from the restore point to the time of the restore.

Once the reconciliation of section 25.1 has found the lost instances, the
signer runs `ferrotask restore-anchor --lost-instances`. It appends a second
signed `restore_epoch` record that lists them by instance id, sorted, under
the Merkle root of their 16-byte ids, whose previous head is the epoch's
root, and which the `lost_instance` rows of the safe mode supply. A
safe mode a replica or a restore epoch entered lifts only once the epoch of
that safe mode is written, and `anchor sign` refuses while the store lacks
the newest published head that no epoch supersedes. The published heads therefore
stay one chain: the checkpoints of the lost window, then the epoch that
supersedes them and its lost-instance record, then the first checkpoint
after the restore, whose previous root is the last of those. Verification accepts
a chain that falls behind or forks from a published checkpoint only at a
signed restore epoch that names that checkpoint and whose restored root
matches the restored heads. A checkpoint in a superseded window verifies as
published but is no longer compared with the store. Any other fork is
tampering. The history and decision records of the lost window are gone.
The decision record route answers a decision id from that window with
"record lost in restore at T" (section 11.4): decision ids are UUIDv7 (RFC
9562 section 5.7), so an id the store does not hold whose instant lies in
an epoch's lost window is one of them. The audit lane keeps the
access records of that window, since a restore of the store does not roll
them back.

**Pseudonymised subject identifiers under a separate key.** Every
identifier that resolves to the subject (8.1) is stored encrypted under
that EHR's own key from `subject_key` (AES-256-GCM, a fresh 256-bit key
per EHR on first use, each sealed value naming its algorithm, section 26).
The key row is found by an HMAC of the EHR id under the lookup key, a
deployment secret, and records that lookup key's id. An evaluation makes a
row in a short transaction of its own before its CDR calls, the change lane
the keys of a page of commits in the page's transaction, so a page that
rolls back leaves none. Either takes the subject-key lock in shared mode
(`pg_advisory_xact_lock_shared`), reads the current lookup key id from the
`lookup_key` row, takes the per-subject advisory lock of each EHR (the
first 64 bits of its HMAC under that key) in lock-key order, and finds or
makes every key in one statement that searches under every retained lookup
key, so one EHR never gets two rows, across key versions or replicas. A
lookup-key rotation takes the subject-key lock in exclusive mode (section
25.9), so the current key never changes under an insert; a replica that
does not hold the named key refuses with a typed error. Two EHRs whose
lock keys collide only wait for each other. FerroTASK's own design. The
row seals its EHR id under its own key; other rows name the key by id.

The per-EHR keys are stored wrapped under a key-encryption key that is
never in the database or its backups. FerroTASK takes it through
`ferrohealth-secret`, as a `_file` secret or an environment value, so the
additional information that attributes the data "is kept separately", as
GDPR Art 4(5) requires. Wrapping goes through that crate's `KeyWrap`
trait, whose `LocalKeyWrap` adapter FerroTASK uses: AES-256 key wrap with
padding (RFC 5649), id `aes-256-kwp`, over the key id followed by the key,
so a wrapped key moved to another row does not unwrap. Reading the
database, or a backup of it, gives ciphertext and wrapped keys only. The
hash chain is computed over the stored ciphertext. A sealed value is the
12-byte nonce, the ciphertext and the 16-byte tag, and its additional data
is the key id and the `table.column` the value belongs in, so a value moved
to another row or column does not open.
The key-encryption key and the lookup keys are written as 64 hexadecimal
digits. The explanation view and the decision record route (section 11.4)
decrypt with the EHR's key under the caller's access.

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
  no `work_plan_execution`, is reconciled too. It logs each unwrap in the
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

How the job does it (`ferrotask_store::reconcile`, the CDR crate's
`existence` module): each unwrap is a `subject_key_unwrapped` record in the
key's own history chain, committed before any id leaves the store, and
each change of a key's answer is an `existence_checked` record holding only
the status. A `deleted` or `unknown` answer raises a candidate when the
status differs from the last recorded one or no candidate of that status
was ever raised for the key, which gives the rules above. The check's URL
is the ITS-REST base URL of the `cdr` setting without its two last
segments, then `extensions/v1/admin/ehr-existence`, as the reference CDR
lays out its routes; a `404` there is a CDR without the check. The identity
is `[credentials.privacy_cdr]` (section 25.11): the token endpoint or
issuer, the client id, the `private_key_jwt` key file, and the roots the
CDR's certificate is verified against; the grant asks for
`__ferroehr.ehr_existence` and nothing else. A failed check fails the run
after every other batch has run, so the next daily run retries. Our own
design.

**What the privacy role sees before deciding.** For each candidate:

- the existence status, and the CDR's deletion time and audit reference
  where it gave them;
- when the check ran, and whether a feed `erase` event for that EHR was
  received;
- the number of FerroTASK instances linked to the key, running and
  finished, with their artefacts and states.

No clinical value is shown; `erasure reconcile` prints this view for every
undecided candidate after its run. The privacy role confirms with
`ferrotask erasure confirm <candidate> --cdr-reference <ref> --by <id>`,
which queues the erasure and records the reference, or dismisses with
`ferrotask erasure dismiss <candidate> --reason <text> --by <id>`, `--by`
naming the privacy officer. Each is journalled under the privacy journal
key and recorded in the key's history as `candidate_confirmed` or
`candidate_dismissed`, and the audit lane records it (section 11.5).

**A CDR without the check.** ITS-REST 1.1.0 has no existence check. On a
CDR that offers none, `erasure reconcile` raises no candidates at all, and
erasure comes only from the feed `erase` event or a privacy-role request.
On a CDR with neither a feed nor the check, every erasure is a
privacy-role request.

One erasure abandons the subject's running executions with a history record. It deletes the operational rows (`task_plan_execution`, `item_execution`, `scope`, `timer`, `commit_point`, `subscription`, `occurrence`, `watch`, `watch_reread`, `worklist_item`, `proposal`, `hold`, `dispatch`, `change_set_member`) of every execution of that EHR, finished ones included, and destroys the EHR's `subject_key` row (crypto-shredding).
The history keeps its rows, so every chain still verifies. What remains in FerroTASK's store is:

- ciphertext under a destroyed key (the identifiers, the sealed
  `work_plan_execution` record with its link to the EHR, the opt-in value
  snapshots);
- random key and instance ids that resolve to nothing in the store.

The erasure record names only the destroyed key's random id. It opens a history chain of its own whose instance id is that key id, so a key made only by a CDS Hooks or API evaluation, with no instance, has its erasure recorded too, and the id resolves to nothing. The privacy role reads none of the operational tables, so its deletes carry no condition of their own and the row-level policies alone hold them to the erased subject.
FerroTASK's own design.

**A patient of a group execution.** A group execution has no key of its own. Each record that names a patient is sealed under that patient's key: the key of the EHR it names or, for a focus that resolved to no EHR, the key of the `PARTY_REF` itself, linked to the EHR's key once the focus resolves (`subject_key_link`) and destroyed with it.
The erasure ends each of the erased patient's items in a group execution. An open one moves to `abandoned` with a `TASK_TRANSITION_EVENT` in the clear whose reason is the local code `erased`; its scope and every scope inside it are left, and their timers, subscriptions and watches disarmed. Every item of the patient becomes a tombstone in the clear that keeps its id, item id, state, the outcome `erased` and its end time, and nothing personal.
The rest of the group runs on. The PROC 2.0.0 draft's "Aggregate state" counts a member as succeeded when it completed or is not required, so an erased member counts as one that ended without succeeding, and one that is not required is ignored. The privacy role neither reads nor moves the other patients' records, so it queues each member it ended in `erased_member`, and `serve`'s scheduler runs the engine's step after the move for it under the service identity, which settles the group's aggregate state.
The patient's history rows stay as ciphertext under the destroyed key, so the chain and its hashes verify. `read_history` returns each as an `erased` placeholder with its sequence, event class and time, and the recomputation of timers skips it and relies on the tombstone. An erasure replayed after a restore (section 25.1) ends the member again. FerroTASK's own design.

**What FerroTASK's erasure does not reach.** Each entry FerroTASK committed carries the instance id in its `ENTRY.workflow_id` (section 9.4). That entry is the CDR's record, and while the CDR keeps it, the instance id still links to the EHR there. The CDR's own erasure removes that link. FerroTASK never updates or deletes a committed entry (the never-list, section 10.4). An erasure deletes the subject's commit points, so once the erasures are replayed after a restore, none of them writes a composition of an erased subject again.
*A commit in flight.* The erasure does not wait for a commit whose CDR call is running. That composition may reach the CDR after the erasure. It is then the CDR's record, as every entry committed before the erasure is, and the CDR's own erasure removes it. FerroTASK keeps no point and no version of it, and writes it no second time. When the composition reached the CDR, or the CDR gave no answer that tells, the commit lane logs the point's id and journals a `commit_after_erasure` entry with that id and `reached_cdr` (`yes` or `unknown`), and nothing else of the patient; the journal takes it in safe mode and during a sink outage. What an operator does with it is in `docs/backup-and-restore.md`. A performer's commit in flight ends the same way in the CDR: it may hold the entry, and the transition is refused because the task is gone. No journal entry says so.
*Later processing.* An erasure removes what FerroTASK holds and does not stop later processing. While the CDR serves the EHR, its next event or a CDS call makes a new key and new records. A controller that wants no further processing deletes or restricts the EHR in the CDR. FerroTASK keeps no list of erased patients, since that list would itself identify them.
*Writers and the erasure.* Every transaction that writes a row sealed under a key into `work_plan_execution`, `item_execution`, `context_value`, `change_set_member` or `commit_point` holds that key's `subject_key` row `FOR KEY SHARE` and is refused when the row is gone: a foreign key does it for `commit_point`, which goes with the key, and a trigger for the others, whose rows may outlive it. A re-evaluation holds the key from the moment it takes its mark. The erasure abandons the running executions, then `hold_erasing_keys()` locks the group executions the subject is a member of and the key's row `FOR UPDATE`, which waits for every such writer; it abandons what was created meanwhile, deletes, and journals its request last. So a row written beside it goes with it, and none is written after it. The executions come first because a writer locks an execution before its key, and the journal comes after the last row an erasure can wait for, so that no other entry, a halt included, waits behind it.
*A point that does not open.* The commit lane sets it aside alone, in the claim that found it, logs its id with its execution or decision, and goes on with the others. The class says why. `key_destroyed`: the key is gone; the point is `held` and may be discarded. `unreadable`: its values do not open, but the key is there, so it belongs to a living patient. It is `held` until an operator decides. Do not discard it before you have found the execution or decision it came from and made its result again; the discard does not ask the CDR, so check there first whether the result was already written. The usual cause is a damaged row. `other_key_encryption_key`: the subject key is wrapped under another key-encryption key than the configured one, as after a change of that key; the point waits in `commit pending` and is tried again. `subject_key_unopened`: the subject key names the configured key-encryption key and does not unwrap, while that key opens another subject's; the point waits in the same way. When the key-encryption key opens none of up to three other subject keys that name it, it is the wrong key: the lane says so, claims nothing and sets nothing aside, and every point stays due until the right key is back. Each point set aside stands in the operator's queue (section 12) with its class and the execution or decision it came from.

**Backups.** A backup taken before an erasure still holds the wrapped key (section 25.1). The key-encryption key is outside the backup, but a backup together with it could still decrypt. An erasure is therefore complete in FerroTASK's store when the last base backup and archived WAL that hold the wrapped key have expired. The backup horizon is recorded in the `retention` runtime setting (section 25.11) and defaults to 35 days, so by default that is 35 days after the run. After a restore that brought the key back, the period runs again from the erasure replay.
Until `erasure replay` has run, a restored store opens the erased patient's records again, since the server holds the key-encryption key. The API answers in safe mode, so the operator runs the replay before users are let in. The lift is refused while the store holds a key an erasure names (section 25.1). For a CDR `erase` event parked in `erase_event_pending` during a sink outage, the replay reaches it only on a CDR with a positioned feed, as "What a restore can lose" above and section 25.1 say.

## 9. The CDR

### 9.1 One port

Every read and every commit goes through one port, a trait in the engine
core:

- resolve a subject to an EHR id (`GET /ehr?subject_id&subject_namespace`);
- register a stored AQL query
  (`PUT /definition/query/{qualified_query_name}/{version}`);
- run a stored query at its version
  (`POST /query/{qualified_query_name}/{version}`), never ad hoc AQL;
- read a composition at a version (`GET /ehr/{ehr_id}/composition/...`);
- fetch an OPT (`GET /definition/template/adl1.4/{id}`,
  `GET /definition/template/adl2/{id}`);
- commit a contribution (`POST /ehr/{ehr_id}/contribution`).

The production adapter is the generated ITS-REST 1.1.0 client of
`openehr-its` (`rest-client`). The testkit's adapter answers from fixture
files with no server, so the PROC and CDS conformance cases run in unit-test time. The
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

### 9.2 Data requirements over AQL

A CDS `DATA_REQUIREMENT` (the CDS draft's "Data requirements and the
retrieve", which the Task Planning draft reads for its watches) is checked
once at load and compiled into one AQL query (`ferrotask_engine::retrieve`).
The query is built as an `openehr-query` syntax tree and printed by
that crate's canonical printer with no string joining, and it reads every
candidate entry of the requirement's archetype in one EHR, parameterised by
EHR id. Every path is checked at load against the deployment's operational
templates. A window or a currency adds the draft's time predicate, whose
literals each request fills at its instant. The query is ordered by the version uid and read in pages until a short page (draft "Paging"); the engine applies the subject, the version, the window, the currency, the selection, the uncertain-row rule, the order, the reduction and the cardinality.
**Whose entry, and which version.** The retrieve decides both before the window, so every CDR gives the same answer; a predicate in the AQL only narrows. An entry counts when `ENTRY.subject` is a `PARTY_SELF` or a `PARTY_RELATED` coded `openehr::0` (self); every other one is counted as `other_subject`. A definition that reads below an entry's `subject` is refused at load.
A composition is read in its latest version when that is 532, and otherwise in the nearest 532 version below it; 523 and 800 end the search. RM Release-1.1.0 knows 532, 553 and 523; 800 and 801 come from RM development and TERM Release-3.0.0. A requirement's query names every version that holds an entry (`VERSION o[ALL_VERSIONS]`), so a draft that dropped the entry hides no finished version. Each composition it names is read once at its latest version, which brings state and content in one call (ITS-REST 1.1.0, `versioned_composition_version_get_at_time` with no time), and only below a version that is not finished are more read, by `preceding_version_uid`.
When only entries of a version that is not 532 remain (553, 801, 800, another state or none), the value is unknown (`only_unfinished`), for one value and for a list, and the evaluation counts what was left out by reason. The rules are the CDS draft's (master06), our own design.
A terminology function in a selection is never compiled into AQL either:
the engine evaluates the selection on each row after the read (5.4).

A Task Planning `QUERY_CALL` runs only the stored query its `query_name`
and `query_version` name. The AQL a data requirement compiles to is
registered as a stored query when its artefact is deployed, through `PUT /definition/query/{qualified_query_name}/{version}`, in the
namespace `eu.ferrotask` under the hex SHA-256 of its AQL text, at version `1.0.0`, as every stored query FerroTASK registers: a changed text is a new name, so an upgraded server never runs the old text and is never refused for it. A plan that names a template registers with them the query a performer's commit asks for its key with (9.4); the commit lane registers the engine's own. A start registers the queries of the current deployments in a lane of its own; an evaluation whose query is not registered yet fails and says so. A
`409` is a
registration only when the stored version reads back the same text, and a
failed registration leaves no deployment. The retrieve runs only that
stored version, and the CDR port has no ad hoc query. FerroTASK's own
design.

### 9.3 Change detection

ITS-REST 1.1.0 defines no subscription or change feed. **Decision:** FerroTASK
reads the reference CDR's change feed where the deployment has one, and polls
with AQL where it does not. The change feed is the reference CDR's own design:
a `read_change_feed` grant names a reader whose cursor moves over the CDR's
event outbox. FerroTASK's adapter is labelled as an extension. AQL polling
over `commit_audit/time_committed` is the portable baseline every ITS-REST CDR supports. It reads `VERSION v[ALL_VERSIONS]` with the lifecycle state, so a version finished between two polls is seen below a later draft. A 532, 800 or 523 version is a change; a 553 or 801 one marks no module, starts no evaluation and re-reads no watch.
The change feed's event carries no state, so the lane asks the CDR for the states of the contribution's versions, by a stored query under its own scope (9.5), before it acts on it. A change event names an EHR and a composition; the
change lane matches it against the watch index below, and the engine
reads again each watched variable it can affect. FerroTASK's
own design, the same split FerroBRIDGE's ETL makes between its batch path
and its change-feed adapter.

**The watch index.** The PROC 2.0.0 draft ("Data requirements and change
detection") keeps the watches in one index keyed by EHR and archetype id
across all executions. FerroTASK's `watch` table holds one row per
requirement of an `on_change` external variable: the `subject_key` id of
the EHR it is read against, the requirement's archetype id and optional
template id, and the variable. A watch is armed in the scope of the item
that needs it and disarmed when that scope is left, like a timer (section
7.5), so the watches in force stay bounded by the open items. The change
lane's sink names the archetypes the deployed operational template of each
changed composition roots, looks up the live watches of the event's EHR on
them, by its index under every retained lookup key, and records each match
once per contribution in `watch_reread`, the variable to read again. A
change of an archetype no watch names records nothing and reads nothing
(`ferrotask_server::watch`). The re-read below reads the variable again,
records its `RECORD_EVENT` and evaluates the conditions that read it. The
storage is FerroTASK's own design.

**The re-read.** A variable is due when a re-read of it is pending or a
watch's `stale_at` has passed. The re-read reads it through its populating
call (`ferrotask_store::populate`): a `QUERY_CALL` runs its stored query
with `ehr_id` bound to the EHR the value is read against, and a non-decision
`SYSTEM_CALL` goes through the system caller port. For each requirement with
a `currency` it then runs the requirement's stored query, takes the newest
matching entry's anchor time (CDS 3.0.0 draft master06, "Time window and
anchor") and keeps in the watch's `stale_at` the instant that entry passes
the currency, or nothing when it already has. One transaction stores the
value with its `RECORD_EVENT`, removes the re-reads the read answered and
marks `stale_at`. A read that fails writes nothing, so its re-reads stay
pending for the next pass. The engine then re-evaluates only the armed
conditions that read the variable, directly or through a context expression
(`ferrotask_engine::change::reread`). Our own design over the draft's rule.

**A grant narrower than the poll asks.** The poller's token asks for its
change query and for the read scope of each watched template. The
authorization server may grant less (RFC 6749 §3.3), and a template whose
read scope it narrowed away answers no rows and no error. The poller
compares the scope the token response names, or the requested scope when
it names none (RFC 6749 §5.1), with its request. It logs a warning naming
each template the grant dropped, and the `cdr_poll_scope` readiness
indicator stays degraded, naming them, until a grant covers them. Our own
design.

**What the feed needs on the CDR.** The feed reader reads under FerroTASK's
service identity. On the reference CDR that identity's `AGENT`, which the
CDR finds by its issuer and client id, holds a `read_change_feed` grant
naming the reader, and `[authz.grants] allowed` admits `read_change_feed`.
Both feed routes (`/extensions/v1/admin/outbox/{reader}` and its `ack`) need
the scope `__ferroehr.outbox`, which the product scope does not reach. With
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
absent. A data requirement reads the EHR's whole state, so the EHR's next
event or timer re-evaluates over everything FerroTASK may then see. FerroTASK is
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

**FerroTASK's own position.** The CDR keeps a cursor per reader, moved only by
an acknowledgement, and serves the events after it. FerroTASK never treats
that cursor as its position. It stores its own in `feed_position` (section
8.1), per feed domain, and moves it in the same transaction as the effects of
the events up to it. It acknowledges only events it has processed. The CDR
prunes a row once it is older than `[record.change_feed] retention` and at or
below every reader's cursor; the reference CDR's default is `42d`, chosen to
cover a 35-day backup horizon plus the reader's lag and the time a restore
takes. FerroTASK cannot read that setting, so the deployment guide states it
as a deployment requirement: the retention is at least the store's backup
horizon (35 days by default, section 25.1) plus a week. Under that requirement
an acknowledgement never lets the CDR prune a row a restore could need.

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
document (the `cdr_feed_gap` indicator, degraded naming the domain and the
oldest retained `seq` until the process restarts) and in its log.

**In safe mode** the reader moves no position. It scans each domain from
the higher of its position and the last `seq` it scanned, takes only the
`erase` events and records how far it scanned. An `erase` event waits as an
`erase_event_pending` row until the journal replay of step 2 of section
25.1 is complete, and is then journalled under the application key, which
safe mode takes from that point like the privacy role's erasure steps.
After the lift the reader reads from its position again, the lost window
included, so its commits re-trigger the plans; an `erase` event already
pending or requested queues nothing more, and one for a key the erasure
replay shredded finds no key. Every safe mode marks the floor of each
domain it scanned to be read, so the reader reads the floor once after the
lift, before its first acknowledgement. FerroTASK's own design.

### 9.4 Commit points

Results go to the CDR at named points:

- the entries of a task that commits to an EHR (PROC 2.0.0 draft,
  `TASK.commits_to_ehr ()`), made by its performer;
- the output of a system task;
- a decision module's output the automation policy lets through;
- a work plan execution's termination record where the artefact asks for
  one.

Only the engine's own
commits are stored as commit points (below). The mechanism is
`ferrotask_cdr::commit`: the key, the composition and one attempt.

- **What is committed:** standard RM 1.1.0 compositions built from the
  customer's templates; no TP class is committed. A composition is built
  through the template's Web Template with `openehr-sdt` and checked as an
  RM instance before it is sent, so a malformed composition is refused in
  FerroTASK with its path, before the CDR sees it; no refusal names a
  value. Every entry carries the commit key in `ENTRY.workflow_id`, which
  the PROC 2.0.0 draft ("Relationship to the openEHR RM") names for the
  task execution that produced it: an `OBJECT_REF` with namespace
  `ferrotask`, type `TASK_EXECUTION` and a `GENERIC_ID` of scheme
  `ferrotask-commit-key`. A decision module's output names the module in
  `CARE_ENTRY.guideline_id`, an `OBJECT_REF` with namespace `ferrotask`,
  type `DECISION_MODULE` and a `GENERIC_ID` of scheme `ferrotask-artefact`
  whose value is `<module id>::<sha256>`. A composition with no `ENTRY`, or
  with a `GENERIC_ENTRY`, which has no `workflow_id`, is refused.
  `TASK_TRANSITION_EVENT.entries` records the committed entries forward
  (PROC 2.0.0 draft, "History model").
- **Templates and the key.** FerroTASK owns
  `ENTRY.workflow_id` on every entry it commits. A template that constrains
  `workflow_id` on any entry, or removes it with `existence matches {0}`,
  cannot carry the key, so it is refused as a commit template with the
  entry's path (`CommitTemplate::new`), and the RM instance check refuses a
  composition whose key the template would not admit. FerroTASK never
  commits a composition without its key. FerroTASK's own design.
- **The artefact reference on an `ADMIN_ENTRY`.** In RM 1.1.0
  `guideline_id` is an attribute of `CARE_ENTRY` only; `ADMIN_ENTRY`
  inherits `ENTRY.workflow_id`, which carries the commit key below, and has
  no guideline attribute. **Decision:** for a decision module's output
  committed as an `ADMIN_ENTRY`, the module reference goes in
  `LOCATABLE.feeder_audit`: `originating_system_audit.system_id` is
  `ferrotask` and `originating_system_item_ids` holds one `DV_IDENTIFIER`
  with issuer `ferrotask`, type `cds-module` and id `<module id>::<sha256>`.
  `FEEDER_AUDIT` is the RM's record of where data in an entry came from
  ("the origin of data that have been transformed into openEHR form", RM
  1.1.0 Common IM, `FEEDER_AUDIT`), and a rule output's origin is FerroTASK
  running that artefact. `LOCATABLE.links` was rejected because a `LINK`
  target is a `DV_EHR_URI`, which cannot name an artefact outside the EHR,
  and `ENTRY.other_participations` because a participation names a party,
  never an artefact. FerroTASK's own design.
- **An unattended score.** A present value of a `score` output that passes the run-time checks of section 10.3 is written into the node its `target_template_id` and `target_path` name (CDS 3.0.0 draft master09, `OUTPUT_DEFINITION`) through the approved OPT of that template, with the deployment's language and territory (the `locale` setting) and the service identity as composer, and the composition's category when the template admits one code. The commit point belongs to the decision record, its key `<cause>::<output>::score::1`, and it re-checks the composition's entries by action class and RM class before it is written (`automation::commit`, `Mode::Score`, under the proof only `automation::run` makes). The point carries the act's `UNATTENDED_ACT_RECORD` (master10); in the transaction that records the committed version, the commit lane completes it with that version and appends it to the decision record's chain (master03). Before each write the lane runs the run-time checks of section 10.3 again in the transaction that claims the point, on the program the artefact was last approved with: a point whose authorisation has ended since its intent writes nothing and is held with the refusal class `unauthorised`, for an operator to release, which checks again, or discard, and its act record joins no chain. Its row is erased with the subject's key. FerroTASK's own design under owner decision 9.
  **The key comes from the cause, so the same data gives the same score once.** `<cause>` is a UUID of version 8 (RFC 9562, 5.8) with the first bits of an HMAC-SHA-256 over the module's content hash, the output, the uids of the versions the evaluation read, in a fixed order, with those of the deleted and inactive versions that ended a search, and the written value. A draft passed over is no part of it, and neither is a score of the module itself: a module that reads the entries it writes would otherwise find a new cause in each. A cause that made the newest score of the subject, the module and the output is not written again, so a change read twice, a new task or a second replica gives no second one. When another score has taken its place, the same cause is written once more under the next iteration of its key (`::score::2`): the value goes from A to B and back to A when an entry leaves a time window, is deleted for good or is restricted, when a module is rolled back, or when a setting is set back, and B must not stand as the newest. Another version of the module counts as the same module unless a deployment still serves it. A discarded score stays away, and the one below it counts as the newest. Two replicas never evaluate one subject at once: a mark is taken with the subject's key row locked. A score a person deleted does not come back until its data, its value or the module changes. After a restore the store knows only what the backup held: when B lies in the lost window alone, the first A is adopted and B stays the newest in the CDR until something changes. Who deleted one by mistake restores it in the CDR. The HMAC is keyed from the subject's own data key, since a plain digest of a score's few values could be guessed by whoever reads the key in the CDR. That key is in the backup and a new key-encryption key wraps the same one, so the cause keeps its key; once an erasure has destroyed it, nothing is evaluated and nothing is written.
- **Idempotence:** ITS-REST 1.1.0 defines no idempotency key. Every commit
  puts a deterministic key (work plan execution, task path, commit point
  name, iteration), rendered `<execution>::<path>::<point>::<iteration>`,
  in the `workflow_id` it commits. For a task's commit the path is the
  task's item id and the iteration its execution number, so the key names
  the task execution (`ferrotask_server::task::key`): point `entries` for
  a performer's entries, `output` for a system task's output. For an engine commit, FerroTASK writes the commit
  point's intent with that key and then, before every write, the first
  included, asks the CDR by AQL whether a composition with that key exists.
  The question is one stored query, registered like a data requirement's
  (9.2) and named by the hex SHA-256 of its text: `SELECT DISTINCT
  c/uid/value FROM EHR h[ehr_id/value=$ehr_id] CONTAINS VERSION
  v[ALL_VERSIONS] CONTAINS COMPOSITION c CONTAINS ENTRY n WHERE
  n/workflow_id/namespace = 'ferrotask' AND
  n/workflow_id/id/value = $commit_key`.
  A found composition is adopted: its first version with the key is recorded as the outcome
  and nothing is written. After a write the key is read back once, so the
  outcome is always the version the CDR holds; a key that reads back on
  two compositions is a typed failure. The question reads every version of a composition, so a key found only below a deletion counts as committed: a person removed that composition, and nothing is written (RM Release-1.1.0, Common IM, 6.3.2: a deleted version has no data).
  **After a restore the CDR's silence is no proof.** The question does not see a composition the CDR deleted for good or one restricted for the service identity (section 11.3), so it cannot tell those from a key never written. An execution older than a restore can derive a key it committed under in the lost window (section 25.1). For a point of such an execution the engine writes nothing by itself: a composition found is adopted, and otherwise the point is held with the refusal class `restored` until an operator releases it, once the record shows the entry is wanted, or discards it. This holds for every engine commit of that execution until it ends, since no answer of the CDR shows which of its keys the lost window used. The same holds for a point that was in the backup, whether the lane reached it before the lift or not, and for a score whose newest input is older than the restore, or of a time the CDR does not say (`commit_point.caused_at`): the lost window may have written it, under the same key or under that of a subject key the restore lost. A release counts only when it was taken after the newest restore epoch (`commit_point.released_at`). A release the journal replay applies was taken before it. An execution made after the restore and a score with a newer input derive no key of the lost window.
  The commit lane claims points by lease: a short transaction names the replica and the instant its lease ends (`claimed_by`, `claimed_until`) under `FOR UPDATE SKIP LOCKED` and commits, the CDR calls run with no transaction open, up to the `cdr` setting's `commit_in_flight` (8 by default, at most 64) side by side per replica, and each outcome is recorded in a transaction that holds the lease and ends it. A replica that dies mid-call leaves its points to the next claim once the lease ends (two minutes), and that claim asks the CDR for the key first. FerroTASK's own design.
  A performer's commit asks the same question before it writes, of latest versions alone: a performer who works a task again after a deletion writes a new composition, which is that person's act. No key stands in the record on two compositions. FerroTASK's own design. The `workflow_id` is part of
  the CDR's record from the moment of commit: it is erased by the CDR's own
  erasure (section 8.5).
- **Who commits.** An A1 `logistics` output, an A2b output, the output of
  a system task and a termination record are the engine's commits, made
  with no person's action. Each is a stored commit point and commits under
  the service identity (9.5). A task's capture data set and a performed
  task's entries are a performer's commits; `finish` refuses a composition or an entry of a version that is not 532 with `P-COMMIT`, before it commits. Each is made only inside that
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
  compositions. The CDR port's commit carries new compositions only, so
  no call FerroTASK can make updates or deletes a composition another
  party committed (the never-list, section 10.4).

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
  CDR reads it as a system caller. Each call asks for its own scope (SMART on openEHR, Resource Scopes): a query `system/aql-<name>`, the rows it returns and a version read `system/composition-<template>.r`, a template `system/template-<template>.r`. A requirement that names no template asks for `system/composition-*.r`, since every composition of the EHR is its candidate. A lane whose granted scope lacks one it asked for fails with a typed error and evaluates nothing. The text gives a contribution and an EHR lookup no resource type; the reference CDR asks `system/composition-*.c` and `system/composition-*.r` for them. Section 11.3 says what that identity may
  see, how the CDR's assurance minimum treats it, and what its reads may
  lead to. The erasure reconciliation of section 8.5 runs under the privacy
  role's own CDR client identity, not this one.

A performer's commit names the performer as the committer in
`AUDIT_DETAILS`, by the issuer and subject of their token with no `type`. Every engine commit runs under the service identity, and
the CDR names that identity's `AGENT` as the committer (FerroEHR
`app/ferroehr-rest/src/extensions/access/authn/party.rs`,
`committer_identity`: a system caller commits as its client's party). The
contribution states that committer named by the service identity's
`client_id` alone, since the CDR refuses a stated committer that names more
than its own (FerroEHR book, "Who is the committer"). No shared account and
no person who did not act is named. A client-credentials
token carries no RFC 8693 `act` claim, so the audit description carries
that chain instead: the decision record id and the artefact hash, and for
an A2b commit the grant id and the approving person. Anyone reading the
record sees that a rule wrote it (section 10.5).

## 10. The automation policy

This section is the owner decision of 2026-12-09 (decision 9) as built,
over the two drafts that carry it. Its ground has four parts:

- the CDS 3.0.0 draft's "Automation ceiling and action classes" (master03):
  every output, action and card carries an action class from a closed list,
  a module declares its automation ceiling, and exactly one act may run
  without a person, under a grant, with the automation refusals of master13;
- the PROC 2.0.0 draft's "Engine moves, confirmation and the never-list": a
  move the engine derives from patient data is a `PROPOSAL` a person
  confirms, and the never-list holds every engine move whatever the
  definition says;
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
every unattended path. The drafts state the rules, and how the engine
enforces them is FerroTASK's own design.

### 10.1 The classes

| Class | What | Default |
|---|---|---|
| **A0 bookkeeping** | creating and activating executions on a person's request, transitions caused by performer input, timers, history, the worklist index | on |
| **A1 logistics** | notifications, reminders, worklist items, scheduling proposals, the engine's moves on workflow data alone (a timer, a transition, plan state), and unattended `SYSTEM_CALL`s of a `SYSTEM_REQUEST_TASK` to an operation classified `logistics` (section 7.6); triggered by time or a workflow event only, except the built-in internal read `cdr.aql` and a `DECISION_CALL`, which run on any trigger (below) | on |
| **A2a proposals** | every action and card of a decision module (a `draft_entry`, a `plan_activation`, a card and its suggestions), every output a person must act on, and every engine move derived from patient data: an enable, a choice, an exit or a state trigger whose condition reads a patient-derived variable, and any move that follows from a decision task's output, each a `PROPOSAL` (section 7.3); notifications and reminders triggered by patient data | on |
| **A2b unattended acts** | two acts, each under a grant: committing a present value of a module output classified `score` as the `OBSERVATION` or `EVALUATION` its target names (CDS master03, owner decision 9), the one unattended commit to the EHR; and applying a patient-derived task priority a work plan grant names (PROC 2.0.0 draft, "Task priority"; section 7.7), which commits nothing | off; on only with the ceilings, a grant, the controller's recorded basis and the deployment switch (10.2) |
| **Never** | the list in 10.4, which includes cancelling tasks and a choice on patient values unattended | refused in the engine |

An action is classified by three facts the engine checks without knowing any
clinical meaning:

- **The action class of each output, action and card.** The module carries
  it (CDS master03; master09, `ACTION_CLASS`), from a closed list: `order`,
  `order_cancel`, `discharge_transfer`, `dose_change`, `score`,
  `observation_note`, `logistics` and `other_clinical`. A new class is a new version of the CDS draft, never a
  configuration value. The non-author clinical approver (10.2) confirms the
  classes at approval, and the approval row records them, so they lapse
  with the hash. Every external operation a plan can call carries one of
  the same classes, declared in the `systems` runtime setting and confirmed
  at approval (section 7.6).
- **The RM class it commits.** `INSTRUCTION` and `ACTION` are orders and
  performed care; `OBSERVATION` and `EVALUATION` are derived clinical data;
  `ADMIN_ENTRY` is administrative. The class is read from the output's
  `rm_class` and target template (CDS master09, `OUTPUT_DEFINITION`), from
  a task's `ENTRY_ACTION` and its data set's template (PROC 2.0.0 draft),
  and from the composition at commit. It is the second check, run beside
  the action class and never instead of it.
- **Its trigger.** Every expression's free variables are classified at
  load as patient-derived (an `EXTERNAL_VARIABLE` populated from the CDR
  through its data requirements or a `QUERY_CALL`, a variable a
  `DECISION_CALL` output binds, a context variable a built-in call binds)
  or workflow (a timer, a transition, plan state). An action that would be
  A1 but whose trigger reads patient data is A2a: it reaches a person as a
  proposal (a worklist item, a notification or a card) and changes nothing
  until that person acts. The PROC draft's confirmation rule applies this
  to the engine's own moves: a move derived from patient data is a
  `PROPOSAL`; a definition that sets `confirmation = none` on one is
  refused at load (rule D10, section 7.3). A2b stays exactly the two acts of the table: an
  output of any other class is a value the caller reads (CDS master03,
  "What may run without a person").

**The internal reads.** The built-in system `cdr.aql` (section 7.6) runs a
stored query on the CDR, and a `DECISION_CALL` evaluates a decision module
through the evaluation service (PROC 2.0.0 draft, "Decision calls"). Neither
has an external effect or commits, and each result only binds the plan's
context variables. The engine calls them automatically on any trigger,
patient data included, and never makes a proposal for the call itself:
within A1 they are the only exception to the trigger rule above. Every
context variable they bind is patient-derived, so what follows from the
result goes through the normal check where it happens. A move that follows
from a decision task's output is a proposal (section 7.3), a configured
operation the result fires is a proposal (A2a), and an entry committed from
it is checked by its action class and RM class at the commit point (10.3).
FerroTASK's own design under owner decision 9.

**Recomputation.** A module with a `score` output is evaluated again for
an EHR only on new inputs: a change event or a poll that touches one of its
data requirements for that EHR (section 9.3), or a new open task execution
of that EHR. Each such input leaves a durable mark in `reevaluation`
(section 8.1) in the transaction that sees it: the change lane marks every
deployed module whose data requirements name a touched archetype, a run of
commits in one statement, and a trigger on `item_execution` marks every module of the task's subject.
`ferrotask_server::reevaluate` takes the marks on the scheduler tick a mark wakes, and
evaluates each marked module under the service identity alone (section
11.3); a value goes through the run-time checks of section 10.3, a present
`score` value that passes them becomes a commit point keyed to the decision
record (section 9.4), a refused value is recorded with the result as its
refusal code (`A-NO-GRANT`, `A-CEILING`, `A-VALUE`, `A-INPUTS` of CDS
master13, FerroTASK's own `ferrotask-retired`, `ferrotask-halted`,
`ferrotask-switch` and `ferrotask-declaration`, and `ferrotask-target`,
`ferrotask-composition` and `ferrotask-commit-check`), and the result is
kept as the subject's decision record. A score's `UNATTENDED_ACT_RECORD`
(master10) joins the record's chain once the CDR holds its composition,
naming the committed version (master10, `committed_version`) and the grant
as `ferrotask.eu::automation_grant.<id>`. An act is held when the
evaluation read an input absent, unknown or from a draft composition
(`A-INPUTS`). A mark whose evaluation fails stays for the next tick. No
specification governs the marks and the drain: our own design.

**The never-list fails closed.** An unattended act of a module is exactly
the one act of the table and passes every automation refusal of
CDS master13 (`A-KIND`, `A-CEILING`, `A-NO-GRANT`, `A-GRANT-BINDING`,
`A-GRANT-WITHDRAWN`, `A-GRANT-BASIS`, `A-VALUE`, `A-INPUTS`);
`ferrotask_engine::automation::unattended` judges each output against them,
and a failed check sends the output to a person with its code recorded.
Every action and card fails `A-KIND`, so a `draft_entry` is committed only
by a clinician under their own identity and a `plan_activation` only by a
person's act. For the engine's own work the checks are:

- the action class is one the automation class permits (`logistics` for
  A1, so an unattended external call is `logistics` or nothing);
- the RM class matches it (`OBSERVATION` or `EVALUATION` for `score`);
- the trigger fits the class; an internal read fits every trigger (above).

The never-unattended classes of CDS master03 (`order`, `order_cancel`,
`discharge_transfer` and `dose_change`), and every
`INSTRUCTION` or `ACTION`, are refused for every unattended commit and every
unattended external call. An external operation with no declaration cannot
be called at all, and a definition that names one is refused at load
(section 7.6). So an output of class `discharge_transfer` committed as an
`ADMIN_ENTRY` is never committed unattended, although its RM class alone
would pass. FerroTASK's own design, on the drafts' rules.

### 10.2 Turning A2b on

A2b runs only when all of these hold (CDS master03, "What authorises an
unattended act"):

1. **The ceilings.** The module's `automation_ceiling` is
   `unattended_derived`, and so is the deployment's ceiling for it. A
   deployment ceiling only limits: it defaults to `proposal`, it never
   exceeds the module's (`L-CEILING`), and it authorises nothing by itself.
2. **A grant on the artefact.** An `automation_grant` row, the governance
   profile's `AUTOMATION_GRANT` filling CDS master03's "authorisation of the
   implementation", names the outputs it covers and is keyed on the
   module's complete identifier, its content hash and the set of OPT hashes
   it was approved against (section 6.8), so any change to the module or a
   template lapses it. A person holding the customer's clinical-approver
   role approves it, with the time, the reason and the customer's risk
   assessment reference. A re-approval of the artefact after an OPT change
   never revives the old grant; A2b needs a new grant on the new key,
   decided afresh. **The approver is neither an author nor the deployer.**
   The authors are those the module's `description` names, the inherited
   BASE `AUTHORED_RESOURCE` metadata (CDS master03, `DECISION_MODULE`); a
   Task Planning definition carries the same metadata (PROC 2.0.0 draft,
   `PROC_DEFINITION`). The store refuses an approver whose identity matches
   any of them, as recorded in the artefact as uploaded, or the person who
   deployed it; an artefact that names no author cannot be granted. The
   uploader is recorded too and may be a different person; an approver
   equal to the uploader is refused as well, so one person never uploads
   and grants alone. Matching a token subject to an author named in free
   text uses a deployment table of author identities, FerroTASK's own
   design. The approval in a published definition, written by the trusted
   signer outside FerroTASK (section 12, #1062), is held to the same rule:
   its approver is no author `description` names.
3. **The controller's recorded basis.** GDPR Art 22 allows a solely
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
   Art 9(2)(g) substantial public interest. The row and the engine spell
   the grounds as the profile's `ART22_GROUND` and `ART9_GROUND`:
   `contract`, `law` or `explicit_consent`, and `explicit_consent` or
   `substantial_public_interest`; the engine refuses any other token. The
   third is a reference to the suitable measures, and the fourth a
   reference to the controller's Art 35 assessment. Art 35(1) requires an
   impact assessment where processing "is likely to result in a high risk
   to the rights and freedoms of natural persons". Art 35(3)(a) names
   automated decisions with legal or similarly significant effect among the
   cases. Whether this processing needs one is the controller's finding,
   and FerroTASK records the reference to it. The engine refuses to enable
   a grant that lacks any of them. FerroTASK checks that the basis is
   recorded and keeps it with every use; it does not judge whether the basis
   holds, which is the controller's responsibility.
4. **The deployment switch.** `unattended_clinical` is `true` in the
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
  their own identity, which FerroTASK never overwrites (10.4). The approver
  can withdraw the grant, and the halt of section 25.10 stops the artefact
  at once.
- **Expressing a point of view.** The controller's privacy officer, who
  answers the data subject's requests (8.5), records the data subject's
  statement against the decision record through the contest route of
  section 11.1. The statement is sealed under the EHR's key (8.5) and joins
  the decision record as a row of its history chain; the contest's journal
  entry carries the same ciphertext.
- **Contesting.** The same route marks the decision contested. A contested
  score goes to the worklist of the deployment's reviewing role, since
  FerroTASK never deletes a committed entry (10.4). The reviewer upholds it
  or commits a superseding entry, and the outcome, the reviewer and the
  reason are recorded, the reason sealed beside the statement.

Each step writes a history record and an access record. FerroTASK has no
patient-facing surface, so a data subject reaches these through the
controller. FerroTASK's own design under GDPR Art 22(3).

### 10.3 Where the engine checks

- **At artefact load:** the module is held to the load rules of CDS
  master03 (`L-AUTOMATION`): an output or action of a never-unattended
  class, or with `rm_class` `INSTRUCTION` or `ACTION`, marked unattended
  is refused; a `score` output needs `rm_class` `OBSERVATION` or
  `EVALUATION` and a target; and a ceiling of `unattended_derived` needs
  at least one `score` output. A deployment ceiling above the module's is refused
  (`L-CEILING`). Load proves only what the class and the RM class show, and
  the commit check below catches the rest. A module that can produce A2b
  acts loads, and its load report lists them.
- **At definition load, for dispatches:** every `SYSTEM_CALL` of a
  `SYSTEM_REQUEST_TASK` names a built-in system or an operation the
  `systems` setting declares, with parameters that match the operation's
  signature, and every `EXTERNAL_REQUEST_TASK` an organisation endpoint it
  configures; the load refuses one that does not, with the element's path.
  The load classifies each dispatch's trigger by the free variables of what
  fires it (10.1) and lists in its load report every dispatch a performer
  makes, every one that runs unattended and every one that becomes a
  proposal (section 7.6).
- **At deployment and approval:** the approver confirms the action class
  every output, action and card carries (10.1) and the declared class of
  every external operation a definition calls (7.6), and the approval
  records the confirmed classes and shows the A2b acts the grant would
  cover. Enabling a grant is refused without the controller's recorded
  basis and the reference to its Art 35 assessment (10.2).
- **At run time:** before an A2b act, the engine runs the automation
  refusals of CDS master13 at the moment of the act: both ceilings, the
  grant for the current module identifier, content hash and OPT hashes of
  its compiled program, its approver and basis, its withdrawal, and the
  deployment switch. A failed check makes the act an A2a proposal (a
  worklist item or a card for a clinician to confirm) with its code
  recorded. The engine also checks that the CDR declared, on its last
  check, that it binds a system caller by every restriction (section 11.3).
- **Every input present.** An A2b output is committed or applied only when
  its value is present (`A-VALUE`) and every input and data requirement of
  the module was read present, and none unknown (6.3), in that evaluation
  (`A-INPUTS`). A list with no row, and a requirement that counts an `unfinished` or `inactive` entry, is not read present. The check runs on the evaluation's inputs, apart from the
  module's logic. If any is absent, for whatever reason (no data, a
  restriction, a `404`), nothing is committed and no priority is set, and
  the decision record names the absent input. A module's own logic can
  never satisfy it, so a derivation that tests `is_absent` (section 6.3)
  can never lead to an A2b commit.
- **At commit:** the commit point re-checks every entry in the composition
  against the policy, by its approved action class and by its RM class. So
  a template that differs from what the load saw cannot carry an
  `INSTRUCTION`, an unclassified output or a deny-listed class through.
- **At dispatch:** before every call, the engine reads the operation from
  the current `systems` snapshot. A missing operation or endpoint, or a
  class or signature that differs from what the approval confirmed,
  refuses the dispatch with its code in `dispatch_refusal` (section 7.6).
  A dispatch whose arguments read patient data is a `dispatch` proposal
  with its arguments frozen; a call of a class other than `logistics` on
  workflow facts is refused as needing a person, and a person starts it
  from the worklist; a never-unattended class is never called unattended.
  A call to the built-in `cdr.aql` is an internal read and runs on any
  trigger with no proposal (10.1); an entry committed from its result is
  checked at commit.

### 10.4 Never allowed

The engine refuses each of these with a typed refusal, whatever the
configuration. Items 3, 4 and 7 are the PROC 2.0.0 draft's never-list
("Engine moves, confirmation and the never-list") and items 1, 5 and 6 the
CDS draft's automation rules (master03, master09):

1. an unattended order, cancellation, discharge or dose change: an
   unattended commit of an output whose action class is never-unattended
   (`order`, `order_cancel`, `discharge_transfer`, `dose_change`),
   whatever its RM class, and any unattended commit of an
   `INSTRUCTION` or an `ACTION`;
2. a commit under another person's identity, or under an anonymous or shared
   account where a person triggered it;
3. completing a task that commits to an EHR by any engine move, a timeout
   included; only a callback `completed` from the party that did the work,
   or a performer, completes one;
4. overwriting, amending or deleting a human-authored entry, or moving any
   record to `entered_in_error`;
5. a pre-approved grant: a grant set by anyone other than a clinical
   approver who is neither an author nor the deployer, or shipped with an
   artefact, or a grant enabled without the controller's recorded basis
   (10.2);
6. hiding an automated output from the explanation endpoint, or defaulting a
   missing input to a value (CDS master04: nothing defaults);
7. cancelling a task unattended on patient values, or moving a person's
   `underway` or `suspended` task other than through a `HOLD` (section
   7.3). A choice derived from patient data is a `PROPOSAL` a performer
   confirms (sections 7.3 and 7.4), and an unchosen branch's body is never
   reached, so a choice cancels nothing. A task whose scope an exit, a
   timeout, a join or the end of its execution leaves ends by the
   scope-exit table of section 7.5, and each of those causes that reads
   patient data is itself a proposal first;
8. an unattended call to an external operation whose declared class is
   never-unattended, or of any class other than `logistics` (section 7.6).
   Such a dispatch is refused with `needs_person` in `dispatch_refusal`,
   and a person starts it from the worklist under their own identity, or,
   when its arguments read patient data, it is a `dispatch` proposal a
   person confirms. A call to an operation the `systems` setting does not
   declare is never made: the definition is refused at load, or the
   dispatch is refused when the setting changed after load (section 7.6).

A clinician may still commit an `INSTRUCTION` through FerroTASK in one action
under their own identity, as a `draft_entry` action invites; what is refused
is the unattended commit.

Each item has engine-level negative tests at load, at run time, at commit
and at dispatch (section 16), including an output of class
`discharge_transfer` committed as an `ADMIN_ENTRY`, which its action class
refuses although its RM class alone would pass.

### 10.5 Recording

Every evaluation writes its decision record (section 8.4), with each act
run without a person as an `UNATTENDED_ACT_RECORD` and each act sent to a
person with its automation refusal code (CDS master10, master13), and every
transition writes its history event. CDS Hooks feedback (accepted,
overridden, the override reason and the accepted suggestions) joins the
record of the card it answers by the card's and suggestions' version 5
UUIDs (CDS master09). The console shows acceptance and override rates per
artefact. A rate near 100 % is the rubber-stamping signal the EDPB-endorsed
guidelines on automated decision-making (WP251rev.01) warn about, for the
customer to review.

## 11. The API surface

No openEHR specification publishes an API for a Task Planning or decision
support engine: ITS-REST 1.1.0 has no Task Planning, guideline or CDS
endpoint. The two drafts define the operations: the PROC 2.0.0 draft's
"Service model" names each definition, execution, task, worklist,
population and subscription operation with its inputs, effect and
refusals, and the CDS 3.0.0 draft's evaluation service (master10, "The
evaluation service") defines `evaluate`, `get_result` and
`data_requirements`. FerroTASK's REST API binds those operations to HTTP
as an openEHR ITS-REST binding (owner decision of 2026-12-12): each draft
carries the binding as its chapter "REST binding (ITS)", which this section
summarises. By the owner's direction of 2026-12-12 the binding has the
openEHR look and feel (class-named paths, events as resources, the
`openehr-*` headers, `ETag` and `If-Match`) without copying ITS-REST. Decision support is openEHR-first: the CDS draft's decision
service is the primary interface, and CDS Hooks 2.0.1 (11.2) is an adapter
onto it.

### 11.1 The REST API

**The binding.** The drafts' REST bindings are served whole, and the
routes beyond them are the governance profile's. The API is served under
`{base}/ferrotask/rest/openehr/v1`, as FerroEHR serves ITS-REST under
`/ferroehr/rest/openehr/v1` and as ITS-REST's own server URL ends in `/v1`.
A platform lists it in its SMART configuration `services` map under
`org.openehr.proc` and `org.openehr.cds` (SMART on openEHR, Services), and
`OPTIONS` on the base answers the ITS-REST System API conformance manifest,
its `Options`, whose `conformance_profile` names each draft's revision and the classes claimed. It is JSON, openEHR canonical JSON over the drafts' classes,
described by an OpenAPI 3.1 document that a unit test holds equal to the
router. The binding follows ITS-REST Release-1.1.0's own precedents:

- **Paths name classes.** Every segment is a draft class, attribute or
  collection name in lower-case snake case, singular, as ITS-REST names RM
  classes (`/ehr/{ehr_id}/composition/{uid_based_id}`). No route uses the
  `$operation` form, which is FHIR's (R4 §3.1.0, Extended Operations) and
  appears nowhere in ITS-REST. Each resource has one address,
  `/<class>/{uid}`: a record names its patient in its own `ehr_id`, a list
  takes `?ehr_id=`, and a `patient/` grant reaches only its launch EHR.
- **A lifecycle move is a `POST` of its event.** A transition, an
  allocation, a status change of a work plan execution, a branch choice, a
  notification, a proposal decision and a hold acknowledgement are posted
  to a sub-collection named after what changes (`/task_execution/{uid}/transition`,
  `/work_plan_execution/{uid}/status`). The body is an `UPDATE_*` class,
  the draft's event class without the attributes the service assigns, as
  ITS-REST's `UPDATE_AUDIT` is `AUDIT_DETAILS` without them (EHR API,
  Create CONTRIBUTION). The event is appended to the execution's history
  and answered `201` with `Location` naming it at
  `/work_plan_execution/{uid}/history/{sequence}`. The event carries the
  verb, since two verbs reach one state from one state (`release` and
  `start_early`, `cancel` and `abandon`) and the history records the
  verb.
- **An attribute with no state machine changes by `PATCH`** of its
  record, a JSON merge patch (RFC 7396) naming one attribute (a task's
  `priority`, `null` clearing a pin, or `business_status`); a definition's
  `lifecycle_state` is a sub-resource replaced by `PUT`.
- **An end kept for audit is a `DELETE`** that records the end and keeps
  the record (a halt released, safe mode lifted, a subscription ended, a
  change request withdrawn), after ITS-REST's rule that the direct methods
  on a change-controlled resource "MUST internally be executed using the
  'native' way" (Overview, openehr-version and openehr-audit-details). An
  artefact's retirement and a grant's withdrawal are rows of its approval
  record, so each is a `POST` (`.../retirement`, `.../approval`).
- **A new record related by a draft attribute is a `POST` to its
  collection** with that attribute: a retry is `POST /task_execution` with
  `retry_of`, a replacement `POST /work_plan_execution` with `replaces`.
- **An atomic batch is a `CHANGE_SET`**, the binding's class after
  ITS-REST's `CONTRIBUTION`: members applied all or none, kept as a record
  and read back at `/change_set/{uid}`. `bulk_transition`, `bulk_assign`
  and `create_execution` for several subjects are change sets.

**Headers and answers.** `If-Match` is required on every request that
changes an existing record; without it the answer is `400` (ITS-REST
Overview, "If-Match and accidental overwrites": "the service SHOULD
respond with 400 Bad Request"), and a stale one answers `412` with the
current `ETag` and changes nothing. `Prefer: return=minimal`, `identifier`
and `representation` are honoured as ITS-REST's "Representation details
negotiation" defines them, `minimal` by default; under `representation` an
event `POST` answers the record after the change. `Location` is sent only
on `201` (Overview, "Location"). Lists take `offset` and `fetch` (Query
API, "Common Headers and Query Parameters"), except the worklist, which
pages by an opaque `continuation` (7.7) and is also searched by `POST` of
its filter class. A request that makes a record for
one EHR names it in `openehr-ehr-id`. On a transition that commits a performer's composition,
`openehr-template-id`, `openehr-version` and `openehr-audit-details` apply
to that commit as ITS-REST defines them, with the committer always the
caller; on FerroTASK's own records the actor is the caller and a
`committer` in `openehr-audit-details` is refused.

**Strong entity tags.** Every record a client changes under `If-Match`
answers a strong `ETag`, `"<uid>::<row_version>"`, which changes whenever
the record changes, and `If-Match` is compared by the strong comparison.
RFC 9110 §13.1.1 says "An origin server MUST use the strong comparison
function when comparing entity tags for If-Match", and under §8.8.3.2 a
weak tag never matches, so the weak `ETag` ITS-REST asks for (Overview,
"ETag and Last-Modified") cannot guard a change. The record has one
serialisation, canonical JSON, so a strong tag is honest. FerroTASK's own
decision, citing RFC 9110; the conflict is upstream report #760.

**Refusals.** Every refusal is RFC 9457 problem details through
`ferrohealth-server`'s `problem` module, as FerroEHR answers; ITS-REST
makes only the statuses normative (Overview, "HTTP status codes"). The
`type` is FerroTASK's, one per status under `https://ferrotask.eu/problems/`.
The extension member `codes` names each `openehr_proc` or `openehr_cds`
code as `{terminology, code}`, `violations` each rule and JSON pointer, a
CDR failure `upstream_status`, `refusal_class` and `cdr_request_id` (never
its body, section 9.1), and a record lost in a restore `restore_point`; a
`detail` names no clinical value, identifier or token. The types, each
with one fixed title (RFC 9457 §4), are `invalid-request` `400`,
`unauthenticated` `401`, `forbidden` `403`, `not-found` `404` (absent or
unreadable), `conflict` `409` (refused by the state), `lost-in-restore`
`410`, `version-conflict` `412`, `unprocessable` `422`, `failed` `500`,
`cdr-failed` `502` and `unavailable` `503`.

**The resources.** Each draft's chapter holds the full table; in short:

| Resource | Routes |
|---|---|
| Definitions | one tree, `/definition/{id}`, for work plan and task definitions and decision modules, each route checked in the `plan-` or `module-` family by the artefact's kind: `POST /definition` loads either, its kind read from the content's `_type` (the PROC draft's `load_definition`, the CDS load of section 6.8), one identifier holding one artefact of either kind, `POST /definition?dry_run=true` validates either without storing (the PROC draft's `validate_definition`, the CDS draft's `validate_module`), answering the `VALIDATION_REPORT` of every rule or `L-` code with its JSON pointer, `POST /test_report` and `GET /definition/{id}/test_report` run the test cases of a posted or a loaded module (the CDS draft's `run_tests`, checked as the dry run and the read), answering the `TEST_REPORT` of each case's differences and its result as the trace, reading no EHR and storing nothing, `GET /definition` lists both, sorted by a `sort` key from its closed set (`uploaded`, `definition`, `kind`) in an `order`, with the PROC draft's `list_definitions` filters, each refused with `P-REQUEST` when malformed (`namespace`, `concept`, `class`, `lifecycle_state`, and `dependency`, a complete `DEFINITION_ID`, only the definitions whose `dependencies ()` name it as their loads recorded it, so the task definition library of section 12 needs no read of every plan), and `kind` (`tp` or `cds`, our own design), each answer naming its lifecycle state, `GET /definition/{id}` reads with its content hash and lifecycle state in its tag, and with `view=load_report` the automation policy's report with each engine move of a work plan or task definition, whether a person confirms it and whether an authorisation lifts that (a priority alone), as the definition rules derive it, and `PUT .../lifecycle_state` moves either under `If-Match` |
| Approvals and grants | records about an artefact, under its path so its family's scope covers them: `POST /definition/{id}/approval` of a row by its `_type`: an `APPROVAL` with the confirmed action classes, an `AUTOMATION_GRANT` naming the `score` outputs of a module or the tasks of a work plan whose patient-derived priority it covers (the governance profile, "Grants on plans"), and a `GRANT_WITHDRAWAL` naming a grant under `If-Match`, which keeps the grant and its withdrawal; `GET .../approval` lists every row and `.../approval/{row}` reads one (a grant's row is `grant-{n}`), and `POST .../retirement` with its reason and risk reference retires the artefact (section 25.10) and keeps it readable; each a separate person from the uploader, the authors and the deployer where section 10.2 says so |
| Deployments | `POST /deployment`, `GET` and `PUT /deployment/{deployment_id}`, `GET .../history` and `DELETE /deployment/{version_uid}`, which withdraws it, versioned as an ITS-REST `COMPOSITION`, each authorised under the scope of the deployed definition's kind, `module-` for a decision module and `plan-` for a work plan, a module's answering the CDS binding's codes (the governance profile, `docs/governance/ferrohealth_governance_profile.adoc`, "Deployments"; section 8.1) |
| Work plan executions | `POST /work_plan_execution` (an individual subject's EHR in `openehr-ehr-id`, or a group subject), `GET` and `PUT` by uid, `POST .../status` for `activate`, `suspend_execution`, `resume_execution`, `cancel_execution`, `abandon_execution` and `mark_execution_in_error`, `POST .../notification`, `GET .../history` (by sequence or history segment) and `.../history/{sequence}`, `GET /work_plan_execution` the one search, by the `POPULATION_FILTER` members and `ehr_id`, answering `query_population` under `view=population`, and `GET /task_plan_execution/{uid}` (sections 7.2, 7.5, 7.8 and 8.4) |
| Groups | `GET /group_execution/{uid}`, `POST .../branch_choice`, `POST .../discretionary_item` (section 7.4) |
| Task executions | `GET /task_execution/{uid}`, `POST .../transition` by a verb of section 7.3's table that a performer may cause, `POST .../allocation` for `claim`, `release`, `assign` and `reassign`, `PATCH` of `priority` (`null` clears a clinician's pin) or `business_status`, `POST /task_execution` with `retry_of` |
| Proposals and holds | `GET /proposal/{uid}` and `POST .../decision` (`confirm_move`, `reject_move`), `GET /hold/{uid}` and `POST .../acknowledgement` |
| Change sets | `POST /change_set` and `GET /change_set/{uid}` |
| Worklist | `GET` and `POST /worklist` (`query_worklist`: the caller's open task executions and proposals, filtered by role and ownership, held to a `patient/` token's EHR and to the EHRs the caller's own token reads in the CDR, each proposal re-checked under that token at list time, 11.3, in the draft's order by `priority`; `openehr-continuation` names the next page; no total unless `count=true`, an upper bound in the `openehr-total-count` header, 7.7) |
| Callbacks | `POST /callback_notification` with a `CALLBACK_NOTIFICATION` from a configured system, authenticated as that system, matched by `correlation_id` alone and accepted only from the dispatch's target (7.6) |
| Evaluations | `POST /evaluation` (`evaluate` for the EHR its `subject` names, with the composition being edited as a draft input: `201` and the result for a request that names its module and whose result is kept, `200` and the result alone when it is not, `200` and one `EVALUATION_ANSWER` per bound deployment for a request with only a `context.trigger`), `GET /evaluation/{uid}` (`get_result` for a caller who reads that EHR, and `?view=explanation`), `GET /deployment` (the descriptors of the deployments that bind a trigger), `POST /decision_record/{uid}/feedback` and `GET /definition/{id}?view=data_requirement` (master10); a deployment's `TRIGGER_BINDING`s choose what a trigger evaluates and what discovery lists |
| Decision records and contests | `GET /decision_record/{uid}` (11.4); `GET /unattended_act?ehr_id=` and `GET /unattended_act/{uid}` by the act's own `UNATTENDED_ACT_RECORD.uid` (master10), `POST .../contest` and `.../contest/{cid}/review` under `If-Match` with the contest's tag (section 10.2, GDPR Art 22(3)) |
| Settings, user mapping, halts | `GET /setting` and `GET /setting/{group}`, the group's settings version in its tag, the group `user_mapping` holding the user mappings; a change to a setting or a user mapping is a `change_request`, effective at once in the classes section 25.11 lets one person change and otherwise decided by a second person (`POST /change_request` naming the group and its new value, under `If-Match` on a setting group's tag, `GET /change_request`, `POST /change_request/{id}/decision`, `DELETE /change_request/{id}` by its proposer; a user mapping's request is named by the mapping's UUID, a setting's by an integer, and a user mapping proposal is never refused or withdrawn, a later proposal replaces it); `POST /halt`, `GET` and `DELETE /halt/{id}` with `id` `global` or an artefact's complete identifier and a release's reason in `openehr-audit-details`, `GET /halt` listing the held commit points and `POST /held_commit/{commit_id}/decision`, and safe mode as the halt `safe_mode`, lifted by its `DELETE` (sections 11.3, 25.1, 25.10, 25.11) |
| Subscriptions | `POST /subscription` with a `SUBSCRIPTION`, `GET` and `DELETE /subscription/{uid}` under `If-Match`, which records `ended_time` and keeps it (PROC draft, "Event subscription"). A subscription needs `admin-subscription` and the subscriber's `execution-<definitionId>.r` for every definition its filter can match (`execution-*.r` when it names neither a definition nor an execution); each subject of the filter is stored by its EHR's key, its `PARTY_REF` sealed under that key, so an erasure takes it out. The delivery lane posts one `EVENT_DELIVERY` per execution to the `https` endpoint, verified against `[credentials.outbound] trust_roots_file`, from the event after the last one recorded before the subscription was made (or from `from_sequence`), in sequence order, and retries each until a `2xx` answer, at least once (rule R17); without `[credentials.outbound]` no subscription is taken |

Outside the binding stay CDS Hooks 2.0.1 under `{base}/cds-services` with
its own paths, shapes and JWT rules (11.2), the SMART and OAuth 2.0
discovery and token exchange, and the health routes and the operator API
of section 12, which carry no clinical data and refuse as above.

### 11.2 CDS Hooks 2.0.1

FerroTASK is a CDS Service (CDS Hooks 2.0.1), an engine of the CDS draft's
CDS Hooks conformance class (master13). The service is an adapter onto the
decision service of 11.1, the primary interface: an openEHR form or app
evaluates with `POST /evaluation`, naming its module or a trigger,
with the composition it is editing as a draft input, and a hook call is
the same evaluation a request with a trigger of kind `cds_hook` makes, kept as one result
so feedback by either transport reaches one record (CDS draft, "REST
binding (ITS)", rule C8). The adapter checks the client JWT, maps the
user, resolves the patient, builds the trigger of kind `cds_hook` and
evaluates through the service's admission and retrieve, and renders the
cards; discovery is a view of the deployments' `TRIGGER_BINDING`s.

- **Discovery** (`GET {base}/cds-services`) lists one service per
  `TRIGGER_BINDING` of kind `cds_hook` (`patient-view`, `order-select`,
  `order-sign`, `encounter-start`, `encounter-discharge`, or any hook a
  deployment names), its `service_id` the service id, titled by the module's
  concept and described by its purpose. A deployment of a decision module
  states, as its settings, its `triggers`, its `language`, its parameter
  values and the data category of its decision records; a module whose
  approval is in force serves, loaded against the OPTs its approval names
  under `[[keys.artefact_trust]]` (section 25.11). FerroTASK's own design.
- **A service call** resolves the hook's `context.patientId` to an EHR id
  through `GET /ehr?subject_id&subject_namespace` with a configured namespace,
  evaluates through the evaluation service, and answers cards. FerroTASK
  reads the CDR directly and asks for no FHIR `prefetch`: a module's data
  requirements are archetype and template paths (master06), and no
  specification maps a hook's FHIR context to them.
- **Cards** are the module's emitted cards rendered by the CDS draft's
  table (master09, "Card rendering to CDS Hooks"): `uuid` a version 5 UUID
  in the namespace of the result's `uid` named by the card, `summary` the
  summary term's text (under 140 characters, checked at load), `detail` the
  detail text with its placeholders rendered and Markdown escaped,
  `indicator`, `source` from the card's `source_label` and `source_url`,
  `suggestions` with their own version 5 UUIDs, `selectionBehavior`,
  `overrideReasons` from their code references and `links`. A suggestion
  carries no `actions` unless the deployment renders its openEHR draft as a
  FHIR resource through a mapping outside the draft; FerroTASK acts on an accepted
  suggestion's actions as proposals a person completes (section 10.1).
- **What was left out.** A call that passed over an unfinished document, or over entries about somebody else where the patient has none, adds one `info` card: counts, no clinical value, the module's title as `source.label`, no `uuid`. Only an unfinished document is said to be why advice is missing. Our own design.
- **No `systemActions`.** The draft's rendering never produces them, since
  CDS Hooks 2.0.1 defines them as "Actions that the CDS Service proposes to
  auto-apply", with no user in the path. FerroTASK returns no
  `systemActions` array at all, and every suggestion stays one a user
  accepts.
- **`source.label`.** It is the source's term text in the rendering
  language (master09, `CARD_DEFINITION.source_label`), which every card of a module
  carries, so the module's author names the source of the content and
  FerroTASK never names itself as the source.
- **Language.** CDS Hooks 2.0.1 carries no locale in a request. The card
  text comes from the module's term texts, which the CDS draft requires in
  the original language and every language the module claims (`L-TERM-TEXT`),
  in the language configured for the calling CDS client (its `iss`),
  falling back to the deployment's default language and then to the
  module's original language. FerroTASK's own design (section 25.5).
- **Feedback** (`POST {base}/cds-services/{id}/feedback`) records accepted
  and overridden outcomes, with the accepted suggestions and the override
  reason, into the card's decision record. A version 5 UUID cannot be read
  back to its namespace, so FerroTASK keeps, with each decision record, the
  card and suggestion UUIDs it issued, the calling client's `iss`, the hook
  instance and the CDR subject the call's user mapping named (section 8.4).
  The client authenticates as §Trusting CDS Clients sets out ("The CDS
  Client authenticates to the CDS service as described in Trusting CDS
  Clients", CDS Hooks 2.0.1, Feedback), and an item is recorded only for a
  card FerroTASK issued to that same `iss`; any other item is refused and
  logged. A Feedback object carries `card`, `outcome`,
  `acceptedSuggestions`, `overrideReason` and `outcomeTimestamp` and names
  no user, so it is no person's act. The CDS draft has the engine act on an
  accepted suggestion's actions (master09, "Card rendering to CDS Hooks"),
  while a `draft_entry` is committed only by a clinician under their own
  identity and a `plan_activation` only by a person's act (master03):
  FerroTASK therefore offers each action of an accepted suggestion once, as
  a proposal on the worklist of the clinician the card was issued to, who
  completes a `draft_entry` or confirms a `plan_activation` under their own
  token through the REST API. Feedback commits nothing and activates
  nothing. CDS Hooks 2.0.1 says a service "may receive feedback for the
  same card instance multiple times", so every item is recorded with its
  `outcomeTimestamp` and a repeated acceptance offers no action twice. An
  item joins the card's decision record as the `CARD_FEEDBACK` it reads as
  (CDS master14, "The CDS Hooks adapter": the card and suggestions by name,
  `userComment` as `comment`), a `cds_feedback` event of its chain sealed
  under the record's key, and the card's outcome counts once toward its
  artefact's acceptance and override rates. A call whose every item is
  recorded answers `200`; one with a refused item answers `400` naming how
  many were refused, the others recorded. FerroTASK's own design.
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
  (`resource::cds_hooks`). It fetches a key
  set only from an allow-listed `jku`. It records each `jti` until `exp`
  plus the skew in a `ReplayStore` that replicas share through a store
  FerroTASK supplies. It answers each refusal as a typed `CdsRefusal`.
  FerroTASK takes it from the crate (section 24.5) and does not write its
  own.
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
  evaluation. With no EHR to read, the module is evaluated over no data
  with the nil UUID as its subject, so its decision record names no
  patient (FerroTASK's own design). Every failure answers with an HTTP error and a log line
  carrying the typed reason, never with an empty card list:
  - `503` with `Retry-After` for an outage: the CDR, the terminology server
    or the user's authorisation server unreachable, a timeout, or the client
    over its concurrency limit (sections 25.6 and 25.8);
  - `503` with `Retry-After` when the CDS client's key set at its `jku` or
    its configured key set cannot be fetched, or the shared `jti` replay
    store cannot answer, so the JWT cannot be checked;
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
  accepts each `jti` once; only the exchange is cached.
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

The worklist, the explanation and every CDS Hooks evaluation run on behalf
of the user, under that user's access. A worklist task names a patient, so
a task is shown only once the CDR answers, under the user's own token, that
the user reads its EHR; the answer is kept in memory for 60 seconds per
token subject and EHR and never stored (section 7.7). "The fact that a natural person has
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
   the ML-DSA-65 key of its client at the authorisation server, the
   `[credentials.service_cdr]` `oauth.private_key_file` the authorisation
   server already holds as that client's registered key (`alg`
   `ML-DSA-65`, RFC 9964 §5, section 26), and the header `typ` `user-assertion+jwt`, so it can never
   be read as a client assertion (RFC 8725 §3.11, explicit typing). Its
   claims are:
   - `iss`, FerroTASK's client id at the authorisation server;
   - `sub`, the mapped CDR subject;
   - `aud`, the authorisation server's token endpoint URL, which RFC 7523
     §3 admits as the value that identifies the authorisation server;
   - a fresh `jti`, `iat`, and an `exp` the `cdr` runtime setting's
     `assertion_lifetime_seconds` later, 60 seconds by default, the default
     lifetime of `ferrohealth-smart`'s `client::onward::AssertedUser`,
     which never allows more than 5 minutes.

   Its one extra claim is `cds_client`, the CDS client's `iss`, which stays
   the same for one user through one client. The assertion carries no
   `acr`, since FerroTASK never sees the EPD's login. The hook
   instance stays out of the assertion and goes in FerroTASK's own access
   record (section 11.5). `Onward::assert_user` caches the exchanged token
   under the user and the extra claims, so a per-call
   claim would force a fresh exchange on every call and break the 400 ms
   budget of 11.2, while `cds_client` keeps one client's token from serving
   another. The assertion is single-use, and the client's raw JWT is never
   forwarded. These values match FerroSMART's onward client and trusted
   assertion issuer (section 24.5).
4. **Exchange it.** FerroTASK presents the assertion to the CDR's
   authorisation server as the RFC 8693 `subject_token`, with
   `subject_token_type` `urn:ietf:params:oauth:token-type:jwt` (RFC 8693
   §3) and no `actor_token`. FerroTASK authenticates as itself by an RFC
   7523 `private_key_jwt` client assertion (`ferrohealth-smart`'s
   `client::assertion`) signed with ML-DSA-65, never by a client secret.
5. **What the issued token may carry.** It names the mapped subject, and an
   RFC 8693 §4.1 `act` claim names FerroTASK's client, so the CDR's EHDS
   Annex II access record names both the user and FerroTASK as the system
   acting for them; the reference CDR records that chain for every user.
   The token carries `acr` as RFC 9068 §2.2.1 allows. FerroSMART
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
   entry, off unless configured, which leaves the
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
own live grant at FerroSMART, the eIDAS level of the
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
every professional reads. **Decision:** FerroTASK's service
identity must be bound by every active EHDS Art 8 restriction on an EHR,
whoever the restriction names. For a system caller, any data restricted
from anyone is absent. Nothing restricted from anyone can then reach an
A2b score. FerroTASK's own design under EHDS Art 8, which
gives a natural person "the right to restrict the access of health
professionals and healthcare providers to all or parts of their personal
electronic health data" and requires that the restriction "shall not be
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
  identity, with restricted inputs absent, and are committed only when
  every input the artefact binds was read present (section 10.3). On a CDR
  that declares the capability, a committed score therefore never carries
  data restricted from anyone.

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

A CDR with a minimum that does not exempt the identity, a CDR without such a
list or a deployment that left it out, answers every background read `401`:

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

`GET /evaluation/{uid}?view=explanation` returns a kept result under the
caller's access without its parameters, supplied inputs, output values and
anchor times (CDS draft, "REST binding (ITS)"). It holds the module and its
digest, the engine version, the instant, and each input as composition
version uid, entry position and digest. It holds each rule and table with
its outcome and reason, and the outputs by name and state, the actions and
the cards. It names the entries each data requirement left out, counted by
reason in its `EXCLUSION_RECORD` (for example "1 uncoded entry excluded",
master10; section 6.4). The EPD resolves the values under its own access
control. `GET /decision_record/{uid}` returns the result's
`DECISION_RECORD`: the result, its subject and module, the card feedback by
either transport and the unattended acts on its outputs, read from the
result's chain (section 8.4), repeating nothing of the result. A decision
id from the lost window of a point-in-time restore answers "record lost in
restore at T" on the record route, with T the restore point the signed
restore epoch names (section 8.5). It serves GDPR Art 15(1)(h) as the CJEU read it in
C-203/22 *Dun & Bradstreet Austria* (an explanation of "the procedure and
principles actually applied").

### 11.5 Authentication and access logging

The API is a SMART App Launch 2.2.0 resource server through `ferrohealth-smart`,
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
holds no copy of, so the clause reference is unverified against a licensed
copy (#733). Request logs carry the route template and no body.

**Scopes.** The binding is authorised by SMART on openEHR (the
`docs/smart_app_launch/` draft of `openEHR/specifications-ITS-REST`, which
FerroSMART pins by commit): scopes in its `<compartment>/<resource>.<cruds>`
grammar, with the resource types each draft's binding chapter adds to the
draft's closed list: `plan-<definitionId>`, `execution-<definitionId>` and
`task-<definitionId>` (PROC), `module-<moduleId>` and
`evaluation-<moduleId>` (CDS), and `admin-<area>` for the governance records
with no clinical data (`setting`, `change_request`, `halt`, `subscription`)
and the operator API's reads (`operator`, section 12). A pattern such as
`org.example::*` matches as a `<templateId>` does. `ferrohealth-smart`
parses and enforces them as product families
(`openehr::smart_scopes::Extension`), registered once in `smart::table`, the
one access table, which names each route template and method with its
family, its permission, where its resource is and the roles beside it. A
route whose resource is in its path (a definition id, an `admin-` area) is
checked by the guard; a route whose resource is a record's, such as a task's
work plan definition, passes the guard with a valid token and is checked by
its handler once the record is read (`api::grant`), before anything changes.
A `patient/` scope counts only for a token of the issuer whose tokens
`[credentials.onward]` exchanges at the CDR, since only its `ehrId` names an
EHR of that CDR, and then only on a record of that `ehrId`, never on one
without an EHR; a bare `system/` wildcard on `execution-` and `task-` counts
only for a client the `systems` runtime setting names. A scope with a type
FerroTASK does not register grants nothing, and a route the table does not
name is refused. Two documents take no token and hold no data of any person: `OPTIONS` on the base, the ITS-REST System API conformance manifest, which ITS-REST gives `security: []`, and `/.well-known/smart-configuration` below the public base URL (SMART App Launch 2.2.0, Conformance, Using Well-Known). The latter names the endpoints of the trusted authorization server from its metadata, never one of FerroTASK's, and advertises
`openehr-proc-permission-v1` and `openehr-cds-permission-v1`. FerroTASK's
own design. These groups also need a role beside the scope: the settings and
change requests an administrator, a clinical approver or the privacy
officer, a user mapping's request an administrator (11.3, 25.11), the halts
and held commit points an administrator or a clinical approver (25.10), the
operator API an operator (12), a contest the privacy officer and its review
the reviewing role, an approval and a grant a clinical approver, and a
grant's withdrawal, a retirement and a lifecycle move a clinical approver
or an administrator (10.2, 25.10). The roles are read from the token's RFC 9068
§2.2.3.1 claims and mapped through the bootstrap administrator claim and
the `roles` runtime setting as each request read them at entry, so a role
set at run time applies from the next request. The services check the finer
rules (a second administrator, a proposer who never approves). A token that
verifies with no scope for the route answers `403`, no valid token `401`
with the bearer challenge, and an issuer's key set that cannot be read
`503`, each naming no claim. With no issuer configured the API admits no
caller. Each issuer's key set is read when its first token arrives, so start
never waits on the authorisation server. With `post_quantum_only` off, an
issuer's default algorithm list keeps the ML-DSA parameter sets beside the
classical ones. FerroTASK's own design.

**The lane.** `app/ferrotask-server/src/audit/` builds the record and the
`[audit]` bootstrap section names the repository (its FHIR base, TLS and
credentials through `ferrohealth-smart`'s outbound client), the spool
directory and its bounds, and the category map from template and archetype
ids to the Art 14(1) categories. Every CDR call that reaches patient data
goes through the recording port: an EHR resolution, an EHR read, a stored
query, a composition read, a commit, a change feed read and the existence
check. The registration of a stored query, a template fetch and a feed
acknowledgement reach no patient data and record nothing. A call names the
identity it acts as (the service identity, the privacy role's identity, or
the person of section 11.3), the EHR ids it reached, the model ids of what
it read or wrote, the stored query by name, and the CDR's base URL as its
origin; never a value, a query parameter or a body. A halt, its release and
the lift of safe mode (section 25.10), and an erasure run and the confirm or
dismiss of a candidate (section 8.5), each write a record naming who took
the step and why beside the signed journal entry, which is the operator
audit record. **Recording fails closed:** the place of a record is reserved
in the spool before the access, so an access whose record has no place is
refused before it reaches the CDR, and a read whose record cannot then be
stored withholds its answer; a commit's answer stands, since the CDR holds
it, and the lost record is logged. `serve` refuses a CDR identity
(`[credentials.service_cdr]` or `[credentials.privacy_cdr]`) without
`[audit]`. `serve` spools under `serve` in the spool directory and a
command-line job under `jobs`, held by one job at a time; a job delivers
before it exits within one call's timeout and the longest backoff, and
leaves what the repository did not take for the next job. Each replica that
serves needs its own spool directory. No specification governs where the
record is built: FerroTASK's own design, in FerroBRIDGE's shape.

## 12. The console

`app/ferrotask-console` is its own binary and image (#90), a Laravel for Rust
app whose pages are Inertia React pages on FerroUI's `@ferrohealth/ui`, both
pinned exactly (owner decision of 2026-12-18; #1366), drawn to the approved
canvas of the FerroTASK screens (`TASK-*`). It calls FerroTASK's operator API
and REST API from its server, linking `ferrotask-operator-api` alone (its
boundary test); the browser gets a page's props and nothing else.

**The chrome** is the canvas's: one sidebar with Overview, Executions, Queues,
Deployments (Deployments, Halts, Rates, Audit trail) and Definitions (All
definitions, Work plans, Decision modules, Task definitions), Settings and Help
at its foot, the person's menu in its footer and the product switcher in its
header. It lists only the pages that are built. The top bar holds the
breadcrumb, a status pill and the command menu (`⌘K`), which finds an
execution by its id only. Every page has an empty state naming the next step,
and error states for `403`, `404`, a sign-in server or CDR that does not answer
(status, refusal class and request id, 9.1) and a change another person made
first (`409`, `412`); a part the server refuses is drawn as its failure beside
the parts that read. The bar is WCAG 2.2 AA, checked with axe on a desktop and
a phone, light and dark, and every state and graph mark is a shape, a colour
and a word (SC 1.4.1). The Overview takes the family's one overview shape, read
from `/execution_count` (open and unclaimed tasks), `/daily_count` (days in
`locale.time_zone`) and each listed execution's `attention` (condition, since
when, task name). Every answer is `no-store` with a nonce per response in its
Content-Security-Policy, prefetch is off, the Inertia history is encrypted and
cleared on the signed-out and session-expired pages, server-side rendering
binds loopback alone, and cookies are sealed with AES-256-GCM.

**Sign-in and the token.** The console is a SMART App Launch 2.2.0 app: a
person signs in through `ferrohealth-session` by the code flow with PKCE, by
standalone launch or by EHR launch from an EHR or portal that supports SMART
(FerroHEALTH/FerroSMART#1255), asking for `launch` with no `launch/` context
scope and no `patient/` scope. An EHR launch's `aud` is its `iss` (App Launch,
`aud`), so the console takes one only when `iss` is `[auth] public_url`, the
Platform base whose SMART configuration lists FerroTASK (11.1), and refuses any
other before the authorisation request; it keeps no context member the token
answer carries. A confidential client, it authenticates by `private_key_jwt`,
which SMART says it "SHOULD use", or by a client secret, SMART's MAY (App
Launch, Client Authentication). It has no identity of its own at FerroTASK and
calls it with the person's access token, audience `[auth] public_url`, which
never reaches the browser. A page needs the scope and role its routes need
(11.5), and only instance pages show instance data. At first start only the
bootstrap administrator maps to a role (25.11), and names the operator role.
The sign-in page describes the console in the words of 13.1, and every stop of
the sign-in is a drawn page.

**Definitions.** The area shows no patient data and no execution, and writes no
access record: a module's test case compositions are what the author types or
uploads, synthetic (CDS master11, `Inv_no_patient_data`), and no form reads the
CDR. Each list filters by kind and lifecycle state.

- **The definition page**: tabs Overview, Approvals, Automation and History
  over the state, hash, authors, approvers, grants, load report and versions. A
  Next step card names the one move the state allows; More offers only
  `set_lifecycle_state`'s moves (to `rejected`, to `deprecated`), each
  confirmed, and a retired artefact none. The approve dialog links to the
  comparison with the last published version and warns an author `description`
  names; the server's check decides (10.2). The grant flow offers only what a
  grant covers (a module's `score` outputs, a work plan's patient-derived task
  priorities), names the never-unattended classes (10.4), and asks the
  controller's four recorded facts and the risk reference (10.2).
- **Versions.** The console authors `development` and `release_candidate`
  versions only, and a loaded one never changes (PROC 2.0.0 draft,
  "Versioning"): a save or a modifier move is a new load under the state's next
  modifier (`alpha.N`, `beta.N`, `rc.N`), and "Edit as a new version" of a
  read-only published version starts a `development` one.
- **Publication is signed outside the FerroTASK service** (#1062), so the
  server holds no publication key (D9, `Inv_published_authenticated`). The page
  shows the release candidate's canonical digest for a trusted signer's
  `ferrotask artefact sign`, which refuses any other input and a module with a
  missing or failing test case (CDS master03) and writes the approval of 10.2;
  "Load the signed version" uploads the result and draws its `L-DIGEST` and
  `L-SIGNATURE*` results under `[[keys.artefact_trust]]`.
- **Task definitions**: found by identifier or author, each with its role,
  instructions, inputs, records and the plans that use it (`GET
  /definition?dependency=`, 11.1).
- **The plan graph** draws the PROC draft's appendix "Visual notation" from the
  draft's definition model on `@ferrohealth/ui/flow` (React Flow, laid out by
  elkjs): in design mode each item class, group, badge, repeat and tag, "a
  person confirms" where the load report's `moves` say so, and in run mode the
  run marks. A value the draft does not define refuses the graph; on a phone it
  is a list.
- **Authoring.** A work plan is authored on its graph: a palette of the plan
  item classes, the graph, and the selected step's essential fields, the rest
  under Advanced. Forms over the draft model fill `description.original_author`
  from the signed-in person, add each later editor to `other_contributors`, and
  draw an RM member against its RM 1.2.0 class. Check is the dry run (11.1),
  each rule or `L-` code drawn on the step and field its JSON pointer names.
- **Decision modules**: a page of how a module decides (data, definitions,
  tables, rule sets, outputs and cards), its kind, lifecycle, tests and
  approval; authoring in sections with EL definitions, decision tables, rule
  sets of unique priorities (CDS master08), each output and action with its
  action class (master09), and a card preview from a test case as master09
  renders a card for CDS Hooks. The server runs each test case of the module
  being edited (`run_tests`, 11.1; master11); the page shows pass or fail and,
  for the selected case, its given values, instant, zone and terminology
  fixtures, the expected and actual outputs and status, and the result's trace
  of definitions, table rows and rule outcomes (master10, `not_reached` and
  unknown included), marking the first that differs.
- **Compare**: two loaded versions of one artefact, the last published by
  default, each change by its place and JSON pointer with its old and new
  value, and of a work plan both graphs.

**Operations: no patient's identity and no clinical data.** No patient name,
identifier, EHR id or clinical value appears on any page or in any prop, and
the console cannot resolve an instance to a patient. An instance page still
shows personal data with no direct identifier (GDPR Recital 26), attributable
through the CDR's `workflow_id` or FerroTASK's encrypted link (8.5), and data
concerning health (Art 4(15)), whose access by operators needs the controller's
Art 9(2) ground. Every view of an instance writes the access record of 11.5,
failing closed, as EHDS Annex II §3.2 asks of "every access event" by "other
individuals": the operator, the patient summary category, the time, FerroTASK
as origin and the instance's EHR, which the server holds and the console never
receives. The console is never used for patient care (13.1): no page claims a
task, decides a proposal or acknowledges a hold. The operator API under
`/ferrotask/operator/v1` (`admin-operator.r` and the operator role, 11.5)
serves the instance reads, queues, deployments, rates and operator actions;
settings, halts, held points, change requests and artefacts keep their one REST
API address.

- **Executions**: the list opens on the tab of what needs attention
  (`attention=true`: a `held` or `commit pending` point, or in a running
  execution an overdue timer, a `failed` item no retry answers, a refused
  callback of an open dispatch or a `pending` proposal), beside the tabs Active, Ended (every terminal status) and All
  (with a status filter), counted by `/execution_count` (ended since the start
  of the UTC day), which names no execution and so writes no access record. An
  execution's page opens with a banner for what is overdue (an open item past
  its `due_time`), failed (the execution, or an item no retry answers) or whose document is not in the record yet, its commit point held or pending, then
  the run graph (the nine task states, "not reached", overdue, proposals, holds
  and group members), the history (its first ten events, each with its
  sequence, verb, time, states and `source` kind, never the actor or a payload,
  and a tab with the whole) and the records tabs: of each item its definition,
  the uids that link the records, its `status` or `state`, `execution_number`,
  `iteration`, `chosen_branch`, `added_items`, `priority` and times, of a
  `PROPOSAL` its `kind`, `transition`, `state` and times, of a `HOLD` its
  `cause`, `outcome`, `state` and times, each of the two by the uid of its
  target. Every other member, the subject, EHR, encounter, owner, performer,
  entries and every `CONTEXT_VALUE` among them, stays out (GDPR Art 5(1)(c),
  25(2)).
- **Queues**: the count of commit points in each state, each `held` (25.10) and
  `commit pending` (25.8) point with the CDR status, the typed refusal class
  and the request id only, never an error body (9.1), timers overdue and
  scheduler health. Once its halt is lifted, an administrator or clinical
  approver (11.5) releases or discards held points, each with its reason.
- **Deployments** (a switch off at once or proposed on, 25.11), **Halts**
  (25.10), **Rates** per artefact (10.5) and the **Audit trail** of the journal
  with its chain check.
- **Settings**: each group of 25.11 with its version, whether it holds its
  default and the values from the configuration file, and the forms that
  propose, approve, refuse and withdraw; 25.11 decides which change takes a
  second person, and nobody approves their own.

A support case that needs the patient goes through the customer's EHR or CDR
under its own access control and logging, for example by the instance id in a
committed entry's `workflow_id`. Ground: owner decision 8 (2026-12-09) and the
owner's decisions of 2026-12-15 (#1036), 2026-12-17 and 2026-12-18; the EHDS
reading is in 13.3. No specification governs the pages: our own design.

## 13. The regulatory frame

### 13.1 Intended purpose

Owner decision 1 (2026-12-09): FerroTASK is a generic engine; Cadasto ships no
clinical content and makes no medical claim. The intended purpose, in draft
wording for a regulatory professional to review (owner call OC1):

> FerroTASK is a general-purpose workflow and rule execution server for
> openEHR. It executes work plans written to FerroHEALTH's Task Planning
> 2.0.0 draft and decision modules written to its CDS 3.0.0 draft, which
> the deploying organisation authors, validates and approves. It reads the
> data those artefacts bind from an openEHR CDR, records task state and rule
> results, and writes them back to the CDR. FerroTASK contains no clinical
> knowledge and makes no diagnostic, therapeutic, monitoring or prognostic
> claim. Any clinical purpose is given by the artefacts the deploying
> organisation loads, and that organisation is responsible for qualifying,
> classifying and validating them under Regulation (EU) 2017/745 where they
> have a medical purpose.

Its console is intended for running the service and authoring its
artefacts, never for patient care (section 12). Every README, book page, release note and talk
keeps to it. The words FerroTASK uses for its outputs are "rule output",
"card" and "worklist item", never "alert", "warning" or "recommendation" as
its own words, and never "decision support", "patient safety" or "improves
outcomes".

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
intermediated, exported, imported, converted, edited or viewed", intended
for healthcare providers in patient care (Art 2(2)(k)). Plan state and rule
outputs can themselves be category (a) data: Annex I lists "Medical alerts"
and "Plan of care" among patient summary contents, and Recital 25 applies
the rules to individual entries processed apart from the summary.
**Design:** clinicians see FerroTASK's outputs in their own EPD. The console
is built to fall outside Art 2(2)(k) on its intended-purpose limb, "when
providing patient care": the deploying organisation is itself a healthcare
provider (Art 2(1)(b), Directive 2011/24/EU Art 3(g)), and the console is
intended for running the service and authoring its artefacts, never for
patient care (13.1). The "viewed" limb does not carry it alone, since task
states are plan-of-care data with no identifier beside them. The design
makes the purpose hold: the console shows no direct identifier, clinical
value or error body and cannot resolve an instance to a patient (section
12). The engine API's exposure under "intermediated", which the Regulation
does not define, remains (owner call OC2).

Art 25(2) bears on that question: "This Chapter shall not apply to general
purpose software used in a healthcare environment", Chapter III holding the
EHR system obligations. Recital 38 names "general-purpose middleware" among
software that "should not be considered to be an EHR system, even when used
in a healthcare setting", and calls EHR systems those "specifically intended
by the manufacturer to be used for processing one or more specific
categories of electronic health data". FerroTASK's intended purpose (13.1),
a general-purpose engine with no clinical content, supports the Art 25(2)
reading; against it, FerroTASK is built for openEHR health data and its
outputs can be category (a) data. It stays open as owner call OC2.
The fallback keeps the engine able to adopt the family's two harmonised
components without redesign: one `ehds-logging` record per access is built
in (11.5), and an `eehrxf` export in the European format would follow.

### 13.4 AI Act

Owner decision 2 (2026-12-09): FerroTASK contains no AI. Rules are written by
people and executed deterministically, which AI Act Recital 12 excludes from
the definition of an AI system ("systems that are based on the rules defined
solely by natural persons to automatically execute operations"). The
opposing reading (the Commission's guidelines C(2025) 5053 §39 name
knowledge-based inference engines and medical expert systems) stays on the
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
  - a contest that sends a score to review.

  The measures themselves are the controller's.
- **Art 4(5) and Recital 26:** subject identifiers are pseudonymised under
  per-EHR keys wrapped by a key held outside the store (section 8.5); the
  console's instance data, which the CDR's `workflow_id` links, is handled
  as health data with no direct identifier (section 12).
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
  complete in FerroTASK's store, backups included, once the last base backup and
  archived WAL holding the wrapped key have expired (35 days by default). It does not reach
  the CDR. Each entry FerroTASK committed carries the instance id in its
  `workflow_id`, so the instance stays linkable to the EHR through the CDR
  for as long as the CDR keeps that entry. The CDR's own erasure removes it.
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

**Licences of example content (owner decision 14, 2026-12-09).** The industry standard applies:

- Third-party archetypes and templates keep their upstream licence
  verbatim. openEHR CKM content is CC BY-SA 3.0. An artefact's own
  `description.licence` item is its upstream licence, and a vendor script
  takes only files that carry the statement.
- Content with no stated licence is never committed: its vendor script
  fetches it at build time into an ignored directory, with its provenance.
- FerroTASK's own example archetypes, templates, task plans and guidelines
  are CC BY-SA 4.0.
- The code stays BUSL-1.1.

| Corpus | Pin | Licence | Use |
|---|---|---|---|
| `openEHR/specifications-LANG` | `46406fe57c606aba7c0c7a9fd60a31bc7749c175` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the EL text |
| `openEHR/openEHR-antlr4`, `reader_common/src/main/antlr/` | `767ce2137eef5fbf4e74251280244a831c2c874c`, the commit `openehr-lang` parses (section 3) | Apache-2.0 | not vendored by FerroTASK: the grammar lives in `openehr-lang`, which vendors it, and FerroTASK records only the pin, which moves with `openehr-lang` |
| `openEHR/specifications-ITS-REST` | `24058992d5fa96e8dfbd855d9c133f328387fc09` | CC BY-ND 3.0 (documents' `info.license`), Apache-2.0 (repository `LICENSE`) | the CDR wire, as FerroBRIDGE vendors it |
| `openEHR/specifications-BASE`, `computable/BMM/openehr_base_1.3.0.bmm.json`; `openEHR/specifications-RM`, `computable/BMM/openehr_rm_1.2.0.bmm.json` | `8c3b8514af0718c6e64360321cea2f4e95121443` and `86bdc8c0bdf80e840a8a8e67a93c1c2b63680bb3`, the drafts' pins | CC BY-SA 3.0 (repository and computable artefacts), CC BY-ND 3.0 governing (section 2.2) | the BASE and RM classes a definition holds, read by the console's authoring coverage test |
| `conformance/tp-cases/bases/` | FerroTASK's own commit | FerroTASK's own | the base definitions the TP corpus cases edit, for development and tests only; the CDS corpus edits the worked modules under `docs/drafts/cds/examples/` |

**Conformance cases.** `conformance/tp-cases/` holds FerroTASK's own
cases, one per rule of the PROC 2.0.0 draft's Conformance chapter,
with a pass list that `scripts/checks/conformance.sh` holds: a regression
fails, a new pass asks for the list, and the count is the `tp-cases`
badge. `conformance/cds-cases/` holds the CDS 3.0.0 draft's four sets of
master13, The conformance suite, the same way: invalid modules by
refusal code and JSON pointer, valid modules whose own test cases cover each
evaluation status and hit policy, refused requests, and automation cases,
each case not yet passing listed as `pending` in its pass list. A case runs at the instant and zone it states, through the engine's injected
clock and never the wall clock (6.6). FerroTASK's own design.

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
decision on a silence is recorded on the issue that implements it. The
drafts under `docs/drafts/` are FerroHEALTH's own text: a defect in them is
corrected in place by its own pull request, with the computable form
regenerated from the tables, and needs no patch.

**Patches correct text; a silence stays an issue.** Where a specification is
wrong, missing or self-contradictory (a typo, a wrong attribute name, a broken
include path, a member or class its own examples use and its tables lack, two
statements that disagree), FerroTASK keeps a patch in its own repository, at
`docs/specs/<corpus>/patches/<issue>-<slug>.patch`, named by the `errata`
issue that records the defect, one defect per patch; no other name is
accepted. Each is a unified diff with zero context (`-U0`), so it carries only
the lines it changes, and every hunk applies at the line its header names in
the text the earlier patches leave, with no offset. Each starts with a header
naming that issue (`Issue: #<issue>`), and an attribution line: the text is ©
openEHR Foundation under CC BY-ND 3.0, and the patch is a FerroTASK
correction, not an openEHR publication. Where a specification is silent, so
that the text says nothing and nothing in it disagrees, there is nothing to
correct, and the issue stands alone with no patch. The code implements the
patched text exactly: no class, member or refusal of FerroTASK's comes from a
point the text gets wrong without a patch for it.

**One name, never an alias.** Once a patch corrects a name, FerroTASK reads
and writes the corrected name only and refuses the published misspelling as
an unknown member. No alias, dual reading or rename layer is kept around a
specification mistake (owner decision of 2026-12-09, the family rule that
keeps no legacy support). A naming mistake is a `typo` with a patch.
FerroTASK sends no patch upstream; the `upstream-report` issues are the
record.

**Applying them.** `scripts/vendor/apply-patches.sh` applies a corpus's
patches in the order of their issue numbers to a copy in an ignored build
directory, `target/specs-patched/<corpus>/`; a patch that needs another
applied first says so in its header. The patched text is never committed
and never put in a release artefact, image, crate or book. The model diff
tests, the corpus runners and the grammar-derived tests read the patched
tree; everything else reads the verbatim one.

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

**How the code uses the errata.** Engine code that applies a correction cites its issue in a
`// NOTE: FerroTASK #<n>`. The issue list under the `errata` label is the
implementation profile of section 2.1. No specification governs this: our
own design.

## 15. Workspace layout

`[workspace] resolver = "3"` with the family's lint tables and release
profile copied from FerroPIX. The members are `crates/*`, `app/*` and
`tools/*`; the fuzz crate stays outside the workspace, since cargo-fuzz
needs a nightly toolchain. The table is the layout; a row marked planned
names the milestone that brings it (section 18).
**Decision:** the reusable library crates are published on crates.io as the
family publishes its crates, through Trusted Publishing from the release
lane, each carrying version 0.0.0 until its first publish:
`ferrotask-tp`, `ferrotask-engine`, `ferrotask-cds-hooks`
and `ferrotask-operator-api`. The store, the CDR adapter, the binaries and
the testkit are not published. FerroTASK's own design, the family's practice.

| Path | Role | Layer |
|---|---|---|
| `crates/ferrotask-tp` | the PROC 2.0.0 draft's definitions read onto `openehr-proc`'s generated model and held to the draft's definition rules, a published definition's signatures checked through a port, the definition library with its ADL2 templates, and the loaded set keyed by content hash (section 4.3) | hand-written over a generated model |
| `crates/ferrotask-cds` | the CDS 3.0.0 draft's decision modules read onto `openehr-cds`'s generated model and held to every load check of master13, the keyring both loaders verify signatures under with the OpenPGP and ML-DSA verification behind it, the evaluator that gives one `EVALUATION_RESULT` per subject and instant, and the module's own test suites (sections 4.3, 5.4, 6) | hand-written over a generated model |
| `crates/ferrotask-engine` | the core with no I/O: the phases, the transition table, groups and choices, exits, repeats and focus, dispatch and decision calls, proposals and holds, allocation and the history events over the PROC 2.0.0 draft's execution records; the expression check both drafts share and the EL type and value environments FerroTASK gives `openehr-lang`; the retrieve; the automation policy; and the port traits (CDR, terminology, clock, decision service) | hand-written |
| `crates/ferrotask-store` | the PostgreSQL store (18 or 19): the schema files, artefacts, approvals, grants, deployments, the execution records with their scopes, proposals and holds, transitions, durable timers, the watch index, history and decision records with their hash chain, the journal, commit points, retention, erasure and restore | hand-written |
| `crates/ferrotask-cdr` | the CDR port's ITS-REST adapter over `openehr-its` `rest-client`, the AQL compilation of bindings into `openehr-query` trees, composition building through `openehr-sdt`, the change-feed reader and the AQL poller, commit points with reconciliation | hand-written |
| `crates/ferrotask-cds-hooks` | the CDS Hooks 2.0.1 discovery, request, response, card and feedback types | hand-written |
| `crates/ferrotask-operator-api` | the operator documents, the five lifecycle states of an artefact and the class a `DEFINITION_ID` names (which the console, `ferrotask-tp`, `ferrotask-engine`, `ferrotask-cds` and the server read) and every runtime settings group schema of section 25.11 as serde types, shared by the server and the console, linking `serde`, `serde_json`, `serde_path_to_error` and `ferrohealth-smart` with its `jws-algorithm` feature alone (its `boundary` test) | hand-written |
| `app/ferrotask-server` | the binary `ferrotask`: `serve`, `config check`, `healthcheck`, `artefact check`, `artefact sign`, `migrate` (the store schema, then the runtime settings of section 25.11), and the separately credentialled jobs of section 8.5: `retention run` (retention role), `anchor sign`, `restore-anchor`, `restore-anchor --lost-instances`, `journal resolve-fork` and `journal accept-gap` (signer role), `verify` and `restore-report`, and `erasure run --ehr <id>`, `erasure run --pending`, `erasure reconcile`, `erasure confirm`, `erasure dismiss` and `erasure replay` (privacy role), and `keys journal-key`, `keys journal-certificates`, `keys anchor-key`, `keys publication-key` and `keys rotate-lookup`; the REST API, CDS Hooks, the scheduler, the SMART resource server, the audit lane, the terminology port's adapter over `ferrobridge-term`, on the family crates of section 24 | hand-written |
| `app/ferrotask-console` | the binary `ferrotask-console`, the console of section 12 on FerroUI and `ferrohealth-session`, in two areas: definitions (the artefacts with their approvals, grants and load report, the plan graph and the authoring forms) and operations: the instance pages, settings with their change requests and the first start, the halts with their held commit points, deployments, queues, rates and the audit, linking `ferrotask-operator-api` alone among the workspace crates (its `boundary` test), and the draft models of `openehr-proc` and `openehr-cds` for the plan graph and the authoring forms | hand-written |
| `tools/ferrotask-testkit` | the fixture CDR adapter, the fixture terminology adapter, the corpus runners, the clock sidecars, containers (PostgreSQL 19 or 18 and the reference CDR, each image by digest) behind an end-to-end gate, and the seeding of the reference CDR from FerroTASK's own template | test support |
| `tools/ferrotask-draft-bmm` | generates each draft's P_BMM 2.4 schema from its class and enumeration tables, held by `scripts/checks/draft-bmm.sh` (section 4.1) | tool |
| `tools/ferrotask-bench` | the benchmarks behind the `bench` badges | tool |
| `docs/drafts/` | the PROC 2.0.0 and CDS 3.0.0 drafts with their computable forms and examples | FerroHEALTH's own text |
| `docs/governance/` | the FerroHEALTH governance profile: the policy over the drafts' hooks (approvals, grants, deployments, halts, contests, retention) and its classes | FerroHEALTH's own text |
| `docs/specs/` | the vendored corpora of section 14, and FerroTASK's own patches beside each (section 14.1) | vendored; patches hand-written |

No FerroTASK crate is generated: the drafts' generated models come from
FerroEHR's `openehr-proc` and `openehr-cds` (section 4.1). The engine core
depends on no async runtime, database client, HTTP crate or signature crate;
a boundary test holds that. The family crates FerroTASK takes are listed in section 24.

## 16. Verification

Every rule of the two drafts is tested through a case a test can decide
with a given artefact, a given sequence of operations and inputs, and a
fixed clock: the PROC draft's Conformance chapter states each rule that
way, and the CDS draft's evaluation rules are tested through test cases of
its own form (master11, master13).

- **Unit and property tests** per crate. The transition table of section
  7.3 is tested exhaustively, one case per cell of the state and verb
  grid, each row against its "caused by" column
  (`ferrotask-engine`, `tests/it/lifecycle/`). Evaluation is tested for
  determinism: two evaluations over the same request, data and terminology
  answers give equal results apart from the result's `uid` and the UUIDs
  derived from it (6.6).
- **The draft schemas**: `scripts/checks/draft-bmm.sh` refuses a computable
  form that drifts from its draft's tables (section 4.1).
- **The patch guard**, `scripts/checks/errata.sh` in CI:
  - every patch file name starts with the number of an existing FerroTASK
    issue labelled `errata`, and its header names that same issue;
  - every patch is zero-context;
  - every `upstream-report` issue carries the `errata` label;
  - each patch applies cleanly to the pinned verbatim text. A patch that no
    longer applies, or is already present, fails with "drop or rebase this
    patch", so an upstream fix is noticed.
- **The PROC 2.0.0 conformance cases** (`conformance/tp-cases/`): one
  case per rule of the draft's Conformance chapter, the definition rules
  (D, L) each with a definition that breaks it and is refused with the
  rule named, the execution rules (E) each driving a definition through its
  operations under a fixed clock, and the history, worklist and service
  rules (H, W, S), held by the pass list of section 14.
- **The CDS 3.0.0 conformance cases** (`conformance/cds-cases/`): the
  four sets of master13, "The conformance suite": an invalid module per
  load refusal code with its JSON pointer, valid modules whose own test
  cases cover each evaluation status and hit policy, a refused request per
  request refusal code, and an automation case per automation refusal code
  and one where an act is allowed, each with its `expected_unattended`.
- **The CDS terminology functions** (5.4, master07): each has a test case
  answered by `TERMINOLOGY_FIXTURE`s (master11). A value under a
  terminology id no code system reference names gives unknown with no
  call and a `terminology_unmatched` message; two codes in different
  systems give unknown with no call; an uncoded or absent value gives
  absent with no call; and a failing server ends the evaluation with
  status `failed`, never `False`.
- **The corpus pass lists** of section 14: the EL examples and FerroTASK's
  own TP and CDS cases.
- **The automation policy** has engine-level negative tests per
  never-list item, at load, at run time, at commit and at dispatch. Among
  them are each never-unattended action class, an output of class
  `discharge_transfer` committed as an `ADMIN_ENTRY`, each automation
  refusal code of CDS master13, and a grant without a recorded basis or Art
  35 assessment reference, or approved by an author or the deployer.
  Further tests run A2b with and without each ceiling, the grant, the basis
  and the switch. For dispatches (never-list item 8), a `SYSTEM_CALL` of a
  class other than `logistics` on workflow facts is refused as needing a
  person and makes no call, with or without an A2b grant; a dispatch whose
  arguments read patient data is a `dispatch` proposal whose confirmation
  sends the proposed arguments (E30); an `EXTERNAL_REQUEST_TASK` posts
  only inside its performer's own request; a definition that names an
  operation `systems` does not declare, or an organisation with no
  endpoint, is refused at load; and an operation removed, or its class
  changed, after approval refuses the dispatch and leaves the task
  available with the refusal's code. A call to `cdr.aql` and a
  `DECISION_CALL`, fired by a timer and by a `STATE_TRIGGER` on patient data, run with no
  proposal, and a variable either binds is patient-derived: a task whose
  precondition reads it is enabled only through a proposal.
- **The engine's own moves** (section 7.3): every row of the transition
  table whose last column names the engine has a test of each cause it
  admits, every move derived from patient data posts a `PROPOSAL` and moves
  nothing until a performer confirms it, `confirmation = none` on such a
  move is refused at load (D10, in the TP corpus and at `POST
  /definition`), and a test over every engine path asserts that each
  transition records a cause the table admits.
- **Scope exits** (section 7.5): one test per cause and task state, each driving a plan with a task in each of planned, available,
  a person's underway and suspended, and a dispatch waiting for its
  callback in the scope that ends, and asserting the move or the `HOLD`
  with its cause and outcome, the cancellation sent to a dispatch's target,
  and that a hold applies its outcome on `acknowledge_hold` or when
  `hold_until` passes.
- **Choices** (section 7.4): a choice by `condition`, `value`, `event` and
  `performer`; an unknown condition before the first true one, which waits;
  every condition false or absent-driven, which takes the default branch or
  none; a choice on patient data, which is a proposal; an override under
  each `override` value; and two concurrent choices, one committed and the
  other refused under the scope's row version.
- **No arm outlives its scope** (section 7.5): tests over many executions
  drive every kind of record through its scope's creation and end, and
  after every transaction assert that every armed timer, subscription,
  watch, callback expectation, pending proposal and open hold names a live
  scope, that every scope inside a left scope is left, and that no event,
  timer or callback that reached a left scope changed a task
  (`ferrotask-store`, `tests/it/scopes.rs`).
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
  chains to the epoch. The decision record route answers "record lost in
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
  refused by the replay. A contest, reviewer's outcome and artefact upload of the lost window survive the restore. An engine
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
  cached tokens. No response carries `systemActions` (CDS master09).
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
- **A2b contests:** a contest sends a score to review, and each step is
  recorded.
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
  store and across a kill and restart, and a disarmed timer never fires.
- **End to end**, behind the gate, against the reference CDR container
  (FerroEHR by digest, seeded through the testkit): a decision module
  evaluated over committed compositions, a PROC 2.0.0 plan through to its
  commit points, reconciliation after a killed commit, the change feed and
  the poller.
- **Fuzzing** of the PROC 2.0.0 definition reader, the CDS 3.0.0 module
  reader and the EL expression check (`fuzz/`); the EL parser itself is
  fuzzed where it lives, in `openehr-lang`.
- **Performance** is gated on counts first: the container suites hold the
  statements of a worklist page, a transition, a tick, a commit pass and a
  CDS Hooks call to `conformance/bench/statements.json` on every change,
  the activation of 64 tasks to its allocation bound, and one evaluation of
  each example module to its allocation ceiling (`dhat`). Times run in
  `perf.yml` on a runner alone, weekly and on the release lane: a worklist
  page under p99 200 ms at 50,000 executions, with the median of page 10
  within 10% and 1 ms of page 1's over interleaved calls, a transition
  under 50 ms at 64 tasks, a cold CDS Hooks call within section 11.2's
  p99 400 ms, and 8 commits in flight at 6 times the rate of 1. The core
  benchmark fails when a burst of 5,000 timers through `Scheduler::run` on
  two replicas reaches a lag p99 of 3 s, and records its statements per
  firing.

## 17. Supply chain and release

FerroTASK runs the family's release and CRA lane (`docs/release.md`):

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
  GHSA per fixed vulnerability;
- `compose.yaml` as a release asset that runs the published images over TLS
  with the family stack, `secrets.sh` for its secrets and `compose.caddy.yaml`.

## 18. Build order

Milestones are releases on the 0.0.x line; each increment compiles, is
tested and is green before the next starts. v0.1.0 is the first stable
release. Each release's contents are its `CHANGELOG.md` section, and the
open work of each milestone is on the tracker.

```mermaid
flowchart LR
    A["v0.0.1<br/>foundation"] --> B["v0.0.2<br/>store, evaluation core"]
    B --> C["v0.0.3<br/>execution store, journal"]
    C --> D["v0.0.4<br/>PROC 2.0.0 and CDS 3.0.0<br/>engines, CDR round trip"]
    D --> E["v0.0.5<br/>CDS Hooks and worklist:<br/>REST API, SMART, cards,<br/>feedback, explanations, audit"]
    E --> F["v0.0.6<br/>operator console:<br/>operator API, image, fixes"]
    F --> G["v0.0.7<br/>console definitions area:<br/>launch, authoring, plan graph"]
    G --> I["v0.0.8<br/>console rebuild:<br/>Overview, executions, queues"]
    I --> K["v0.0.9<br/>console definitions:<br/>lists, a definition's page"]
    K --> L["v0.0.11<br/>HTTPS overlay,<br/>EHR launch, first visit"] --> M["v0.0.12<br/>repairs:<br/>scopes, inputs"] --> J["v0.0.13<br/>console redesign:<br/>notation, graph authoring, tests"]
    J --> H["v0.1.0<br/>first stable release"]
```

- **v0.0.1 to v0.0.11, released.** The discipline, CI and release lanes, the
  store with its hash-chained history, journal, anchors, retention and
  erasure, the server on the `ferrohealth-*` crates, the CDR and terminology
  ports, the automation policy, the decision record, both drafts' engines
  over AQL, commit points and change detection; the REST API and its OpenAPI
  document, SMART, CDS Hooks with cards and feedback, the worklist,
  explanations and the audit lanes; the console's operator API and image,
  SMART launch, authoring, signed publication and the plan graph; then the
  console on Laravel for Rust and its HTTPS overlay.
- **v0.0.12, repairs.** The scopes of the background work, and whose entries
  and which version of them an input reads.
- **v0.0.13, the console redesign.** Section 12's pages marked planned, and
  the plan notation in the PROC draft.
- **v0.1.0, the first stable release.** The documentation, the intended
  purpose and module boundary statement published, the manufacturer pack
  and the DPIA input pack, the perf gate against the previous release, and
  the quality pass.

## 19. Decision register

| Decision | Choice | Ground |
|---|---|---|
| Task Planning text | FerroHEALTH's PROC 2.0.0 draft (`docs/drafts/proc/`) | owner decision of 2026-12-10: PROC Release-1.7.0 is RETIRED and its development line PAUSED (2.1) |
| Task Planning licence | the republication watcher reads the PROC tags, licence statements and consultation topic each week; a republished openEHR text is weighed against the draft by the owner | CC BY-ND 3.0 on the published text (2.2) |
| Task Planning and CDS models | the drafts' P_BMM computable forms, generated from their tables by `tools/ferrotask-draft-bmm` under a drift guard, emitted by FerroEHR's `openehr-codegen` as `draft::proc_2_0` and `draft::cds_3_0` | one model from one text, never hand-written (4.1) |
| RM | the published `openehr-*` crates, RM 1.1.0 | family rule; RM 1.1.0 is released (4.2) |
| Task Planning serialisation | canonical JSON onto the draft model, read by `ferrotask_tp::read` | the draft's "Serialisation" (4.3) |
| Task Planning archetypes and templates | an `openehr-adl` definition library validated against the RM extended by the draft's class table, templates compiled to OPT2; a definition checked against its template (rule D7) | the draft's definition rules (4.3) |
| Conditions and expressions | EL under the drafts' expression profile, parsed and type-checked by `openehr-lang` through the one `expression` check both loaders call; outcomes classified true, false, absent-driven or unknown | the drafts' expression profile (5.1) |
| Family crates | reuse every published family crate that covers a need | the owner's reuse rule (24) |
| Draft corrections | corrected in place in `docs/drafts/` by their own pull request, with the computable form regenerated | the drafts are FerroHEALTH's own text (14.1) |
| Value snapshots | off by default, a per-deployment opt-in | GDPR Art 25(2): FerroTASK's own design (8.4) |
| Retention | configurable per table group, artefact kind and data category; default three years with a configurable floor of the same default, lowered only with the controller's recorded Art 5(1)(e) assessment; deleted only by a separate retention role under a row-level policy, oldest segment first, behind anchors a separate signer signs; the out-of-store sink kept for the default history period in segments, each opened by a signed anchor and expired whole by object-lock retention or a host job, its entries carrying no EHR-derived value | FerroTASK's own design under GDPR Art 5(1)(e); EHDS Annex II 3.4; the period borrowed from Art 9(2) (8.1, 8.5) |
| Crates.io | the reusable library crates published as the family does | family practice (15) |
| CRA support period | the family policy: five years after each release, fixes in the newest release | CRA Art 13(8), (10), (19) (13.6) |
| FHIR exposure | through FerroBRIDGE later | the family split of products (23) |
| Decision Language | not implemented; decision logic in CDS 3.0.0 decision modules called through `DECISION_CALL` | DL PAUSED, execution model TBD; the draft leaves it out (5.3) |
| Decision modules | the CDS 3.0.0 draft's module model, logic, outputs and result | owner decision of 2026-12-10 (6) |
| Maths | binary64 with a pure-Rust `libm` | identical results on every target (6.6) |
| Terminology | the CDS terminology functions on the terminology server, at the versions the module pins | the family terminology rule and master07 (5.4) |
| Definition and execution storage | FerroTASK's store | the draft: definitions are artefacts, never EHR content, and executions live outside the EHR (7) |
| Transition table | the draft's Transitions table as one closed table, each row admitting only the causes it names, the generated `TASK_TRANSITION` verbs as API verbs | the draft's "Task lifecycle" (7.3) |
| Timeouts and callbacks | a timeout ends an open task by its outcome, a person's started one through a `HOLD`, a callback wait at once with a cancellation sent; a callback matched by correlation id alone and applied by the table, never chained | the draft's `TIMEOUT_SPEC`, `CALLBACK_NOTIFICATION` and "Interruption of underway work" (7.3, 7.5, 7.6) |
| Scopes, groups and choices | every arm belongs to one live scope and leaving a scope disarms everything inside it in the move's transaction; a choice recorded once under the group scope's row version | the draft's arming rule; the store mechanics are FerroTASK's own design (7.4, 7.5) |
| Dispatch | the draft's dispatch tasks; an external request a person's dispatch; configured operations classified in `systems`, called unattended only when `logistics` and not fired by patient data, otherwise proposed; `cdr.aql` built in; the AQL of each data requirement registered as a stored query at deployment, and no ad hoc AQL sent | the draft and owner decision 9 (7.6) |
| Recall | per-artefact and global halt switches that stop evaluation and new instances at once, logged, with no redeploy; a halt holds the stored commit points, which are the engine's (A1 `logistics`, A2b, system tasks), each reconciled by key first and released or discarded only by an operator's recorded decision after the halt is lifted; a performer's commit is made only in the performer's own request and never stored | FerroTASK's own design (9.4, 25.10) |
| Store | PostgreSQL 18 or 19, verified TLS, `sqlx` | family line and TLS rule (8) |
| Post-quantum | owner decision 17: every TLS 1.3 key exchange offers X25519MLKEM768 first; FerroTASK's anchors, checkpoints, restore epochs, lost-instance records, journal entries and fork records are OpenPGP v6 signatures by ML-DSA-65+Ed25519 and a classical key stops the start; its user assertions and client assertions are ML-DSA-65 JWS; access tokens verify with ML-DSA alone by default; CDS client JWTs verify with ES384, RS384 or ML-DSA; AES-256-GCM, HMAC-SHA-256 with 256-bit keys and SHA-256 stay; every signature, digest, chain hash and sealed value names its algorithm | RFC 10024; RFC 9980 §2.1, §3.2; RFC 9964 §5; RFC 9881; NIST IR 8547 §3.2.2, §4.1.1 to §4.1.3; CDS Hooks 2.0.1 §JWT Signing Algorithm; the family's practice (26) |
| Timers | claim, effect and mark in one transaction with `SKIP LOCKED` | exactly-once effect across replicas and restarts (8.3) |
| History | append-only, hash-chained; one signed aggregate head per interval, a Merkle root over every active chain head, published to an append-only sink; a fork accepted only at a signed restore epoch that supersedes the lost window's checkpoints and chains to the newest published head; ids and references only in the clear, subject identifiers pseudonymised and decision records sealed per EHR; one record serves audit, decision record and TP history | the draft's history model; GDPR Art 4(5); RFC 6962 §2.1 (8.4, 8.5) |
| Erasure | crypto-shredding the per-EHR key, wrapped under a key held outside the store; run by the privacy role from the EHR id through the lookup key with nothing decrypted, the key-encryption key used only by `erasure reconcile`; queued only by a privacy-role request or a CDR `erase` event on the change feed; a candidate only from the CDR's existence check (`GET /admin/ehr-existence` on the reference CDR, scope `__ferroehr.ehr_existence`) read by the privacy role's own identity, none on a CDR without one, a dismissed candidate raised again only on a status change, a confirm citing the CDR's reference; complete in FerroTASK's store when the oldest backup holding the wrapped key expires (35 days by default); chains stay verifiable; the CDR's `workflow_id` erased by the CDR | GDPR Art 4(5), Art 17, Art 19; EHDS Art 8 (a restriction answers `404`): FerroTASK's own design (8.5) |
| Input digests | the CDS 3.0.0 draft's `sha-256` `CONTENT_DIGEST` of each input entry, inside a decision record sealed whole under the EHR's key | master10 `INPUT_RECORD.digest`; a sealed record leaves no digest to reverse (8.4) |
| CDR access | one port; ITS-REST adapter; fixture adapter in the testkit | testability without a server (9.1) |
| Change detection | the reference CDR's change feed as an extension, AQL polling as the baseline; both feed domains read and acknowledged; FerroTASK's own feed position, acknowledgements only after processing, the CDR's feed retention at least the backup horizon plus a week as a deployment requirement (the reference CDR defaults to `42d`); after a restore a replay with `?after=` and no acknowledgement below the floor the first cursor read gives, so no acknowledgement answers `409`; a `410` answered by the AQL reconciliation | ITS-REST has no feed; FerroEHR `outbox-feed.md` (9.3) |
| Restore | every control-plane change committed with its signed journal entry in a `journal_outbox` row, its gap-free sequence allocated by one advisory lock, and published to the sink in sequence order by the server's publisher, so the sink holds only committed changes and lags the store by at most the publish interval; a new timeline, a new cluster or a store behind the sink is a restore, found at start, on every publisher pass and scheduler tick and in every acting request; safe mode at once on a restore, as a stored row every replica honours (global halt, A2b suspended, no timers), an automatic failover included; one journal key per role, each entry type accepted only under its role's key; the signed restore epoch, then every sink entry above the store's head replayed by sequence, then erasures from the journal and the feed, then engine commit points reconciled and missing ones held; safe mode lifted by the clinical approver or administrator role after the restore report | FerroTASK's own design (8.5, 25.1) |
| Commit idempotence | intent with a deterministic key in `workflow_id`, reconciled by AQL | ITS-REST has no idempotency key (9.4) |
| Identity | token exchange (RFC 8693) of the API caller's token from the CDR's authorisation server; for CDS Hooks the verified client's (`iss`, `context.userId`) mapped through an audited table to a CDR subject, a mapping change approved by a second administrator, a single-use FerroTASK user assertion of at most 5 minutes (`typ` `user-assertion+jwt`, `aud` the token endpoint URL, `cds_client` its one extra claim, no `acr`) as the `subject_token` (type `jwt`) with no `actor_token`, an issued token with `act` naming FerroTASK, scopes within the user's grant and FerroTASK's ceiling and `acr` only from the clinician's live FerroSMART grant, so no live grant means no cards and a login below the CDR's minimum means a logged `403`; the exchanged token cached per (client `iss`, subject, scope set); the service identity for background work and every engine commit, by `private_key_jwt` with mTLS where configured, outside the person-assurance minimum (listed in the reference CDR's `[[authz.strong_clients]]`), its `AGENT` the committer of every engine commit | RFC 8693 §2.1, §3, §4.1; RFC 7523 §3; RFC 8725 §3.11; RFC 9068 §2.2.1; EHDS Annex II 3.1; RFC 7519 §4.1.3; CDS Hooks 2.0.1 §Trusting CDS Clients; EHDS Art 8 and Annex II §3.2; never-list: FerroTASK's own design (9.5, 11.3) |
| Automation | owner decision 9 as the CDS 3.0.0 draft states it (master03, master13): A2b exactly committing a `score` output; both ceilings `unattended_derived`, a grant bound to the module's identifier, digest and template digests, approved by neither an author nor the deployer, with the controller's recorded basis and the reference to its Art 35 assessment; the output and every input present; classified by the action class the module carries and the approver confirms, the RM class and the trigger, failing closed; every external operation classified the same way in `systems` (7.6); every engine move derived from patient data a `PROPOSAL` (PROC draft, confirmation); the internal reads `cdr.aql` and `DECISION_CALL` run on any trigger with no proposal, their bound variables patient-derived, and a commit from their result checked where it is committed (10.1); the Art 22(3) hooks of override, point of view and contest; checked at load, run time and commit | the drafts' automation rules and never-list; GDPR Art 22(2), 22(4), 35(3); MDR Rules 11 and 22 (10) |
| Settings | a small TOML bootstrap file (listen address and TLS, store URLs, the journal sink, key and credential sources, the authorisation server and administrator claim, telemetry, the usage report) with `deny_unknown_fields`; every operational setting a typed, versioned runtime setting in the store, validated on write, journalled through the outbox, effective without a restart, approved by a second person by class, migrated by `ferrotask migrate`; safe defaults at first start | owner decision 16; FerroTASK's own design (25.11) |
| `ADMIN_ENTRY` artefact reference | `LOCATABLE.feeder_audit` | RM 1.1.0 has `guideline_id` on `CARE_ENTRY` only: FerroTASK's own design (9.4) |
| The engine's own moves | exactly the rows whose cause names the engine, the aggregate rules and the creation and arming rules; a move derived from patient data proposed unless the definition says `none`; the never-list over every engine move | the draft's "Engine moves, confirmation and the never-list" (7.3) |
| Errata and patches | the FerroTASK issues labelled `errata`, in FerroTASK's words, as the one record and the implementation profile, with no errata or profile file; `-U0` patches with attribution under `docs/specs/<corpus>/patches/<issue>-<slug>.patch`, applied only to an ignored build copy | CC BY-ND 3.0 allows no shared adaptation: FerroTASK's own design, revisited after the licence decision (14.1) |
| API | an openEHR ITS-REST binding of the PROC 2.0.0 and CDS 3.0.0 drafts under `/ferrotask/rest/openehr/v1`, written as each draft's chapter "REST binding (ITS)": class-named paths, a lifecycle move as a `POST` of its `UPDATE_*` event, an attribute as a `PUT` of its sub-resource, an end kept for audit as a `DELETE`, a `CHANGE_SET` for atomic batches, `400` for a missing `If-Match`, the ITS-REST error body; the CDS decision service first, CDS Hooks 2.0.1 with Feedback as an adapter onto it; SMART on openEHR scopes | owner decision of 2026-12-12; ITS-REST Release-1.1.0's own precedents (`EHR_STATUS`, `CONTRIBUTION`, `UPDATE_AUDIT`, `tags`); no openEHR API exists for the drafts (11) |
| Entity tags | a strong `ETag` on every record a client changes under `If-Match`, compared by the strong comparison | RFC 9110 §13.1.1 and §8.8.3.2; ITS-REST's weak `ETag` never matches under them (11.1, #760): FerroTASK's own decision |
| CDS Hooks answers | `200` with an empty card list only for a completed evaluation with nothing fired; `503` with or without `Retry-After`, `401`, `403` or `500` for every failure, logged, a CDR `401` or `403` answered `403`; no `412`, since FerroTASK reads no FHIR; no `systemActions`; p99 400 ms at the service with the exchanged token cached in memory | CDS Hooks 2.0.1 (empty cards, 4xx and 5xx, "on the order of 500 ms"); `reliability.md` (11.2) |
| Art 8 | every user-facing CDR read on a token issued for the user; background reads under FerroTASK's service identity, which must be bound by every restriction on the EHR whoever it names; A2b unavailable unless the CDR declares that (the capability `ferroehr-restriction-binds-system` in its SMART discovery document), read once the CDR is reached and re-checked periodically; worklist items re-checked under the user's token at list time; an A2b output only with every bound input present; a CDR `404` for the EHR read as absent inputs | EHDS Art 8; FerroEHR `access_eval/directive.rs` binds a system caller's reads by every restriction and `smart/discovery.rs` declares it (11.3, 9.1) |
| Console | Laravel for Rust, Inertia and FerroUI; no direct identifier, no clinical value, no CDR or terminology error body (status, typed class and request id only) and no instance-to-patient resolution; its instance data, health data with no direct identifier, open to the operator role only and every view recorded as an access | owner decision 8; GDPR Recital 26, Art 4(15), 9; EHDS Art 2(2)(k), Annex II §3.2 (12, 13.3) |
| Publication signing | the console authors `development` and `release_candidate` versions only, a modifier change a new load under the new identifier; a trusted signer signs a `published` definition outside FerroTASK with `ferrotask artefact sign`, verified at load against `[[keys.artefact_trust]]`, one section for plans and modules; its approver is no author `description` names | PROC 2.0.0 draft D9, `Inv_published_authenticated` and "Versioning"; where the signature is made is FerroTASK's own design (10.2, 12) |
| Examples | vendored verbatim, kept out of the binary; FerroTASK's own conformance cases per rule of the drafts' Conformance chapters | owner decision 7 (14) |

## 20. Open questions

Each is settled by the work of its milestone, and the answer moves into the
section it governs.

- **Q6. The change-feed contract.** The reference CDR's feed wire, its grant,
  and the cursor FerroTASK keeps; the polling interval and its cost on a large
  CDR.
- **Q7. Hook patient to EHR.** The subject namespace mapping for
  `context.patientId`, and the case of a patient with no EHR.
- **Q14. Repeating plans at scale.** The cost of creating each iteration
  as the draft's repeat rule reaches it, for long-running repeating plans (a
  diabetes plan repeating every three months for life).
- **Q15. RM generations.** The reference CDR defaults to RM 1.2.0 and emits
  1.1.0 beside it, and the drafts build on RM 1.2.0; whether FerroTASK's
  compositions and AQL results round-trip unchanged against RM 1.2.0. For
  RM 1.1.0 the reference CDR suite (`reference_cdr_e2e`) holds it: a
  composition committed as RM 1.1.0 reads back through the RM 1.2.0 model
  with its `rm_version` and template id unchanged, and a compiled data
  requirement's stored query reads every seeded note back.

## 21. Upstream reports

Each is an `upstream-report` issue on FerroTASK's tracker with what the
specification says, what FerroTASK does and the resolution an upstream would
need, and each carries the `errata` label (section 14.1), with a patch where the
text is wrong. By owner decision of 2026-12-09 the reports and the patches
stay in this repository, and the issue is the record. Every report has a milestoned implementation issue carrying
FerroTASK's decided, cited and tested behaviour (owner decision 10).

The reports concern the openEHR texts FerroTASK reads: the Expression
Language's text against the grammar it includes, ITS-REST's error body and
weak `ETag` against RFC 9110, and the openEHR licence statements. The issues
labelled `upstream-report` are the list; this section copies none of them.

## 22. Owner calls

These calls remain the owner's.

- **OC1. The intended purpose and the qualification rationale.** Sign-off of
  the wording in section 13.1 and a written qualification rationale against
  MDCG 2019-11 rev.1 Figure 1 by a regulatory professional, and whether to ask
  the IGJ for a view.
- **OC2. EHDS scope of the engine.** Whether the engine API "intermediates"
  priority-category data (Art 2(2)(k)) and whether Art 25(2) excludes it as
  general purpose software, which section 13.3 weighs; and whether to declare
  FerroTASK an EHR system ahead of time with `eehrxf` and `ehds-logging`.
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
  the drafts' definitions and modules. **Decision:** FHIR exposure of FerroTASK's state
  (`PlanDefinition`, `Task`, `CarePlan`) goes through FerroBRIDGE later and
  stays out of FerroTASK; FerroTASK keeps its own API and CDS Hooks, and
  takes `fhir-types` only for the FHIR resources CDS Hooks carries. FerroTASK's own
  design, the family's split of products by protocol.
- **A clinical viewer.** Clinicians see FerroTASK's outputs in their own EPD
  (section 12).
- **Clinical content.** Cadasto ships no guideline or plan for production use
  (owner decision 1); the examples are test material (section 14).
- **Scheduling and resource allocation.** The Task Planning draft leaves
  them to the scheduling system: a plan references an external appointment
  through `APPOINTMENT_EVENT` and states the kind of performer through
  `PERFORMER_SPEC` ("What PROC 1.7.0 had that this draft leaves out").
- **Cost tracking**, which the draft leaves to financial systems.
- **Learned or statistical components** (owner decision 2).

## 24. Reuse

The owner's rule: FerroTASK reuses the family's published crates and never
duplicates them. A need a family crate covers is met through that crate. A
gap in one is an issue on its owning repository, fixed and released there,
and the FerroTASK work that needs it waits for the release (the family's
shared-crate rule). No FerroTASK module models, parses or speaks what a family
crate already does. Versions are pinned in `docs/VERSIONS.md`.

### 24.1 From FerroEHR: the openEHR crates

| Crate | What FerroTASK takes |
|---|---|
| `openehr-base` | the BASE foundation types (`Iso8601_*`, identifiers, `Interval`), the types EL literals and context variables carry |
| `openehr-rm` | the RM 1.1.0 types (`v1_1`) for compositions, entries, `OBJECT_REF`, `AUDIT_DETAILS` and data values, and the RM 1.2.0 types (`v1_2`) the drafts' models build on |
| `openehr-its` | the canonical JSON codec, the OPT 1.4 reader (`opt14::from_xml`) that data requirement paths are checked with at load (section 9.2), and the generated ITS-REST 1.1.0 client (`rest-client`), which is the production CDR adapter of section 9.1 |
| `openehr-query` | the AQL lexer, parser, typed AST and canonical printer: data requirements built as AQL trees and printed, stored queries parsed (section 9.2) |
| `openehr-sdt` | the Web Template and FLAT formats and RM instance checks: compositions built through the customer's template and checked before commit (section 9.4) |
| `openehr-adl` | ADL2 parsing, validation against the RM extended by the PROC 2.0.0 draft's class table, flattening and OPT2 compilation, for the definition library of section 4.3 |
| `openehr-am` | the AOM 1.4 and AOM2 models the OPT reader of `openehr-its` builds on |
| `openehr-term` | the openEHR terminology and its code sets (composition category, setting, ISM states) used in committed compositions |
| `openehr-lang` | the EL parser, type checker and evaluator over `ast::Expr` (section 5.1) |
| `openehr-proc` | the PROC 2.0.0 draft's generated model (`draft::proc_2_0`, the `draft` feature): definitions, execution records and history events (section 4.1) |
| `openehr-cds` | the CDS 3.0.0 draft's generated model (`draft::cds_3_0`, the `draft` feature) (section 4.1) |

### 24.2 From FerroSYS, FerroSMART and FerroUI: the `ferrohealth-*` crates

| Crate | Home | What FerroTASK takes |
|---|---|---|
| `ferrohealth-config` | FerroSYS | the bootstrap file of section 25.11: file, environment, `--set`, `deny_unknown_fields` |
| `ferrohealth-secret` | FerroSYS | `_file` and environment secrets and secret strings for the store, CDR and terminology credentials, the HMAC keys of section 8.4, the lookup key, the anchor signing key, the three journal keys and the key-encryption key of section 8.5, and the user-assertion signing key of section 11.3; behind its `key-wrap` feature, `key_wrap::LocalKeyWrap` wraps the per-EHR keys under the key-encryption key (section 8.5) |
| `ferrohealth-telemetry` | FerroSYS | the console and request log that carries the route template and never a body |
| `ferrohealth-health` | FerroSYS | the health indicator registry and lifecycle (store, CDR, terminology, scheduler) |
| `ferrohealth-server` | FerroSYS | the HTTP stack, TLS listener, bounded drain, `serve`, `config check` and `healthcheck`, the per-caller `caller_concurrency` and `caller_rate` (section 25.6), with TLS 1.3 alone and X25519MLKEM768 first on the listener and in the provider every other rustls client takes (section 26) |
| `ferrohealth-openpgp-pq` | FerroSYS | the RFC 9980 ML-DSA-65+Ed25519 (algorithm ID 30) keys, certificates and detached signatures of the anchors, checkpoints, restore epochs, lost-instance records, journal entries and fork records of section 8.5, pinned exactly with the rPGP (`pgp`) release its public API names (section 26) |
| `ferrohealth-usage-report` | FerroSYS | the FerroPULSE usage report |
| `ferrohealth-perf` | FerroSYS | the perf gate against the previous release (section 16) |
| `ferrohealth-smart` | FerroSMART | the SMART App Launch 2.2.0 resource server and its JWS verification, the CDS Hooks client profile `resource::cds_hooks` of section 11.2 (section 24.5), the RFC 7523 client assertion (`client::assertion`) FerroTASK authenticates with, and the RFC 8693 onward exchange of sections 9.5 and 11.3 |
| `ferrohealth-session` | FerroSMART | the console's sign-in and server-side session (section 12) |

### 24.3 From FerroAUDIT

| Crate | What FerroTASK takes |
|---|---|
| `ehds-logging` | one EHDS Annex II §3.2 access record per access to patient data, with its retention floor (sections 8.1, 11.5) |
| `ihe-atna` | the BALP `AuditEvent` sent to the deployment's audit record repository (section 11.5) |

### 24.4 From FerroBRIDGE

| Crate | What FerroTASK takes |
|---|---|
| `fhir-types` | the FHIR R4 resources CDS Hooks 2.0.1 carries in hook context (`draftOrders` and the like) |
| `ferrobridge-term` | the FHIR terminology client: `ValueSet/$validate-code` and `CodeSystem/$subsumes` for the CDS terminology functions (section 5.4), through the server's adapter behind the CDS `TerminologyServer` port |
| `ferrobridge-fhirpath` | taken for its `ucum` module (`Canonical`), through which quantities in different units compare (section 6.6); its FHIRPath evaluator is not used, since FerroTASK asks for no CDS Hooks `prefetch` (section 11.2) |

### 24.5 The family crate features FerroTASK needs

A gap in a family crate is an issue on the crate's owning repository, and
no FerroTASK copy stands in for it. FerroTASK takes these features:

- `openehr-proc` and `openehr-cds`: the drafts' computable forms as
  `draft::proc_2_0` and `draft::cds_3_0` behind each crate's `draft`
  feature (section 4.1).
- `openehr-adl`: the class tables of the generated models, case-insensitive
  regular-form primitive names and the check of a non-RM instance against
  an OPT2, which holds a definition to its template (rule D7, section 4.3).
- `ferrohealth-smart`, three pieces the CDS Hooks lane rests on:
  - **the CDS Hooks 2.0.1 client JWT profile** of the resource server
    (`resource::cds_hooks`). It checks `aud` against the invoked endpoint
    URL, `iss` and `jku` against allow-lists, fetches a JWK Set only from an
    allow-listed `jku`, requires `kid` and `typ`, and records each `jti` in
    a replay store replicas share. The verified client is a caller
    FerroTASK maps (section 11.3); its JWT is never forwarded.
  - **the client side of the onward exchange for an asserted user**
    (`client::onward::AssertedUser`, `Onward::assert_user`). It sends a JWT
    user assertion the product signs itself (header `typ`
    `user-assertion+jwt`, `aud` the token endpoint URL, no `acr`) as the
    `subject_token` (`urn:ietf:params:oauth:token-type:jwt`) with no
    `actor_token`, and authenticates as the product. It refuses an issued
    token that does not name the asserted subject, lacks the `act` claim
    naming the product, grants a scope beyond the configured ceiling,
    outlives the assertion or carries a refresh token.
  - **the authorisation server's trusted assertion issuer**
    (`[[ferrosmart.assertion_issuer]]` in FerroSMART, for professionals
    only). It accepts a JWT subject token from a configured issuer, scoped
    by the subjects it may name, the audience and the scopes; checks the
    signature, `typ`, `aud`, an `exp` at most 5 minutes ahead and single
    use; and issues a token naming the subject with an `act` claim naming
    the issuer, scopes within the subject's own grant and the issuer's
    ceiling, and the `acr` of that grant. It exchanges only for a subject
    holding a live grant with a `Practitioner` or `PractitionerRole`
    `fhirUser`, and the token carries no purpose-of-use override, no
    break-glass and no refresh token. An authorisation server without it
    cannot serve FerroTASK's CDS Hooks users, and evaluation fails closed
    (section 11.3).

  Both the user assertion and the CDS client JWT take an ML-DSA-65 key,
  and the family's tests of each are what show them safe in the inventory
  of section 26.
- The reference CDR: the access record names the `act` chain of a
  delegated token for every user; the system caller is bound by every
  restriction and declares `ferroehr-restriction-binds-system` (section
  11.3); `[[authz.strong_clients]]` (section 11.3); the feed read `?after=`
  with its `410` below the pruned horizon, the erasure tombstone served to
  every granted reader and the `42d` default feed retention (section 9.3);
  and `GET /admin/ehr-existence` (section 8.5).

`ferrohealth-secret`'s `KeyWrap` (FerroSYS #622) wraps the per-EHR keys
through its `LocalKeyWrap` adapter, over the key-encryption key of section
8.5; a KMS adapter would implement the same trait. `ferrohealth-session`
gives the console `private_key_jwt` (FerroHEALTH/FerroSMART#1253) and the
SMART standalone and EHR launches (#1255), and `ferrohealth-smart`'s
`jws-algorithm` feature gives `ferrotask-operator-api` the JWS `Algorithm`
type alone (#1254) (section 12).

## 25. Operations

No specification governs anything in this section: each decision is
FerroTASK's own design. The operator's side of it is in `docs/deployment.md`
(the CDR's service identity and grants, the scope each route needs, a CDR
other than the reference CDR) and `docs/backup-and-restore.md`.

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
on every publisher pass and scheduler tick, and in every acting request. When a replica finds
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
   decision record route answers "record lost in restore at T" for them
   (section 11.4).
2. **The journal.** The server's recovery lane, as the application role,
   replays from the sink the entries of the replay window the `safe_mode`
   row records once the epoch is written, each verified against the
   certificate of its role's journal key, by sequence: every entry above the store's `journal_head` at the restore,
   up to the sink's highest when safe mode was entered. Each is a change
   that committed on the lost store (section 8.5). Each is applied under
   its original sequence, with its outbox row written already marked
   published, and writes no new journal entry, so the sink holds each
   change once; `erasure replay` applies the privacy entries of step 3 the
   same way. The store's own rows that the sink already holds, as after a
   restore between a commit and its mark, are marked by the publisher's
   test of section 8.5, and the entry that entered safe mode, allocated
   above the sink's highest, appends after them. The server refuses any
   entry signed under another role's key. At an entry under a key no certificate names it stops, so nothing is applied out of its order, and goes on once the certificate is named or the entry is accepted by name (section 8.5). The lift and the restore report then name the entry, its key and how many patients whose erasure an entry from it on names can still be read. The privacy entries of the
   window are re-applied by `erasure replay` in step 3. A signer entry of
   the window, a restore epoch of an earlier restore, is already in the
   sink as a published head. Every artefact upload (from the bytes the entry
   carries), halt and its release, grant enablement and withdrawal,
   approval and retirement, `deployment` change, `user_mapping` change, contest and reviewer's outcome of
   the lost window is applied again, and the restore report records the
   window as replayed. A recall, a withdrawal, a retirement, a pin or a contest
   made in the window therefore holds again. An artefact uploaded in the
   window whose OPT the CDR now serves with another hash is refused as
   section 6.8 says, and a deployment that names it serves nothing. The
   upload's entry carries its canonical bytes and each template's id,
   format and SHA-256; the replay asks the CDR for each template and
   applies the upload, its templates stored again from the CDR's bytes,
   only when every hash matches. Otherwise the entry is refused with the
   reason `changed_opt`, naming the artefact, and the restore report lists
   it. A retirement is written again under its original entry when the
   restored store holds the artefact approved, and a deployment version,
   with the settings its entry carries, when the store holds the artefact,
   so a deployment of a refused upload serves nothing.
3. **Erasures.** The erasures of the lost window come from the journal and
   the CDR's feed, never from the audit record repository. The server
   queues the journal's erasure requests and the feed's `erase` events from
   the restored `feed_position` (section 9.3); in safe mode the feed reader
   moves no position and journals an `erase` event once step 2 is complete.
   The privacy role then runs `ferrotask erasure
   replay`. It re-applies the journal's candidate confirmations and
   dismissals, queues every erasure the whole sink names whose key the store holds, drains the queue as `erasure run --pending` does, and
   commits a journal entry that the replay is complete.
4. **Commit points.** The server reconciles each engine commit point with
   an intent and no outcome by AQL against the CDR, by its deterministic key
   (section 9.4). A found composition is recorded. A missing one is held
   under safe mode's global halt, and an operator releases or discards it
   after the lift (section 25.10). An erased subject's points went with its
   erasure in step 3. A commit made in the lost window has no point in the
   restored store. When re-processing derives its key again, the check
   before every write of section 9.4 finds and adopts it, a composition a
   person deleted since included, and holds the point for an operator when
   it finds none. For performers,
   once per safe mode and before the lift lets the worklist offer a task
   of a restored instance, the recovery lane of step 6 reads from the same
   AQL answer each commit key with the composition version it was
   committed in. A key that names a task of an execution the store holds,
   still `available` or `underway`, shows the task done in the lost
   window: the lane records it as completed, a `SYSTEM` event that names
   the entry and the version found, so no performer is offered work
   already done (`ferrotask_server::recovery`, `ferrotask_server::done`).
   Who worked it the CDR's commit audit names.
5. **Plans.** Timers are recomputed from state: every due instant is
   derived again from the restored executions, their timelines, their
   reached items and their live scopes (sections 7.5 and 8.3), instead of
   the restored `timer` rows, so no timer of a left scope is armed again.
   Once the recovery lane of step 6 has recorded the tasks done in the lost
   window, it reads each execution not ended in its own transaction: the
   definition its artefact holds, its live task plan, group and task
   scopes, and the instant each record was reached (a task plan's
   `start_time`, the time of an item's creation event). It derives their
   timers with the computation activation arms with, a `planned` task's
   `earliest_start` included, disarms every unfired, unclaimed timer of the
   execution and arms the derived set in its place. It runs once per safe
   mode, recorded in `timer_rearm` with the number of executions and
   timers, which the restore report states. They fire only after the lift.
6. **Lost work.** A composition committed since the restore point whose
   entries carry a `ferrotask` commit key in `workflow_id` naming a work
   plan execution the store does not hold shows work done in the lost
   window. Once the restore epoch is written, the server's recovery lane
   asks the CDR for every such key once per safe mode, by a stored AQL
   query under the service identity whose token reads the templates of the
   store's commit points and the templates its deployments watch, and
   records each such execution in
   `lost_instance`. Such executions cannot be reconstructed. Their entries
   stay in the CDR, and FerroTASK never restarts them by itself. The signer role runs `ferrotask restore-anchor
   --lost-instances`, which signs the lost-instance record of the restore
   epoch (section 8.5). The console lists them as lost by uid with their
   artefacts, and a new instance for the patient is started through the
   customer's EHR, since the console cannot name the patient (section 12).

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

**Leaving safe mode.** `ferrotask restore-report`, run as the application
role, prints the restore report (the procedure is `docs/backup-and-restore.md`): the epoch, the
replayed journal entries and any it refused, the unpublished window whose
changes are lost (section 8.5), the erasures run, the held
commit points, the timers recomputed, the artefacts refused for a changed OPT, the lost
instances and the entries a fork record superseded. After reading it, the clinical approver or administrator
role lifts safe mode through the halt API (section 25.10). The lift is a
journal entry that writes the lifted `safe_mode` row. It is refused before the journal replay is complete and before the restore epoch is written.
It is also refused unless the whole sink was read, to the last record it holds at that moment, and holds every entry the store published, no entry of the store forks from it, its chain verifies, every entry of it is in force in the store or refused as `changed_opt`, and every erasure in it is in force. In safe mode the publisher reads the whole sink after each pass that finds something newer in it, or that found the lift refused, and leaves the result in `sink_reading`; the lift itself, under the sink's lock, reads the sink's last record alone, compares it, and asks the store for the erasures. An erasure is in force when the store no longer holds the subject key it names; the erasures of the store's own journal, superseded ones included, and the `erase` events that wait for it are asked the same way. Nothing else gets past that but a gap accepted by name (section 8.5). The lift releases safe mode's global halt and the A2b suspension,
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
`commit_audit/time_committed` from the restore point. FerroTASK finds such a
CDR on the first read after the lift: a read after its restored position that
begins at the floor a read after the cursor serves, past the next event, was
answered from the cursor. It then rewinds the poll position to the newest
restore epoch's restore point, once per epoch (`poll::rewind_for_restore`),
and polls until the position passes the time of the restore, beside the
feed. A deployment that polls with no feed rewinds the same way. A gap the
CDR's withheld events leave reads the same as an unpositioned answer; the
poll it leads to delivers each commit again, at least once, and changes
nothing else. It finds lost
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
used only for logs, metrics and how long the scheduler sleeps.

At rest each lane sleeps until its next work falls due, read in one statement, at most a minute: the scheduler until a timer, a hold or a watch's currency, the commit lane until a point's retry or lease ends, the dispatch lane until an owed cancellation, and the delivery lane until a delivery's retry. A row change that gives a lane work notifies its channel (`ferrotask_due`, `ferrotask_commit`, `ferrotask_recovery`, `ferrotask_dispatch`, `ferrotask_delivery`) and wakes it; a lane's own claim notifies nothing. The change lane reads the CDR as it starts, so a commit made while the server was down is seen at once, and then every `poll_interval_seconds`.

### 25.5 Card and worklist language

CDS Hooks 2.0.1 carries no locale. Card and worklist text comes from the
decision module's term definitions, which the CDS 3.0.0 draft requires in
the original language and in every language the module's translations claim
(its terminology chapter), rendered in the language set per CDS client,
falling back to the deployment default and then to the module's original
language (section 11.2). A task's worklist text comes from its definition
the same way. The REST API takes the same per-client setting. Both are
runtime settings (section 25.11).

### 25.6 Rate limits

On top of `ferrohealth-server`'s request limits, each CDS client and each
API client has a concurrency limit on evaluations, a runtime setting
(section 25.11). A call over the limit answers `503` with `Retry-After`. AQL
polling (section 9.3) runs at a configured interval with a bound on queries
in flight, so FerroTASK's load on the CDR has a ceiling.

`ferrotask_server::limits` counts each client's evaluations in flight on
its replica with `ferrohealth-server`'s `caller_concurrency`, keyed as
FerroTASK's own design: a CDS client by the `iss` of its JWT, an API
client by the `client_id` of its access token. It reads `per_cds_client`
and `per_api_client` from the `limits` setting at each call, so a bound
lowered at run time applies to the next evaluation, and while the settings
cannot be served it admits none. An evaluation of the REST API is a `POST`
to `/evaluation`, held inside the guard for as long as its request runs;
one over the bound answers `503` with `Retry-After: 1` and its problem
details (section 11.1). The bound on AQL queries in flight is the
deployment's, shared by every replica: each poll query takes one of the
`cdr` setting's `poll_in_flight` slots, each a transaction-level advisory
lock (`ferrotask_store::poll::slot`), for as long as it runs, and a round
that finds every slot held stops and leaves the rest for the next round.
`poll_in_flight` is between 1 and 64.

### 25.7 Observability

Metrics and traces go out through `ferrohealth-telemetry` over
OpenTelemetry: evaluation counts and latencies per artefact, timer lag,
commit-point outcomes, CDR and terminology call latencies and errors,
unknown values an evaluation left uncommitted, per
artefact (section 6.3), and queue depths. The CDS Hooks latency is measured against its budget of p99
400 ms at the service (section 11.2). No metric label, span attribute or log line
carries a clinical value, an EHR id or a token.

### 25.8 When the CDR or the terminology server is down

- Calls are retried with bounded exponential backoff and jitter, and every
  attempt is in the history. An engine commit point waits after its `n`th
  failed attempt a uniform draw below `commit_retry_initial_seconds`
  doubled `n - 1` times, at most `commit_retry_cap_seconds` (the `cdr`
  runtime setting; 2 seconds, 10 minutes), so replicas that failed together
  do not retry together (`ferrotask_engine::backoff`). Each attempt is one
  row of the point's own history chain, keyed by its id as a decision
  record is, sealed under the EHR's key: the attempt number, the outcome
  (`adopted`, `committed`, `failed`) and for a failure the CDR status, the
  typed refusal class and the request id. The change lane waits between
  failed rounds by the same backoff, from its `poll_interval_seconds`
  doubled per failed round in a row, up to 64 times and one hour (or the
  interval, if longer), plus up to a tenth of that drawn at random, never
  less than the interval (`Backoff::rounds`, section 9.3).
- An engine commit point whose `commit_attempts` (5 by default) run out
  moves to a visible `commit pending` state, shown in the console's queues
  (section 12), and is never dropped. It is retried every
  `commit_retry_cap_seconds` by the commit lane of `serve`, or at once by
  an operator action (`ferrotask_store::commit::retry::retry_now`), which moves no `intent` point, writes its journal entry in the same transaction (8.5) and is refused while the sink cannot be written, with
  reconciliation (section 9.4) before each new attempt.
- A CDS Hooks call answers `503` with `Retry-After` and logs the reason,
  never an empty card list (section 11.2); a timer-driven evaluation is retried as a timer.
- Change events missed during an outage are recovered from FerroTASK's own
  feed position (section 9.3), or from the AQL poll watermark, each of
  which only moves forward once the events behind it are processed. A
  failed read moves neither, so the first round after the outage reads
  every event committed during it.

### 25.9 Keys

Every keyed index and every signature records the id of the key that made it
and its algorithm (section 26). A rotation adds a new current key; a retired
key stays for verification only, for at least the retention period of the
records it covers, and never makes a new digest or signature. `[keys] journal_certificates_file` holds the certificate of each role's journal key in use and of every retired one, and an entry is checked under the one it names. A compromised
key is retired at once, and the records it covers are marked in the console
as digested with a compromised key. Keys live in the secret store through
`ferrohealth-secret`, as `_file` secrets or environment values: the lookup
key, the anchor signing key, the three journal keys and the key-encryption
key of section 8.5, and the client keys of `[credentials]`, the service
identity's of which also signs the user assertions of section 11.3. The
anchor and journal keys are RFC 9980 ML-DSA-65+Ed25519 Transferable Secret
Keys, the user-assertion and client-assertion keys ML-DSA-65 keys, and every
HMAC, lookup and key-encryption key 256 bits (section 26). The
key-encryption key wraps through `ferrohealth-secret`'s `KeyWrap` (section
8.5). Rotating it, under a new key id, rewraps every per-EHR key in one
transaction, and the old key is destroyed once the oldest backup that needs
it expires. Rotating the lookup key is one job,
`ferrotask keys rotate-lookup`: holding the subject-key lock in exclusive
mode (section 8.5), so no new `subject_key` row is inserted meanwhile, it
sets the `lookup_key` row to the new key's id, then decrypts each
`subject_key` row's EHR id and re-indexes the row under the new key with its
key id. New rows take the new key from that commit on every replica, and
erasure searches under every retained lookup key throughout. The old lookup
key is retired only after the job completes, and then stays until the oldest
backup indexed under it expires.

### 25.10 Running plans and new versions

There is no live migration. A running execution finishes on the immutable
definition version it was created for, and a new version applies to new
executions. `replace_execution` abandons a running execution and creates
one on the new version, and the two histories name each other (the draft's
"Running executions and new definition versions", section 7.8). Retiring an artefact stops new instances and new evaluations from
hooks and the API, and an evaluation already running finishes. Executions
already running continue to their end on the versions they were created
for, so a `DECISION_CALL` in such an execution still evaluates the retired
module version it names. Any A2b grant on the retired hash stops with the
retirement.

**Halt switches for a recall.** A recall needs more than retirement, so
FerroTASK has a per-artefact halt and a global halt, set through the API by
the customer's clinical approver or administrator role and shown in the
console. A halt takes effect at once, with no redeploy:

- every evaluation of the halted artefact (all evaluations, for the global
  halt) is refused;
- a hook call to it answers `503` with no `Retry-After`, and a
  `DECISION_CALL` of it ends `failed`;
- no new execution of a halted plan is created or activated;
- the timers of its running executions are held and shown as halted, while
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

An `intent` point may already be at the CDR when the halt reaches it, since
its call may be in flight. Before holding it, FerroTASK reconciles it by its
key (section 9.4). A composition found is recorded as committed, with its
version, and the point is never held or discarded. Only a point the CDR does
not hold moves to `held`, shown in the console; a point the CDR could not be
asked about is held too, keeping the failure. Every commit point names the
artefact that generated it, and the commit lane reaches a point at once when
a halt names that artefact, whatever its next attempt time. After lifting
the halt, and only then, an operator decides each held point: release it,
which commits it after the same reconciliation, or discard it with a
recorded reason. A discard asks the CDR for the key first, so a point the
CDR holds is recorded as committed and never discarded. Lifting a halt never
commits a held point by itself. Each decision is a history record of the
point and a signed journal entry (`commit_point_decision`, section 8.5)
naming who decided and why (`ferrotask_server::commit::HeldPoints`).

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
| `[keys]` | bootstrap | every key source: the lookup keys, the key-encryption key, the process role's journal key, the three roles' journal certificates a replay verifies against (`journal_certificates_file`), the anchor signing key (8.5), each of the algorithm section 26 requires, and the public keys a `published` decision module's or definition's signature verifies under, by signer namespace (`[[keys.artefact_trust]]`, 6.8 and 7.1), which only the operator who runs the deployment changes, in the file, read at start; a newly trusted key admits no artefact by itself, since every artefact also waits for its clinical approver (10.2), the second person the change needs; keys never enter the store |
| `[credentials]` | bootstrap | the service identity's client key and mTLS certificate for the CDR (9.5), the privacy role's own CDR client credentials under `[credentials.privacy_cdr]` (8.5), each CDR identity `ferrohealth-smart`'s `oauth` table (`issuer` or `token_endpoint`, `client_id`, `client_auth = "private_key_jwt"`, `private_key_file`, `kid`) and the family's outbound `tls` table (`trust_roots_file`, `client_identity_file`), and the client credentials of the terminology server and of each external system, as `_file` secrets, and under `[credentials.outbound]` the family's outbound `tls` table an `https` call to a peer the runtime names verifies against, such as an event subscription's endpoint, and under `[[credentials.systems]]` one entry per external system or organisation, its `service` name or its `organisation`'s `PARTY_REF` with its `endpoint`, the family's outbound table (origin `url`, TLS, credential and retry) |
| `[auth]` | bootstrap | `ferrohealth-smart`'s section: each authorisation server whose tokens the resource server trusts, with its audience (11.5), and the `post_quantum_only` switch, on unless set (26); beside it `public_url`, FerroTASK's public base URL, the default audience and the base of each CDS Hooks endpoint URL a client's JWT names (11.2), and `administrator_claim`, the role that names the administrator: without them no operator can sign in to make the first change |
| `[audit]` | bootstrap | the audit record repository of `ihe-atna` with its credentials, the spool directory and the category map (11.5): every runtime settings step writes its access record through this lane, so the lane cannot be configured from the settings it records |
| `[usage_report]` | bootstrap | the FerroPULSE switch of `ferrohealth-usage-report`, read at start and off in every test lane |
| `terminology` | runtime | the terminology server URL and FHIR version (5.4); its credentials are under `[credentials]` |
| `decision_record` | runtime | `value_snapshots` (8.4), a privacy choice of the controller |
| `automation` | runtime | `unattended_clinical`, the A2b deployment switch (10.2), beside the grants and approvals already in the control plane |
| `retention` | runtime | the periods per table group, artefact kind and data category (a deployment's category keyed as `terminology_id|code_string`, so one code in two terminologies is two categories), the floor with its Art 5(1)(e) assessment reference (8.1), the backup horizon the operator keeps (8.5, 25.1), which decides when a retired key may be destroyed (25.9), and through the default history period the sink's retention (8.5) |
| `journal` | runtime | `publish_interval`, how soon the publisher tries a failed pass again, and `segment_interval`, how often a new sink segment opens (8.5) |
| `cds_clients` | runtime | each trusted client: its `iss`, its `jku` allow-list or the `jwks_uri` of the key set it handed over, the clock tolerance, its card language and the `algorithms` its JWT may use, a narrowing of the default list (11.2, 25.5, 26.4); the user mapping stays its own control-plane table (11.3) |
| `cdr` | runtime | the ITS-REST base URL, the `subject_namespace`, the scope ceiling of the token exchange, the lifetime of a CDS Hooks user assertion (60 s by default, at most 300 s), the interval at which the declared capability is read again, the AQL poll interval with its bound on queries in flight, and the change feed reader, none by default (9.3, 9.5, 11.3) |
| `systems` | runtime | the endpoint of each organisation an `EXTERNAL_REQUEST_TASK` posts to, and the systems a `SYSTEM_REQUEST_TASK`'s `SYSTEM_CALL` reaches, each with every operation FerroTASK may call: its endpoint, its signature and its one action class; every one of them may send callbacks, each as the OAuth 2.0 client its `client_id` names (7.6, 10.1, 11.1) |
| `limits` | runtime | the evaluation concurrency per CDS client and per API client (25.6); the HTTP request limits stay under `[server]` |
| `locale` | runtime | the deployment's default card and worklist language (25.5), its IANA time zone (25.3) and its ISO 3166-1 alpha-2 territory, which an unattended score's composition names (9.4) |
| `roles` | runtime | the role claims that name the clinical approver, the privacy officer, the operator, the reviewing role, the assigner (the right to assign and reassign a task, 7.7) and the record corrector (the right to correct records, 7.3), the author identity table of 10.2, and the `performers` list that maps a role claim to a `PERFORMER_SPEC` role code (7.7); the administrator claim is bootstrap |
| `worklist` | runtime | `claim_lapse_minutes`, after which a claim on a task still `available` lapses (7.7); 480 by default, none keeps every claim |
| deployments, approvals, grants, halts, user mapping | runtime | control plane, each in its own table (8.1) |

**Effect without a restart.** Each replica holds the current settings as
one immutable snapshot with its settings version. A committed change sends
a PostgreSQL `NOTIFY` in its own transaction, and each replica reads the
newest version on each notification and each time its listener connects
again, since a change may have committed while none listened. Every request reads the
snapshot once at entry and keeps it to its end. Where a stale snapshot
could do harm, the acting transaction reads the row itself: an A2b
application and an engine commit read the `automation` row in their own
transaction, so switching A2b off stops the next A2b action on every
replica. A new terminology server or
CDR URL applies to the next call, and a call in flight finishes against
the old one. A time zone change applies to timers created after it, since
each timer keeps the rule and zone it came from (25.3).

**Validation before storage.** Each group has a typed schema in
`ferrotask-operator-api`, which the console compiles against too, versioned
by the settings schema version, with every field typed and every unknown
field refused; the checks that need the server's state stay in it. A write
names the group, the settings version it replaces (`If-Match`) and the new
value. The server checks types, ranges and cross-references, such as an IANA
zone in the pinned tz database, a BCP 47 language tag, an `https` URL, a
retention period at or above the floor, a terminology id spelled once, a
role claim no two roles share, and the CDR declaration of section 11.3
before `unattended_clinical` turns on. It refuses an invalid value with
`422` and every failing field path before anything is stored, and answers
`412` to an `If-Match` that names an older version. A valid write commits
the row, its outbox entry and its access record in one transaction.
Approving a pending proposal validates it again against the settings current
at that moment. `ferrotask artefact check` runs the same loaders offline
against a settings document in this schema (`schema_version` and every
group under `settings`, a missing group at its default) or the settings of
the store it is pointed at, with the OPTs as files and the trusted keys as
`[[keys.artefact_trust]]` reads them, so it reads no CDR and
checks a `published` module's signature. It loads the files in the order
given into one set, so a definition's decision calls resolve against the
modules before it, prints each refusal with its rule (D1 to D10) or load
code and JSON pointer, and exits 1 on a refusal (`--help` names the flags).
FerroTASK's own design.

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
| Operational | `journal`, `limits`, `worklist`, the default language and a client's card language | one administrator |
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
made by `ferrotask keys journal-key --role application`), and the health document names each
group that still holds its default (the `settings_at_default` fact of
`/health/info`, beside `settings_version`; a `settings` readiness indicator
is down while a replica cannot serve its settings):

- A2b off;
- no trusted CDS client, so no service call is trusted and no card goes out;
- no CDR URL, so the CDR readiness indicator reports it unset and nothing
  evaluates against a CDR;
- no terminology server, so an evaluation that asks a terminology question
  ends with status `failed` (5.4);
- no external system;
- retention three years with a three-year floor, a 35-day backup horizon,
  and value snapshots off;
- a 2-second publish interval and a one-month sink segment;
- no time zone, so a plan with a timer in local time is refused at
  creation until one is set;
- no default language, so text falls back to the module's or the
  definition's original language;
- no role claim besides the bootstrap administrator's, so no clinical,
  privacy or reviewing step can be approved until the roles are set.

## 26. Post-quantum

**Owner decision 17 (2026-12-09):** FerroTASK is post-quantum safe from the
start, the same way the family already is, with the family's choices and
crates and no copy of them. This section records each choice and its
ground; sections 8, 9.5, 11.2, 11.3, 11.5, 24 and 25.9 apply it. Where a
use cannot be made safe, it says so and why. The machine-readable inventory
of every cryptographic use, its README badge and the tests behind each safe
row are `conformance/post-quantum.tsv` and `docs/post-quantum.md`, as
FerroEHR and FerroSMART keep theirs.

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

- **Key exchange.** `ferrohealth-server` 0.17 offers X25519MLKEM768 first
  on its listener, then X25519, P-256 and P-384 for a peer without it. Its
  `run::Run`, which the binary starts through, installs that provider as
  the rustls process default, which every `reqwest` client of the binary
  takes, and `sqlx` builds from the aws-lc-rs default provider, which also
  offers the hybrid group first (FerroSYS
  `crates/ferrohealth-server/src/tls.rs`). It speaks TLS 1.3 alone unless
  `min_version` lowers it, and FerroTASK never lowers it (section 8).
- **OpenPGP signatures.** FerroEHR signs its access-log checkpoints, its
  bundles, its system-log seals and `VERSION.signature` with ML-DSA-65+Ed25519
  through `ferrohealth-openpgp-pq` 0.2.0 (FerroSYS), refuses a classical
  signing key at boot and verifies its own records against
  ID 30 certificates alone.
- **JOSE.** `ferrohealth-smart` 0.44 signs and verifies every JWS in its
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
OpenSSL or `native-tls`, and a `cargo deny` ban in `deny.toml` keeps it so,
so no second TLS library can offer a different order. A peer that offers no hybrid group still connects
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
documentation tells an operator to set it on their own server. This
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
of section 11.3 and every `private_key_jwt` client assertion FerroTASK sends
(the service identity of section 9.5, the privacy role's own CDR identity
and the token exchange of section 11.3) are signed with ML-DSA-65 (RFC 9964
§5) by an `AKP` key, the parameter set FerroSMART's own keys use. JOSE has
no composite in the family, so ML-DSA-65 alone is the post-quantum form. A
classical key in either place stops `config check` and the start. FerroSMART
verifies both: the client assertion against `token::assertion::ALGORITHMS`,
which lists the three ML-DSA parameter sets, and the user assertion through
the same key lookup, which takes any algorithm the client's registered key
verifies. FerroSMART's tests show both with an ML-DSA key and hold the user
assertion to the client assertion's list (section 24.5).

**Access tokens.** FerroTASK's resource server verifies an access token
with ML-DSA-44, ML-DSA-65 or ML-DSA-87 alone by default: its configuration
sets `ferrohealth-smart`'s `[auth] post_quantum_only = true`, and the
authorisation server signs FerroTASK's tokens with ML-DSA-65 (FerroSMART's
`access_token_signing_alg`). An operator whose authorisation server cannot
sign with ML-DSA turns it off, and the access-token row is then not safe
for that deployment. This is stricter than FerroEHR's default, which leaves
the setting off for issuers that still sign classically; FerroTASK starts
with no such issuer. The console's sign-in through
`ferrohealth-session` sets its `oidc.algorithms` to the three ML-DSA
parameter sets by default, the same way; unset, the relying party's own
list would also take classical ID tokens.

**CDS client JWTs.** CDS Hooks 2.0.1 §JWT Signing Algorithm forbids `none` and
every symmetric algorithm, names ES384 and RS384 "RECOMMENDED" at its
publication, says that "stronger and better algorithms are continually being
introduced" and that clients "SHOULD continually re-evaluate their choice",
and leaves the service to "consider the algorithms they understand and trust".
The text names no closed list, so accepting ML-DSA conforms. **Decision:** the
CDS client profile's `algorithms` (`resource::cds_hooks`) is configured with
ES384, RS384, ML-DSA-44, ML-DSA-65 and ML-DSA-87 by default. The list is a
configurable list of `ferrohealth-smart` algorithms, so this needs no
FerroSMART change. Dropping ES384 and RS384 by default would refuse every CDS
client that follows the text's recommendation, and the EPDs FerroTASK serves
sign that way today. The client chooses its algorithm, so a call from a client
signing ES384 or RS384 is quantum-vulnerable, and the inventory scores the row
safe only for a client signing ML-DSA. An operator whose clients all sign
ML-DSA narrows the list to the three ML-DSA parameter sets.

### 26.5 Symmetric primitives

| Use | Primitive | Why it stays |
|---|---|---|
| per-EHR keys sealing every subject identifier, value snapshots and contest statements (8.5) | AES-256-GCM, a fresh 256-bit key per EHR, wrapped under the 256-bit key-encryption key by AES-256 key wrap with padding (RFC 5649) through `ferrohealth-secret`'s `KeyWrap` | AES-256 is Category 5 (IR 8547 §4.1.3, Table 6) |
| the subject-key index and its advisory lock (8.5) | HMAC-SHA-256 with 256-bit keys | an approved keyed hash with at least 128 bits of classical security meets Category 1 or above (IR 8547 §4.1.3); a 256-bit key and SHA-256's Category 5 preimage strength (Table 8) leave about 128 bits against a quantum key search |
| history chains, Merkle roots, content hashes of artefacts and OPTs, journal entry hashes | SHA-256 | Category 2 for collisions and 5 for preimages (IR 8547 Table 8) |

A quantum key search (Grover's algorithm) gives at most a square-root
speed-up, so a 256-bit key keeps about 128 bits against it, which is why
the 256-bit block cipher key is IR 8547's Category 5 reference (Table 1).
None of these needs a change. A lookup key shorter than 256 bits is
refused (`KEY_BYTES`, 32 bytes, in `ferrotask-store`). SHA-384 would add collision margin to
the chains (Category 4), and section 26.6 makes that a later choice with no
migration.

### 26.6 Algorithm ids and rotation

Every signature, digest, chain hash and sealed value names its algorithm
beside its key id, so a later change of algorithm adds a key and a new id
and rewrites nothing:

- an OpenPGP signature carries its public-key algorithm (30), its hash
  algorithm and the issuer's v6 fingerprint in its packet, and its store
  row repeats the algorithm id;
- a JWS carries `alg` and `kid` in its header;
- the subject-key index carries `hmac-sha-256` beside the lookup key id
  (sections 8.5 and 25.9);
- each history row and each checkpoint names its hash algorithm, `sha-256`;
- each sealed value names `aes-256-gcm` and each wrapped key `aes-256-kwp` beside its key id.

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
