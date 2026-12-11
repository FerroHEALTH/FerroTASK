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
6. Guideline evaluation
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

**Pending rewrite against the drafts.** Parts of this section still name GDL2 2.0.1 or PROC 1.7.0; #549 restates it against the drafts.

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
        CORE["Engine core, no I/O<br/>CDS evaluator, TP executor,<br/>automation policy"]
        LANG["openehr-lang<br/>EL parser; EL type checker<br/>and evaluator pending in FerroEHR"]
        MODELS["openehr-proc<br/>generated TP model<br/>pending in FerroEHR"]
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
| Task Planning 2.0.0, FerroHEALTH draft (`docs/drafts/proc/`) | FerroHEALTH draft, written because PROC Release-1.7.0 is RETIRED and its development line PAUSED (SPECPROC-56) | the design FerroTASK executes, sections 4, 5 and 7 |
| Decision Language (DL), PROC | PAUSED; execution model "TBD" | not implemented; the Task Planning draft leaves it out and calls CDS decision modules, section 5.3 |
| TP Visual Modelling Language (TP-VML), PROC | PAUSED | read as iconography for the console's plan graph, no interchange format |
| Expression Language (EL), LANG development | DEVELOPMENT | the language of TP conditions, parsed by the EL parser of the family's `openehr-lang` crate, section 5.1 |
| CDS 3.0.0, FerroHEALTH draft (`docs/drafts/cds/`) | FerroHEALTH draft | decision modules, their data requirements and their evaluation, sections 5, 6 and 9 |
| GDL2, CDS Release 2.0.1 | STABLE | not implemented: the CDS 3.0.0 draft replaces it (owner decision of 2026-12-10) |
| ITS-REST 1.1.0 | EHR, Query, Definition, System STABLE | the CDR wire, through the published `openehr-its` client, section 9 |
| HL7 CDS Hooks 2.0.1 | STU 2 Release 2 | the decision-time push to the EPD, section 11.2 |

### 2.1 Task Planning: the 2.0.0 draft replaces Release-1.7.0

PROC Release-1.7.0 carries the status RETIRED on all five of its documents,
and its development line carries PAUSED. By the owner decision of
2026-12-10 FerroTASK never implements it and keeps no compatibility with
it: FerroHEALTH writes its own Task Planning 2.0.0 draft
(`docs/drafts/proc/`), which FerroTASK implements, beside the CDS 3.0.0
draft (`docs/drafts/cds/`). The store's history and execution records
move from the generated `openehr-proc` `v1_7` types to the draft model with
#505 and #57, and the vendored Release-1.7.0 text and its patches are
removed (#471).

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
| Task Planning | FerroHEALTH's PROC 2.0.0 draft at the commit of `docs/drafts/proc/`, with its computable form `openehr_proc_2.0.0-draft.bmm.json`; it pins the BASE, RM, LANG and CDS versions it builds on in its "Base versions" | the design of record for execution; section 2.1 |
| Decision support | FerroHEALTH's CDS 3.0.0 draft at the commit of `docs/drafts/cds/`, with its computable form | the design of record for decision modules; GDL2 Release-2.0.1 is not implemented |
| Expression Language (LANG) | development, `openEHR/specifications-LANG` at `46406fe57c606aba7c0c7a9fd60a31bc7749c175`; EL DEVELOPMENT | TP conditions are EL strings (TP §5.2); no released EL text exists (LANG Release-1.0.0 predates EL) |
| EL grammar | the grammar `openehr-lang` vendors and parses: `openEHR/openEHR-antlr4` `reader_common/src/main/antlr/{ElParser,ElLexer}.g4` with their imports, at `767ce2137eef5fbf4e74251280244a831c2c874c` (2026-10-09) in `openehr-lang` 0.12.0, which vendors it; FerroTASK records the pin and keeps no second copy (the family reuse rule); Apache-2.0 | the grammar EL Appendix A names; its published include path is wrong (upstream report 8); FerroTASK takes the pin of the crate that parses it, section 24 |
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
own. The store's history and execution records still use the generated
`v1_7` module of PROC Release-1.7.0 until #505 and #57 move them to the
draft model.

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
  immutable and keyed by the SHA-256 of its content (#55).
- **Task Planning archetypes and templates (Q1, settled on #67):** ADL2
  archetypes and templates of the draft's definition classes go into a
  definition library, an `openehr-adl` `ArchetypeRepository`, each
  validated against the RM extended by the draft's class table and each
  template compiled to its OPT2 (`ferrotask_tp::template`, #375). The
  definition itself stays the canonical-JSON instance above. The check of a
  definition against the template its `archetype_details.template_id`
  names (the draft's rule D7) joins once FerroEHR #7476 ships the instance
  checker (#375). FerroTASK writes no ADL parser, validator, flattener or
  instance checker (section 24.5). FerroTASK's own example archetypes and
  templates are CC BY-SA 4.0 (section 14).
- **CDS decision modules** are read as canonical JSON onto the generated
  `draft::cds_3_0` model (#497).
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
that a published crate is reused and never duplicated. `openehr-lang` 0.12.0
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
| Lexing and parsing every `elExpression`, operator precedence from the grammar (the tables patched to it, #114), literals as Foundation Types, decision tables, the `matches` leaf and the quantifiers, into `ast::Expr` | reused: `openehr-lang` 0.12.0 (`v1_1::el::ast`, `v1_1::lexer`) |
| Type checking an `ast::Expr` against a caller's type environment | reused: `openehr-lang` 0.12.0 (`v1_1::el::check`, `v1_1::el::types::TypeEnv`) |
| Evaluating an `ast::Expr` against a caller's value environment | reused: `openehr-lang` 0.12.0 (`v1_1::el::eval`, `v1_1::el::value::ValueEnv`) |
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

**The version.** `openehr-lang` 0.12.0 publishes all three functions with
the grammar's precedence and the BASE number sizes (FerroEHR #7392), and
FerroTASK checks every expression through it in its `expression` module
and evaluates through its `condition` module. Q2 is closed: the EL subset is the one `openehr-lang`
realises.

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

### 5.2 Guideline expressions

Decision module expressions follow the CDS 3.0.0 draft's expression chapter
(`docs/drafts/cds/master04-expressions.adoc`) and go through the same
`expression` check as plan conditions (section 5.1); the modules themselves
load with #497. FerroTASK reads no GDL2 2.0.1 guideline (owner decision of
2026-12-10).

### 5.3 The Decision Language is not implemented

**Decision:** FerroTASK does not implement the Decision Language. Ground: DL is
PAUSED, its execution model is "TBD" (DL §2.2), its output section is "TBD"
(§3.10), its requirements are "only very rough for now" (§2.1), and it has no
grammar, only an abstract syntax. An implementation would be FerroTASK's own
language wearing DL's name. The Task Planning draft leaves DL out ("What PROC 1.7.0
had that this draft leaves out"): decision logic lives in CDS 3.0.0
decision modules, which a plan calls through a `DECISION_CALL` from a
`DECISION_TASK` or to populate an `EXTERNAL_VARIABLE` (the draft's
"Decision calls", #507). If DL is resumed upstream with an execution model,
the decision is reopened.

### 5.4 Terminology

**Pending rewrite against the drafts.** This section reads subsumption through GDL2 term bindings; the CDS 3.0.0 draft's terminology rules replace it with the module evaluation (#498).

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

## 6. Guideline evaluation

**Pending rewrite against the drafts.** Sections 6.3 to 6.7 state their choices in GDL2 terms; each is restated against the CDS 3.0.0 draft, or removed where the draft governs it, with the module evaluation (#498) and its decision record (#488).

Guideline evaluation follows FerroHEALTH's CDS 3.0.0 draft
(`docs/drafts/cds/`), whose reader and evaluator land together. FerroTASK
evaluates no GDL2 2.0.1 guideline (owner decision of 2026-12-10). The
choices below that no specification governs, absent and repeated values,
numbers and time, and compile at load, hold for every artefact the engine
evaluates.

### 6.1 One evaluation

The CDS 3.0.0 draft governs this (`docs/drafts/cds/`).

### 6.2 Rule order: one pass by priority

The CDS 3.0.0 draft governs this (`docs/drafts/cds/`).

### 6.2.1 What a rule may read and assign

The CDS 3.0.0 draft governs this (`docs/drafts/cds/`).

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

The CDS 3.0.0 draft governs this (`docs/drafts/cds/`).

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

### 6.7 Constructs beyond the text

The CDS 3.0.0 draft governs this (`docs/drafts/cds/`).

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

Sections 7.3 to 7.8 execute the PROC 2.0.0 draft and name its sections;
sections 7.1 and 7.2 cite the TP Release-1.7.0 text by section number.

### 7.1 Where the plan definition lives

**Pending rewrite against the drafts.** Sections 7.1 and 7.2 cite PROC 1.7.0 for where definitions and instances live and for the three phases; the draft's "Phases" and "Running executions and new definition versions" replace them with the execution records (#57) and the execution operations (#62).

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

The lifecycle FerroTASK executes is the PROC 2.0.0 draft's
(`docs/drafts/proc/openehr_proc.adoc`, "Task lifecycle"); the section names
in this section are the draft's. `TASK_STATE` has nine states: `planned`,
`available`, `underway` and `suspended` are open; `completed`, `cancelled`,
`abandoned`, `failed` and `entered_in_error` are terminal. `completed` and
`cancelled` count as success for the enclosing group, `abandoned` and
`failed` as failure, and `entered_in_error` as no outcome: the group reads
its state as if the execution did not exist. A task execution is created in
`planned`, a retry's included.

The draft's Transitions table is closed: "no transition between task states
exists but these". FerroTASK encodes it as one table in
`ferrotask_engine::lifecycle` over the generated `TASK_STATE` and
`TASK_TRANSITION` of `openehr_proc::draft::proc_2_0`, and every other move is
a typed refusal that names the state, the verb and the cause.

| From | Verb | To | Who may cause it |
|---|---|---|---|
| planned | `enable` | available | the engine, when "Availability" holds; a performer only by confirming the engine's `enable` proposal |
| planned | `start_early` | available | a performer, when the item's `start.override` allows it, or by confirming a `data_absent` proposal, whatever `start.override` says |
| planned, available | `cancel` | cancelled | a performer, for a task that is not required; the engine on an exit with outcome `cancelled`, a join that completed without the task, the end of its enclosing scope, or the end of its execution |
| planned, available | `abandon` | abandoned | a performer; the engine on an exit with outcome `abandoned` or a timeout with outcome `abandon` |
| planned | `fail` | failed | the engine on a timeout with outcome `fail` |
| available | `commence` | underway | a performer; the engine when it dispatches a blocking dispatch task or starts a decision task or a sub-plan task |
| available | `complete` | completed | a performer who does the work in one step; the engine on a non-blocking dispatch, which records only that the work was sent |
| available | `fail` | failed | the engine when a dispatch or call cannot be made, or on a timeout with outcome `fail` |
| underway | `finish` | completed | a performer; a callback `completed`; the engine when a decision task's evaluation ends `completed` or `not_applicable`, or a sub-plan or hand-off it started completed |
| underway | `suspend` | suspended | a performer; a callback `suspended` |
| suspended | `resume` | underway | a performer; a callback `in_progress` |
| underway, suspended | `release` | available | the owner, or a performer with the right to reassign |
| underway, suspended | `cancel` | cancelled | a performer, for a task that is not required; the engine when a `HOLD` with outcome `cancel` ends, at once for a dispatch task that waits for a callback, when a sub-plan or hand-off it started ended `cancelled`, or for a decision task when its execution ends |
| underway, suspended | `abandon` | abandoned | a performer; the engine when a `HOLD` with outcome `abandon` ends, on a timeout with outcome `abandon` of a dispatch task that waits for a callback, or when a sub-plan or hand-off it started ended `abandoned` |
| underway, suspended | `fail` | failed | a performer; a callback `failed` or `rejected`; the engine when a call fails, a decision task's evaluation ends `failed` or `data_required`, a `HOLD` with outcome `fail` ends, on a timeout with outcome `fail` of a dispatch task that waits for a callback, or when a sub-plan or hand-off it started ended `failed` |
| any but entered_in_error | `mark_in_error` | entered_in_error | a performer with the right to correct records; never the engine |

The table holds 29 rows, `mark_in_error` written out once per state it
leaves. Each row admits only the causes its last column names, as typed
values: a performer, a callback outcome, one of the engine's own moves with
the generated outcome it carries (an `EXIT_OUTCOME`, a `TIMEOUT_OUTCOME`, an
`EVALUATION_STATUS`, an `EXECUTION_STATUS` or a `HOLD`'s outcome verb), or an
engine move a performer confirmed through a `PROPOSAL`. So an exit with
outcome `cancelled` can only cancel, a timeout with outcome `notify` moves
nothing, and a `HOLD` ends only by its own outcome. Whether a performer holds
the right a row asks for, and whether `start.override` allows a
`start_early`, are checked by the caller before it asks the table.

A group execution takes its state from "Aggregate state" (section 7.4) and
moves by `mark_in_error` only. Claiming, assigning and releasing an
`available` task are allocation, not lifecycle: they change `owner` and
record an `ALLOCATION_EVENT` (section 7.7). A task nobody has started is
never suspended; a performer who puts it aside releases it.

**The engine's own moves.** The engine moves a record only through the rows
whose last column names it, the aggregate rules, and the creation and arming
rules of the draft. A move the engine makes by itself is recorded with
`EVENT_SOURCE` `system`, `timer`, `state_trigger` or `callback`. A move a
person confirmed through a `PROPOSAL` is that person's act, recorded with
`source` `performer`, the person as `actor` and the proposal's `uid`. A move
the engine derives from patient data is a proposal unless the definition sets
`confirmation = none` on it (section 10.1).

**The never-list at the lifecycle.** The draft's never-list holds every
engine move whatever the definition says, and the table enforces the three
rules that a single move can break:

- the engine never moves a task that commits to an EHR to `completed`; only
  a callback `completed` from the party that did the work, or a performer,
  completes one, and a non-blocking dispatch's `complete` therefore applies
  only to a task that commits nothing;
- the engine never moves a record to `entered_in_error`;
- the engine moves a person's `underway` or `suspended` task only when a
  `HOLD` ends ("Interruption of underway work"). An exit, a join, a timeout
  or an execution's end opens the hold, offers the task to its owner with
  the reason, and applies the hold's outcome on `acknowledge_hold` or when
  `hold_until` passes. A dispatch task that waits for a callback is not
  held: the engine ends it at once and sends its target a cancellation
  through the dispatch channel (`sends_cancellation`).

**Proposals and holds.** `ferrotask_engine::moves` holds both records
over the generated `PROPOSAL` and `HOLD` of the draft. A proposal is made
`pending`, with no second one for the same move of a target while it is
pending, and no rejected move again until a variable of its basis changes.
`confirm_move` and `reject_move` are refused for a caller who is neither a
performer of the target nor holds the deployment's confirming role, and for
a proposal no longer `pending`. A confirmation applies the move as the
person's act (`Cause::Confirmed`) and is refused when the table no longer
admits it in the target's state; a `data_absent` proposal settles by
`start_early` when confirmed and by `cancel`, or `abandon` for a required
task, when rejected. The engine withdraws a proposal whose basis no longer
gives the move or whose target ended. A hold opens only on a person's
`underway` or `suspended` task, with the outcome verb its cause gives, and
ends by `acknowledge_hold` from the owner or a party with the right to
reassign, by `hold_until`, or by release when the performer ends the task
first. Each step returns the `STRUCTURE_EVENT` of its kind, and
`ferrotask_store::moves` writes the record and its history records in the
caller's transaction. At load, `confirmation = none` on a move derived from
patient data is refused unless the deployment allows it, and a deployment
refuses it by default.

A callback and a confirmed proposal are not engine moves, so the list does
not hold them. The other rules of the list (no commit on a performer's
behalf, no claim or assignment but by a deployment's rule, no condition
evaluated that was not type-checked at load, no clinical value in the
history) are kept where those acts happen (sections 7.7, 9.4 and 8).

**Callbacks.** A callback is matched to its task execution by
`correlation_id` alone, and its outcome moves the task as the table gives:
`completed` by `finish`, `suspended` by `suspend`, `failed` and `rejected`
by `fail`, `in_progress` by `resume` from `suspended`. `accepted`, and
`in_progress` on an `underway` task, change no state and are recorded as a
`DISPATCH_EVENT`. Any other outcome in the task's state is refused: the
engine never chains two rows to reach a state (section 7.6).

**Retry.** A terminal task execution never leaves its state. `retry` of a
task execution in `cancelled`, `abandoned` or `failed` whose enclosing group
execution is open creates a new execution of the same item in `planned`,
with the next execution number and `retry_of` naming the old one, and the
group re-reads its state with the new execution in place of the old. A
completed task, a group, and an execution in an ended group are not retried.

**Entered in error.** `mark_in_error`, or `mark_execution_in_error` for a
whole work plan execution, keeps the record and its history. The marked
execution counts as no outcome, and when the item is required and its group
is open, the engine creates a new execution of the item in `planned`, as for
a retry. Entries the task committed stay as they are; correcting them is an
EHR operation (section 9.4). The cascade of `mark_execution_in_error` is the
calling performer's act, and each of its events names that performer.

**Ending an execution.** `cancel_execution`, `abandon_execution` and
`replace_execution` end the execution at once (the draft's "Ending an
execution"). Under every one of them the engine cancels each task nobody
started, each dispatch task that waits for a callback (sending its target a
cancellation) and each started decision task, whose evaluation's outputs it
binds nowhere. A sub-plan task takes its started plan's status. A person's
started task is held, with the outcome `abandon` under `abandon_execution`
and `cancel` otherwise. The table's engine move is `ExecutionEnded`, which
only cancels.

**A started plan's outcome.** A sub-plan or hand-off task takes the terminal
status of the plan execution it started: `completed`, `cancelled`,
`abandoned` and `failed` by the verb of the same name, and
`entered_in_error` by a new execution of the task in `planned`.

### 7.4 Groups, choices and aggregate state

The plan tree is the PROC 2.0.0 draft's: a `TASK_GROUP` with `ordering`
`sequential` or `parallel` and `join` `all`, `any` or `count`, a
`CHOICE_GROUP` of `CHOICE_BRANCH`es, and the tasks of section 7.6. A group's
state is no lifecycle state of its own: it follows from its members by
"Aggregate state", and a group moves by `mark_in_error` only (section 7.3).
`ferrotask_engine::group` holds the rules as pure functions over the
generated classes of `openehr_proc::draft::proc_2_0`; the executor applies
what they return through the lifecycle table.

**Shape.** `Inv_sequential_join` and `Inv_join_count` are checked when a
group is read: a sequential group joins `all`, and `join_count` is present
exactly with `join = count`, between one and the member count.

**Aggregate state.** The rules read each member's state, whether its item is
required (`PLAN_ITEM.required`), how far it has got (not enabled, enabled,
or started, which counts a member completed in one step) and the history
sequence of its end. A member in `entered_in_error` counts as if it did not
exist. A member succeeds when it ends `completed` or `cancelled`, or ends in
any state when it is not required; a required member that ends `abandoned`
or `failed` fails.

| Group | While open | Ends |
|---|---|---|
| sequential | `planned` until a member is enabled; before any member starts, `available` while its current member is and `planned` otherwise; once one started, `underway`, or `suspended` while every member that is offered or started is suspended | at its first required failure, in that member's state, closing the rest; otherwise `completed` once every member has ended |
| parallel | `planned` while no member is enabled, `available` while one is offered and none started, `suspended` while every member that is offered or started is suspended, `underway` otherwise | `join = all`: once every member has ended, `completed`, or the state of the first required member that failed. `any` or `count`: `completed` once enough members completed, closing the open ones; when too few can still complete, the state of the end that made the join unreachable, `cancelled` when that end was a cancellation |
| choice | `planned` while it waits for a condition, a value or an event; `available` while it waits for a performer's `choose_branch` | the state its chosen branch's body ends in; `cancelled` with no branch chosen |

Three cells are FerroTASK's reading where the draft names no state, each
marked in the code: a sequential group before any member started; "every
open member is suspended", which counts only the members offered or started,
since a member not yet reached is open and never suspended; and a join a
cancellation made unreachable. The members a group's end closes are
cancelled when they have not started; a person's started member gets a
`HOLD` of cause `join`, and a dispatch waiting for its callback is ended at
once ("Interruption of underway work", section 7.5).

**Choosing a branch.** The engine chooses by `choice_kind`. For `condition`,
the first branch whose condition is true is chosen, unless a condition
before it is unknown, in which case the choice waits; when none is true and
every one is false or absent-driven, the default branch is chosen, or no
branch when there is none. The four-way classification of a condition
(true, false, absent-driven, unknown) is the draft's ("The expression
profile"). For `value`, a present selector chooses by the branches'
`value_constraint`s the same way, an absent or absent-driven one takes the
default, and an unknown one waits. For `event`, the branch whose event
occurs first is chosen, and for `performer`, the branch a performer names
through `choose_branch`. A chosen branch's body is the only one reached; the
other bodies get no execution, and an event branch's armed event is
disarmed.

A choice derived from patient data is a `PROPOSAL` of kind `choice` unless
the group's `confirmation` is `none`; a choice on workflow data, and a
performer's choice, take effect at once ("Engine moves, confirmation and the
never-list"). A performer may choose another branch before the chosen
body has started when `override` is `allowed`, or `with_reason` with a
coded reason; `prohibited` refuses it.

**A choice decides once.** The executor records a choice through
`ferrotask_store::scope::choose`: in one transaction it sets the branch on
the group's scope under the scope's row lock and row version, so a second or
concurrent choice is refused, and leaves the unchosen branches' scopes,
which disarms their arms (section 7.5). The history records a
`STRUCTURE_EVENT` of kind `branch_chosen`, or `branch_overridden` with the
reason. FerroTASK's own design for the store mechanics.

**Discretionary items.** A performer adds a `DISCRETIONARY_ITEM` to a
running task group through `add_discretionary_item`. The addition is
admitted while the group is open, when its `applicability` is true or
absent, by a performer holding one of its `authorised_roles` (the group's
performer when none is listed), and fewer than `max_additions` times (once
when absent). The item joins the group after its existing members, and the
history records a `STRUCTURE_EVENT` of kind `discretionary_added` with the
performer as actor.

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
| `APPOINTMENT_EVENT` | the durable timer table, re-armed when the scheduling system moves the appointment |
| `ITEM_EVENT` | the engine's own transition records |
| `NOTIFICATION_EVENT` | the `notify` operation of the API, from a person or system its `from` admits |
| `STATE_TRIGGER` | CDR change detection (section 9.3) through the watch index of data requirements, re-evaluating the condition |

**Start, exit, timeout and repeat.** A reached item becomes available by
"Availability" (`START_SPEC`: its events, its preconditions, where only true
satisfies, and its `related` timing). An `EXIT_SPEC` ends an open item's
scope on any of its events or when its condition becomes true; a
`TIMEOUT_SPEC` bounds how long an item stays open, by its outcome `abandon`,
`fail` or `notify`; a `REPEAT_SPEC` creates each iteration or instance as an
item execution only when the rule reaches it, never in advance, so a 90-day,
four-times-daily task holds one open iteration at a time. `RELATED_TIMING`
sets `earliest_start` and `due_time` from another item's start or end. Each
of these is an engine move under the confirmation rule and the never-list
when it reads patient data (section 7.3).

**Scopes and arms.** Every timer, trigger, watch, callback expectation,
pending proposal, hold and offered work item of an execution is an *arm*,
and each arm belongs to exactly one live scope:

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
each open task in it by the draft's rules:

| Cause | `planned`, `available` | a person's `underway`, `suspended` | a dispatch waiting for its callback |
|---|---|---|---|
| an exit with outcome `cancelled` or `completed` | `cancel` | with `interrupting`, a `HOLD` of cause `exit` and outcome `cancel`; without it, left to finish | ended at once by `cancel`, with a cancellation sent |
| an exit with outcome `abandoned` | `abandon` | as above, with outcome `abandon` | as above |
| a timeout with outcome `abandon` or `fail` | `abandon` or `fail` | a `HOLD` of cause `timeout`, with no `hold_until` | ended at once by its outcome, with a cancellation sent |
| a parallel join or a parallel repeat's `join_count` met | `cancel` | a `HOLD` of cause `join` and outcome `cancel` | ended at once by `cancel`, with a cancellation sent |
| a choice | none: an unchosen branch's body is never reached | none | none |
| the end of an execution (section 7.8) | `cancel` | a `HOLD` of cause `execution_end`, outcome `cancel`, or `abandon` under `abandon_execution` | ended at once by `cancel`, with a cancellation sent |

A `HOLD` offers the task to its owner, or to its performers' worklist, with
the reason, and applies its outcome when the owner calls `acknowledge_hold`
or `hold_until` passes ("Interruption of underway work"). The table rows are
`ferrotask_engine::lifecycle`'s engine moves, and the never-list holds every
one of them (section 7.3).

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

- **`HAND_OFF_TASK`** passes work to another performer: a task plan of the
  same work plan (`target_plan`), offered to the receiving performer, or a
  whole other `WORK_PLAN` definition (`target_definition`), run as its own
  work plan execution whose `part_of` names the hand-off's execution.
- **`EXTERNAL_REQUEST_TASK`** posts a request to another organisation or
  service, carrying out the `INSTRUCTION` its `order` names.
- **`SYSTEM_REQUEST_TASK`** calls an application or service through its
  `SYSTEM_CALL`.
- **`SUB_PLAN_TASK`** has the current performer carry out another task plan
  of the work plan, and **`DECISION_TASK`** has the engine evaluate a CDS
  decision module through its `DECISION_CALL` (section 6). The engine
  commences both at once.

A sub-plan or hand-off task ends in the state of the plan it started, by
the draft's plan status table (section 7.3). `ferrotask_engine::dispatch` (#61)
resolves a dispatch task with its task definition, makes each dispatch
through the deployment's channel, applies its callbacks and ends a task
that waits for one, each step returning the `DISPATCH_EVENT`s it records.

**Callbacks.** Each dispatch carries a correlation id that FerroTASK
generates and no other dispatch shares, a retry's included. A
`CALLBACK_NOTIFICATION` is matched to its task execution by that id alone,
at the callback endpoint, authenticated per system (section 11.1). One whose
id names no open dispatch is refused and recorded nowhere in an execution,
and its outcome moves the task as section 7.3 gives. Entries a callback
reports join the task execution's `reported_entries`, held to one EHR.

**Every external operation is classified.** A configured system declares, in
the `systems` runtime setting, each operation FerroTASK may call on it: its
name, its endpoint, its signature and exactly one action class of section
10.1. `systems` is a security-class setting, so a second administrator
approves each declaration (section 25.11), and an artefact's approval lists
every operation it calls with its class. A `SYSTEM_CALL`'s parameters are
checked at load against the operation's signature, and a call that
disagrees is refused with the element's path. One system is built in:
`cdr.aql` runs a `QUERY_CALL` as a stored query on the CDR, a `query_text`
being registered as a stored query at deployment (#314) and never run as
ad hoc text. FerroTASK's own design.

**When the engine calls unattended.** The engine calls a built-in system on
any trigger, and a configured operation by itself only when it is of class
`logistics` and nothing that fires the call reads patient data (A1, section
10.1). Every other dispatch the engine would make by itself is a
`PROPOSAL` on the worklist with the operation, its arguments and the
decision record that led to it (A2a). The deny-list classes are never called
unattended. An `EXTERNAL_REQUEST_TASK` is a person's dispatch, made inside
that person's own request under their identity. FerroTASK's own design
under owner decision 9.

**An operation missing at dispatch.** An artefact naming an operation or an
endpoint `systems` does not configure is refused at load. When the setting
changes later, every dispatch checks the current snapshot: a missing
operation, or one whose class or signature differs from what the approval
confirmed, refuses the dispatch, holds the task `available` with the
refusal on its worklist item, and logs it. A dispatch or call that cannot be
made moves its task to `failed` by the table's `fail` from `available`.
FerroTASK's own design.

### 7.7 Allocation and the worklist

Claiming and assigning are allocation, not lifecycle: they set or change a
task execution's `owner` and record an `ALLOCATION_EVENT` of kind `claimed`,
`assigned`, `reassigned` or `released` (the draft's "Worklist operations").
A performer claims an `available` task that has no owner; a performer with
the right to assign, or the engine applying a deployment's assignment rule
with source `system`, assigns or reassigns one. Releasing an `available`
task clears its owner; releasing an `underway` or `suspended` one is the
lifecycle's `release` (section 7.3). The engine never claims or assigns a
task to a person by itself (never-list).

`ferrotask_engine::allocation` (#140) holds the four operations, each
changing only the owner, and the state for the release of a started task,
with its `ALLOCATION_EVENT` and the draft's refusals typed.

The worklist is a view over the open task executions across executions and
subjects; it stores nothing of its own. `query_worklist` orders entries by
priority (`stat`, `asap`, `urgent`, `routine`, then any other code and none),
then `due_time`, then `available_time`, then the task execution's uid, so two
queries over the same state return the same order. `bulk_transition` and
`bulk_assign` act on coordination tasks only, all or none.

A performer is identified by the subject of their SMART access token, and a
`PERFORMER_SPEC`'s role is matched against the role claims the deployment
names. FerroTASK's own design: the draft leaves identity to the deployment.

### 7.8 Retry, replacement and the end of an execution

The draft leaves out PROC 1.7.0's resume to an arbitrary location ("What
PROC 1.7.0 had that this draft leaves out"): work is done again through
`retry` of a terminal task execution, and an execution is ended or replaced
through the execution operations.

- **Retry.** A task execution in `cancelled`, `abandoned` or `failed` whose
  enclosing group execution is open is done again as a new execution of the
  same item in `planned`, with the next execution number and `retry_of`
  naming the old one (section 7.3). Work of a terminated plan is done again
  through a new task plan execution, started by a hand-off, a sub-plan or a
  new work plan execution.
- **Ending an execution.** `cancel_execution` and `abandon_execution` end a
  running work plan execution, which takes `cancelled` or `abandoned` with
  each of its open task plan executions, and leaves every open scope. Its
  open tasks end as the draft's "Ending an execution" gives (section 7.5):
  one not started is cancelled, as is a started decision task; a dispatch
  waiting for its callback is cancelled at once with a cancellation sent; a
  sub-plan task follows its plan; a person's started task gets a `HOLD`.
- **A new definition version.** A running execution keeps the definition
  version it was created for to its end. `replace_execution` abandons it and
  creates a new execution for the new version, whose `replaces` names the
  old one, and the history of each names the other. The new execution starts
  from its beginning; the old one's open tasks end as for an interrupting
  exit ("Running executions and new definition versions").
- **Entered in error.** `mark_execution_in_error` moves an execution and
  every open record in it to `entered_in_error` and cancels its timers; the
  cascade is the calling performer's act (section 7.3).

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

**Pending rewrite against the drafts.** The tables still carry the `gdl2` artefact kind and the PROC 1.7.0 instance and task rows; the PROC 2.0.0 execution records (#57), the history model (#505), scopes and arms on those records (#500) and the artefact kind for CDS modules (#493) replace them.

| Table | Holds | Mutability |
|---|---|---|
| `artefact` | kind (`gdl2`, `tp`), declared id and version label, SHA-256 content hash, canonical bytes (at most 1 MiB; a larger upload is refused), uploader, upload time | insert only; the hash is the key |
| `template` | each OPT an artefact compiled against: template id, SHA-256 content hash, bytes | insert only; the hash is the key |
| `compiled_program` | the compiled program of section 6.8, keyed by the artefact hash and its OPT hashes, with the engine version that compiled it | insert only |
| `approval` | artefact hash and the OPT hashes it covers, state (`draft`, `approved`, `retired`), approver, role, time, reason, the customer's risk assessment reference, the action class of every output (section 10.1) | append only; the current state is the latest row |
| `automation_grant` | artefact hash and the set of OPT hashes the grant was approved against, the A2b actions granted, approver, time, reason, risk reference, the controller's GDPR Art 22(2) and Art 9(2) grounds, the suitable-measures reference and the reference to the controller's Art 35 assessment | append only; lapses when the artefact hash or any OPT hash changes, and never revives (section 10.2) |
| `deployment` | which approved artefacts serve which hooks, guideline sets, triggers, timeouts and runtime windows | versioned rows |
| `plan_instance` | instance id (a FerroTASK UUID), artefact hash, the subject key id, the EHR id encrypted under that key with the seal's algorithm (8.5, 26), plan state, materialised plan | optimistic concurrency by row version |
| `task_state` | instance, task path, the instance-level task id (a FerroTASK UUID), lifecycle state, the correlation id of its open dispatch (section 7.6), owner, row version | changed only through the transition table and the allocation operations |
| `scope` | each execution scope of section 7.5: scope id, instance, kind (task execution, branch, group, task plan, work plan), path, execution number, the enclosing scope, the decided branch of a group with XOR logic, live or left with the history sequence of the transaction that left it, row version | a scope is opened live and left once, never reopened; a re-run opens new scopes |
| `proposal` | each `PROPOSAL` of section 7.3: its uid, instance, target, the move it stands for (kind, verb, branch), state, the record as canonical JSON, row version | inserted `pending`, at most one per move of a target; decided or withdrawn once under its row version, never reopened |
| `hold` | each `HOLD` of section 7.3: its uid, instance, task execution, state, `hold_until`, the record as canonical JSON, row version | inserted `open`, at most one per task execution; ended once under its row version, never reopened |
| `timer` | timer id, instance, the scope it is armed in, kind, due instant, the local rule of a clock time (section 25.3), idempotency key, claim, firing record, disarmed mark | section 8.3 |
| `history` | every event: transitions, evaluations, commits, overrides, feedback; ids and HMAC digests only, with every subject identifier pseudonymised (8.5) | insert only for the application role; whole segments deleted only by the retention role (8.5) |
| `history_segment` | the `HISTORY_SEGMENT` records of each work plan execution: the range of sequence numbers, the segment before it, and whether its close ended the execution (8.4) | insert and close once, by the application and privacy roles; deleted by the retention role once its rows are gone (8.5) |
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

**Pending rewrite against the drafts.** The timer kinds named here are PROC 1.7.0's waits; the draft's timers and their scopes (section 7.5) replace them with #500.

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
history, and raises the notices the scope-exit table of section 7.5 gives. The claiming statement selects only timers with no disarmed
mark, so a disarmed timer never fires. Leaving a scope and claiming one of
its timers both write the timer row, so they serialise on its row lock:
either the timer fires first and the leaving transaction finds it fired,
or the scope is left first and the timer is never claimed. An event or a
callback that reaches a disarmed arm is recorded and changes nothing. Ground in prior art: none of the FHIR reasoning engines
schedules anything after `$apply`; TP §8.1.2 asks for exactly this
conversion of plan time to clock time.

### 8.4 The history is the audit trail and the decision record

**Pending rewrite against the drafts.** The history rows still hold PROC 1.7.0 event records and GDL2 evaluations; the draft's history model (#505) and the CDS result shape of the decision record (#488) replace them.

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
signed restore epoch (8.5). The
history holds no clinical value: only ids, references and HMAC digests, with
every subject identifier pseudonymised (8.5).

A work plan execution's chain is the PROC 2.0.0 draft's history ("History
model"): each row is one `EXECUTION_EVENT` of the generated
`openehr_proc::draft::proc_2_0` classes as canonical JSON, the row's
event kind its class name and its sequence number the event's `sequence`,
so the sequence starts at 1 with no gap (rule H2). The engine builds each
event from the move that causes it (`ferrotask_engine::history`, the
lifecycle move through the transition table), and the store fills the
sequence number under the append lock. An event that names an EHR or the
subject (a work plan execution's creation, an item execution's creation
with an `ehr_id`, a `focus` or `entries`, a move with `entries`, a context
change with a `source_entry`) is sealed under the subject's key, so an
erasure shreds exactly those (8.5); every other event is stored in the
clear and names records by id only. The `history_segment` table holds the
draft's `HISTORY_SEGMENT` records: the first opens at sequence 1, each
closes when the next opens at 10,000 events or when the execution's
terminal status event is appended, each names the one before it, and a
closed segment never changes (rule H3). The verify step checks the
segments and each clear event's sequence beside the chain.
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
| application | `ferrotask serve` and `ferrotask keys rotate-lookup` | exactly: `SELECT` and `INSERT` on `artefact`, `template`, `compiled_program`, `approval`, `automation_grant`, `deployment`, `user_mapping`, `setting`, `halt`, `safe_mode`, `history`, `subject_key` and `worklist_priority`; `UPDATE` of the index and lookup key id columns of `subject_key`, for a lookup-key rotation; `SELECT` and `UPDATE` on `journal_head` and `lookup_key`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published mark; `SELECT` and `INSERT` on `journal_refused`; `EXECUTE` on `pg_control_system()` and `journal_entry_superseded()`; `SELECT`, `INSERT` and `UPDATE` on `plan_instance`, `task_state`, `commit_point` and `feed_position`; `SELECT` and `INSERT` on `history_segment`, and `UPDATE` of its `last_seq` and `ends_execution`; `SELECT`, `INSERT`, `UPDATE` and `DELETE` on `timer`, `subscription` and `worklist_item`; `SELECT`, `INSERT` and `DELETE` on `erase_event_pending`; `SELECT` on `history_anchor`, `head_checkpoint` and `restore_epoch`; `INSERT` on `erasure_request`; nothing on `erasure_candidate`; the key-encryption key, the lookup keys, the digest keys of section 8.4, the user-assertion key of section 11.3 and the application journal key; append and read access to the published-head sink, and no delete |
| signer | `ferrotask anchor sign` (a scheduled job), `ferrotask restore-anchor`, `restore-anchor --lost-instances` and `journal resolve-fork` | the anchor signing key, outside the store; `SELECT` on `history` and `history_segment`; `SELECT` on `approval`, `automation_grant`, `deployment`, `halt`, `setting` and `user_mapping`, for the state checkpoint; `SELECT` and `INSERT` on `history_anchor`, `head_checkpoint` and `restore_epoch`; `SELECT` and `INSERT` on `safe_mode`; `SELECT` and `UPDATE` on `journal_head`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published and superseded marks; `SELECT` on `journal_refused`; `EXECUTE` on `pg_control_system()` and `journal_entry_superseded()`; the signer journal key; append and read access to the published-head sink, and no delete; nothing else |
| retention | `ferrotask retention run`, a scheduled job | `SELECT` on `history_anchor` and `setting`, for the periods of section 8.1, and `EXECUTE` on `journal_entry_superseded()`, which tells a setting row a fork record superseded; `SELECT` and `DELETE` on `history` and `history_segment` under the row-level policies below; no key and no `INSERT` on any anchor table |
| privacy | `ferrotask erasure run` (`--ehr <id>` and `--pending`), `erasure reconcile`, `erasure confirm`, `erasure dismiss` and `erasure replay`, run by the customer's privacy role | exactly: `SELECT` on `subject_key`, `plan_instance`, `history` and `setting` (the CDR's URL for `erasure reconcile`); `DELETE` on `subject_key`; `UPDATE` of the state column of `plan_instance`, to abandon instances; `DELETE` on `task_state`, `timer`, `commit_point`, `subscription`, `worklist_item` and `worklist_priority`, each limited by a row-level policy to the instances of the subject being erased; `SELECT`, `INSERT` and `DELETE` on `erasure_request`; `SELECT`, `INSERT` and `UPDATE` of the decision on `erasure_candidate`; `INSERT` on `history`; `SELECT` and `INSERT` on `history_segment`, and `UPDATE` of its `last_seq` and `ends_execution`; `SELECT` on `safe_mode`; `SELECT` and `UPDATE` on `journal_head`; `SELECT` and `INSERT` on `journal_outbox`, and `UPDATE` of its published mark; `SELECT` on `journal_refused`; `EXECUTE` on `pg_control_system()` and `journal_entry_superseded()`; the lookup keys; the key-encryption key, used only by `erasure reconcile`; the privacy journal key; append and read access to the published-head sink, and no delete; and its own CDR client credentials holding only the CDR's existence-check scope |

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
events are all past their retention period. For a work plan execution it
ends where a closed `HISTORY_SEGMENT` ends, and only once the execution has
ended: the PROC 2.0.0 draft's rule 2 deletes a terminated execution's
history as a prefix of whole segments, and the signer's insert policy
holds it to that. The signer writes one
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
`candidate_dismissed`; the audit lane records it once it exists (#82).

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

### 9.2 Data requirements over AQL

A CDS `DATA_REQUIREMENT` (the CDS draft's "Data requirements and the
retrieve", which the Task Planning draft reads for its watches) is checked
once at load and compiled into one AQL query (`ferrotask_engine::retrieve`,
#70). The query is built as an `openehr-query` syntax tree and printed by
that crate's canonical printer with no string joining, and it reads every
candidate entry of the requirement's archetype in one EHR, parameterised by
EHR id. Every path is checked at load against the deployment's operational
templates (#525). The window and the currency are never compiled into the
query, since AQL compares neither by the draft's temporal rules; the engine
applies the window, the currency, the selection, the uncertain-row rule,
the order, the reduction and the cardinality to the rows the CDR returns.
A subsumption test is never compiled into AQL either: the engine tests each
entry after the read (5.4).

A Task Planning `QUERY_CALL` runs only stored queries, registered on the
CDR through `PUT /definition/query/...`: a `query_id` names one a
deployment registered, and a `query_text` is parsed with `openehr-query` at
load and registered as a stored query when the artefact is deployed
(section 7.6, #314). FerroTASK's own design.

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

**Pending rewrite against the drafts.** The commit sources listed here name PROC 1.7.0 tasks and GDL2 outputs; the draft's tasks that commit to an EHR and CDS module outputs replace them with #71.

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
  for GDL2 outputs. `TASK_TRANSITION_EVENT.entries` records the
  committed entries forward (PROC 2.0.0 draft, "History model").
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

**Pending rewrite against the drafts.** Sections 10.1 to 10.4 classify GDL2 outputs and PROC 1.7.0 moves; the CDS 3.0.0 draft's action classes and automation ceiling, the PROC 2.0.0 confirmation rule (#502), decision calls (#507) and the renamed artefact kind (#493) restate them.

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
   the scope-exit table of section 7.5);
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

**Pending rewrite against the drafts.** The routes and the CDS Hooks service still name PROC 1.7.0 verbs and GDL2 guidelines; the REST API (#77), CDS Hooks (#78) and the worklist (#80) restate them against the drafts' service models.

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
| Tasks | the Figure 13 verbs of section 7.3 that a performer may cause, with `If-Match` on the task's row version, a commencement on a branch of an undecided group with XOR logic also checking the group's scope row version; on a closed task only the outcome edges of section 7.5, never a dispatch; the choice of a branch of an undecided group with XOR logic, whose available task is an automatic dispatch the engine holds, or which a patient-data proposal or an `override_type` that allows override leaves to the performer, or which a condition or decision group held after an unknown evaluation leaves to the performer whatever its `override_type` says, since no evaluation result exists to override, with `If-Match` on the group's scope row version and a justification, required where `override_type` is `allowed_with_reason` and the choice overrides a proposed branch or no-match, and optional on a group held after an unknown evaluation (section 7.4, the choice rules); on a patient-data proposal under an `override_type` of `prohibited` or unset, only the confirmation of the proposed branch or no-match, the choice of another refused (section 7.4); release resume hold on a task or group a live resume stops at (section 7.8), with `If-Match` on the task's row version or the group's scope row version, recorded in the history, distinct from `override` so that `override_type` does not apply to it, and refused on any other node, a commenced task a resume holds included; claim and release |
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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

Owner decision 7 (2026-12-09): examples ship for development, testing and
demonstration only, and not for production. Each corpus is vendored verbatim by
a committed `scripts/vendor/<corpus>.sh`, with a `PROVENANCE.md` recording its
source, commit, licence statements and the "not for clinical use" status. The
server binary carries no example; only the testkit loads them.

**Licences of example content (owner decision 14, 2026-12-09; OC6
closed).** The industry standard applies:

- Third-party archetypes and templates keep their upstream licence
  verbatim. openEHR CKM content is CC BY-SA 3.0. An artefact's own
  `description.licence` item is its upstream licence, and a vendor script
  takes only files that carry the statement.
- Content with no stated licence is never committed. Its vendor script
  fetches it at build time into an ignored directory and writes its
  provenance beside it there.
- FerroTASK's own example archetypes, templates, task plans and guidelines
  are CC BY-SA 4.0.
- The code stays BUSL-1.1.

| Corpus | Pin | Licence | Use |
|---|---|---|---|
| `openEHR/specifications-LANG` | `46406fe57c606aba7c0c7a9fd60a31bc7749c175` | CC BY-ND 3.0 (documents), CC BY-SA 3.0 (repository) | the EL text |
| `openEHR/openEHR-antlr4`, `reader_common/src/main/antlr/` | `767ce2137eef5fbf4e74251280244a831c2c874c`, the commit `openehr-lang` 0.12.0 parses (section 3) | Apache-2.0 | not vendored by FerroTASK: the grammar lives in `openehr-lang`, which vendors it, and FerroTASK records only the pin, which moves with `openehr-lang` |
| `openEHR/specifications-ITS-REST` | `24058992d5fa96e8dfbd855d9c133f328387fc09` | CC BY-ND 3.0 (documents' `info.license`), Apache-2.0 (repository `LICENSE`) | the CDR wire, as FerroBRIDGE vendors it |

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
an openEHR publication.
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
`ferrotask-tp`, `ferrotask-engine`, `ferrotask-cds-hooks`
and `ferrotask-operator-api`. The store, the CDR adapter, the binaries and
the testkit are not published. FerroTASK's own design, the family's practice.

| Path | Role | Layer |
|---|---|---|
| `crates/ferrotask-tp` | the PROC 2.0.0 draft's definitions read onto `openehr-proc`'s generated model and held to the draft's definition rules, the loaded set keyed by content hash, and the materialised runtime model (section 4.1) | hand-written over a generated model |
| `crates/ferrotask-engine` | the core with no I/O: the terminology classification of section 5.4, the TP materialiser and executor, the EL type and value environments FerroTASK gives `openehr-lang` and the free-variable walk over its `ast::Expr`, the transition table, the automation policy, decision records as values, and the port traits (CDR, terminology, clock) | hand-written |
| `crates/ferrotask-store` | the PostgreSQL store (18 or 19): migrations, artefacts, approvals, grants, instances, transitions, durable timers, history with its hash chain, commit points | hand-written |
| `crates/ferrotask-cdr` | the CDR port's ITS-REST adapter over `openehr-its` `rest-client`, the AQL compilation of bindings into `openehr-query` trees, composition building through `openehr-sdt`, the change-feed reader and the AQL poller, commit points with reconciliation | hand-written |
| `crates/ferrotask-cds-hooks` | CDS Hooks 2.0.1 discovery, request, response, card and feedback types and the service surface | hand-written |
| `crates/ferrotask-operator-api` | the operator documents as serde types, shared by the server and the console | hand-written |
| `app/ferrotask-server` | the binary `ferrotask`: `serve`, `config check`, `healthcheck`, `artefact check`, `migrate` (the store schema, then the runtime settings of section 25.11), and the separately credentialled jobs of section 8.5: `retention run` (retention role), `anchor sign`, `restore-anchor`, `restore-anchor --lost-instances` and `journal resolve-fork` (signer role), and `erasure run --ehr <id>`, `erasure run --pending`, `erasure reconcile`, `erasure confirm`, `erasure dismiss` and `erasure replay` (privacy role); the REST API, CDS Hooks, the scheduler, the SMART resource server, the audit lane, the terminology port's adapter over `ferrobridge-term`, on the family crates of section 24 | hand-written |
| `app/ferrotask-console` | the operator console of section 12 | hand-written |
| `tools/ferrotask-testkit` | the fixture CDR adapter, the fixture terminology adapter, the corpus runners, the clock sidecars, containers (PostgreSQL 19 or 18 and the reference CDR, each image by digest) behind an end-to-end gate | test support |
| `docs/specs/` | the vendored corpora of section 14, and FerroTASK's own patches beside each (section 14.1) | vendored; patches hand-written |

No FerroTASK crate is generated: the generated TP model comes from
FerroEHR's `openehr-proc` (section 4.1). The engine core
depends on no async runtime, database
client or HTTP crate; a boundary test holds that. The family crates FerroTASK
takes are listed in section 24.

## 16. Verification

**Pending rewrite against the drafts.** Many cases below test PROC 1.7.0 or GDL2 2.0.1 behaviour; the draft conformance cases (#66) and each implementing issue replace them, and the cross-cutting rest moves with #549.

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
- **Scope exits** (section 7.5, the scope-exit table): one test per row, each driving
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
- **Group decisions** (section 7.4, the choice rules): one test per row, each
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
  evaluates through `openehr-lang` 0.12.0 (section 5.1), and no FerroTASK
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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

| Decision | Choice | Ground | Rejected |
|---|---|---|---|
| TP text | PROC Release-1.7.0 at `4b367a8`, quoted RETIRED, development PAUSED | last released text; content equals 1.6.0 and development (2.1) | the development snapshot `6e4559b`; not implementing TP |
| TP licence change | watched by a scheduled watcher over the PROC tags, its licence statements and the consultation topic; no fork now; the `errata` issues answer the text's gaps; after OC8 the pin moves to a republished version, its patches kept, rebased or dropped, in step with FerroEHR | the public record: the openEHR member consultation of 2026-10-26 recommending CC0 for Task Planning, the PAUSED state in the openEHR change process, the CC BY-ND 3.0 licence on the published text, and no outcome published on 2026-12-10 (2.1) | taking a fork now; a modified copy of the text |
| TP and GDL2 models | generated by FerroEHR's `openehr-codegen` from FerroHEALTH-authored, unofficial P_BMM schemas into `openehr-proc` and `openehr-cds`; a diff test against the patched class tables with exceptions citing their `errata` issues | owner decision 2026-12-09; no official BMM in ITS-BMM at `1c678406`; the family generates every openEHR model (4.1) | hand-written models; the archie PROC BMM; an XMI reader |
| RM | the published `openehr-*` crates, RM 1.1.0 | family rule; RM 1.1.0 is released (4.2) | a local RM model |
| TP serialisation | canonical JSON applied to the TP classes | no specification defines one: FerroTASK's own design (4.3) | an invented format |
| TP archetypes and templates | an `openehr-adl` definition library validated against the RM extended by the PROC TP class table, templates compiled to OPT2, and a definition naming a template checked against it | TP §4.5 places definitions in templated archetypes and requires conformance with them; the family reuse rule (4.3, 24.5) | a FerroTASK ADL reader or class table; loading the archetypes without reference-model validation |
| TP conditions | EL parsed into `openehr-lang`'s `ast::Expr`, typed by its `check::check` and evaluated by its `eval::evaluate` over FerroTASK's type and value environments; free variables classified by a walk over the tree; `openehr-lang` 0.12.0 | TP §5.2 names EL; the family reuse rule (5.1, 24) | BEL; an ANTLR runtime; a `ferrotask-el` crate; a FerroTASK tree through `ElBuilder`, which the crate's checker and evaluator cannot read |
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
| Scopes and group decisions | every wait, timer, timeout, subscription, callback expectation, pending proposal, claimable work item and held call belongs to one live scope (a task execution, a branch, a group, a task plan, the work plan), and leaving a scope leaves every scope inside it and disarms their arms in the same transaction, whatever the cause, as the scope-exit table of section 7.5 gives each exit; a task whose scope is left otherwise than by its own end is closed: it keeps its state, takes no engine move and no dispatch, and its performer gets a notice and may record its outcome; a group with XOR logic decided by the first of the actions section 7.4 gives its kind: an `EVENT_GROUP`'s first event, a condition or decision group's evaluation, the performer's choice where `override_type` allows override or on a condition or decision group whose evaluation is unknown, a performer commencing any task of a branch (an overridden one included), or a resume onto a branch, each a proposal when patient data fires it or, for a resume, can steer it, the load classifying such a resume as one; a resume that passes a group deciding nothing; a condition or decision group that matches no branch decided with no branch chosen, its tasks cancelled, a branch chosen against that result only where `override_type` allows override, and one whose evaluation is unknown held undecided for a performer's choice of a branch whatever `override_type` says, bounded by its own `timeout` and the global timeout; a group with no chosen or commenced branch taking the §7.3.1 algorithm's state over all its members, `cancelled` once they are terminal, never `Initial`; a stop at a task or group ending as soon as the node is released or terminal for any cause, the resume passing it in that transaction, and bounded by the global timeout; a group's own `timeout` and the global timeout decide nothing and abandon the first tasks of the undecided group, so the task plan's end leaves it; a cancellation decides nothing and holds its branch; concurrent decisions serialised on the group's scope row, the loser refused before it commences; the unchosen branches cancelled whole and disarmed as part of the decision; no automatic dispatch in an undecided group with XOR logic; every resume leaves the path it departs, on any trigger cancelling the tasks there and the intermediates it passes or traverses that nobody commenced, a group it passes left undecided with its tasks split the same way, a stop at a node it cannot traverse ended by the node's event or by the rule of section 7.8 ("The stop ends with its node"), never by `override`, and cancelling a commenced one only on a human action, holding on it otherwise until it is terminal through its performer or its callback, so no task it passes stays planned; every resume patient data can steer, through its trigger, a traversed condition or a passed wait, of any kind and whatever fires it, a proposal; a `CHOICE_GROUP.timeout` handler naming a state other than abandoned refused at load; and an alternate-path resume onto a cancelled branch enters the group again and takes `retry` at its location; a `wait = False` dispatch's callback and timeout armed in the task plan's scope, a next state of abandoned abandoning the task plan as section 7.5 gives the end of a scope | TP §4.6.3 as #113 patches it, §6.3.2, §6.7, §6.7.1, `CHOICE_GROUP.override_type`, §6.9.5.2, §7.1.3, §7.2.4, §7.3.1, §7.3.2 and §8.1.3; the scopes, the closed task and their invariant, the no-match decision, the hold on an unknown evaluation and the state of a group with no chosen or commenced branch are FerroTASK's own design (7.4, 7.5, 7.8, 8.3; upstream reports 25 and 26) | arms disarmed rule by rule; cancelling the open tasks of a left scope; deciding a group only on a first task; a proposal to cancel unchosen branches; dispatching every branch's first task on arrival; an unknown evaluation defaulted to a branch or to no match; `Initial` shown for a group whose members exist |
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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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
| `openehr-lang` | the EL parser, type checker and evaluator over `ast::Expr` (section 5.1) |
| `openehr-proc` | the generated Task Planning `definition` and `history` model, from FerroHEALTH's PROC BMM (section 4.1, FerroEHR #7361) |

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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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

**Pending rewrite against the drafts.** Parts of this section still name PROC 1.7.0 or GDL2 2.0.1; #549 restates it against the drafts.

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
| `[credentials]` | bootstrap | the service identity's client key and mTLS certificate for the CDR (9.5), the privacy role's own CDR client credentials under `[credentials.privacy_cdr]` (8.5: `issuer` or `token_endpoint`, `client_id`, `assertion_key_file`, `assertion_key_id`, `cdr_trust_roots_file`), and the client credentials of the terminology server and of each external system, as `_file` secrets |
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
