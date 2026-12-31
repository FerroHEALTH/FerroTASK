<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Deploying FerroTASK

FerroTASK runs beside an openEHR CDR it reaches over ITS-REST 1.1.0. This
page covers what the CDR and the authorization server must grant, who may
call the API, and what works against a CDR other than the reference CDR,
FerroEHR. The design behind each point is in
[`architecture.md`](architecture.md) sections 9 and 11;
`ferrotask config check` repeats the CDR requirements when
`[credentials.service_cdr]` is set. How to deploy the console is in
[The console](#the-console).

## The service identity

FerroTASK learns what changed on the CDR from the reference CDR's change
feed, an extension of that CDR, where the deployment has one. Set
`[credentials.service_cdr]` and the `cdr` runtime setting's
`change_feed_reader`. On the reference CDR, the service identity's `AGENT`
needs a `read_change_feed` grant naming that reader, which `ferroehr
party-binding grant --issuer <issuer> --client-id <client> --operation
read_change_feed --element reader=<reader>` writes; `[authz.grants] allowed` must admit
`read_change_feed`, the identity's token asks for the scope
`__ferroehr.outbox`, and with `[authz.rbac]` on it needs the CDR's admin
role. The CDR's `[record.change_feed] retention` must be at least
FerroTASK's backup horizon plus a week; the default `42d` covers the
default 35 days.

Each CDR identity is two family tables: `oauth`, `ferrohealth-smart`'s
client credentials table, and `tls`, the family's outbound TLS table. The
service identity authenticates by `private_key_jwt` with an ML-DSA-65 key
(`oauth.private_key_file`; a classical key stops `config check` and the
start, and no client secret or scope is taken), verifies the CDR against
`tls.trust_roots_file` over TLS 1.3, and over mutual TLS takes a
certificate-bound token (RFC 8705) when `tls.client_identity_file` names
its certificate chain and key. On a CDR with an assurance minimum, list it in the
CDR's `[[authz.strong_clients]]` with its issuer, client id,
`authentication = "private_key_jwt"` and, under mutual TLS,
`certificate_bound = true`. Without that entry every background read answers
`401`: the change lane applies nothing, backs off, reads on from its own
position, and the health document's `cdr_assurance` indicator names
`cdr_assurance_refused` with the status and the request id.

Background work (the change lane, and timer-driven and `STATE_TRIGGER`
evaluations) reads only under the service identity, never under a person's
token, and its reads are held to every EHDS Art 8 restriction on the EHR:
the CDR must bind a system caller by every restriction in force, whoever it
names, as the reference CDR does and declares with
`ferroehr-restriction-binds-system` in its SMART discovery document. A CDR
that exempts service clients from restrictions cannot run FerroTASK's
background work within Art 8.

The identity asks for the least it needs: each background call takes a token
with the scopes of that call alone. Register these for the client at the
authorization server:

| The call | The scope it asks for |
|---|---|
| Read the change feed, where the deployment sets one | `__ferroehr.outbox` |
| Register the query of a data requirement, or one that asks for lifecycle states | `system/aql-<name>.cr` |
| Run it | `system/aql-<name>.s`, with `system/composition-<template>.r` for each template below |
| Read a version of a composition | `system/composition-<template>.r` for each template below |
| Fetch an operational template, as the replay of a restore does | `system/template-<template>.r` |
| Find the EHR of a person a plan names as a task's focus | `system/composition-*.r` |
| Commit an engine's entry | `system/aql-<name>.crs` for the commit key's query, `system/composition-*.c`, and `system/composition-<template>.r` for each template it writes |
| Poll for changes with AQL, and read after a restore the commits the store lost | `system/aql-<name>.crs`, with `system/composition-<template>.r` for each watched template and each template committed |

The templates are those of the current deployments, of the artefacts of
executions that have not ended, and of held commit points. A requirement
that names no template therefore reads, in the background, the
compositions of these templates only. Each `<name>` is one FerroTASK
derives in the namespace `eu.ferrotask`, so you cannot list them ahead. An
authorization server that matches openEHR id patterns takes
`system/aql-eu.ferrotask::*.crs` for every one. FerroSMART 0.28.0 matches a
resource by its whole name or by `*` alone, so there the client needs
`system/*.crs`. That is wide: whoever holds the client's key can
ask for a token that reads, creates and searches everything the CDR admits
this client to. FerroTASK's own tokens carry the scope of their call alone.
The narrower registration needs FerroSMART to match the patterns
(FerroHEALTH/FerroSMART#1555).

`system/composition-*.r` is what the reference CDR asks of a client that finds
an EHR by its subject, and only a plan with such a focus needs it.

Every engine commit runs under the service identity too. Its token asks for
create on every template, `system/composition-*.c`, since the engine commits a
contribution, which the reference CDR admits only so. On the reference CDR it
needs two grants beside the change feed's, each admitted by `[authz.grants] allowed`:

- `commit_composition`, with the origin `relay` and a `facility` for each
  facility its plans commit for, since the CDR admits a system client's
  commit only under such a grant;
- `query_system_wide`, since the CDR counts a system client's `system/aql-*`
  scopes only under it, and FerroTASK registers and runs stored queries
  alone: the AQL poll, each data requirement's query and the commit key's
  lookup.

The CDR names the identity's `AGENT` as the committer of each engine
commit.

A2b, unattended clinical writes, runs only against a CDR that declares
`ferroehr-restriction-binds-system` in its SMART discovery document,
`{rest_root}/.well-known/smart-configuration`. The server starts without
waiting on the CDR, with A2b suspended; the service identity reads the
declaration at once and every `capability_interval_seconds`, and while it is
unread or missing every A2b action becomes an A2a proposal and the health
document's `cdr_declaration` indicator says why. Turning `unattended_clinical`
on is refused against a CDR that answered without the declaration.

### A person's call to the CDR

A call made for a person reaches the CDR under a token exchanged for that
person (RFC 8693) at the CDR's authorization server. Set
`[credentials.onward]`, `ferrohealth-smart`'s onward table naming that
server and the CDR's audience; FerroTASK authenticates to it as the
`[credentials.service_cdr]` client with `private_key_jwt`. The scope it asks
for is the `cdr` runtime setting's `scope_ceiling`, so each person whose call
reaches the CDR holds every scope it names: FerroSMART refuses the exchange of
one who does not, and the call answers `502` and names the ceiling. Where the
ceiling leaves out a scope a call needs, the CDR refuses that call alone, and
the `502` names the scope. Nothing is written then. The start and all
background work use the service identity and go on.

The ceiling FerroTASK needs is `user/composition-*.cr`, `user/template-*.r` and
`user/aql-*.crs`: it reads and commits compositions, reads the templates a plan
or a module names, and registers and runs its queries. FerroSMART gives an
exchanged token these only from 0.28.0 on, and only under an entry
`[[ferrosmart.token_exchange.onward]]` of its configuration:

```toml
[[ferrosmart.token_exchange.onward]]
client_id = "ferrotask"
resource = "https://cdr.example.org/openehr/v1"
scopes = ["user/composition-*.cr", "user/template-*.r", "user/aql-*.crs"]
roles = ["clinician"]
roles_left_out = ["operator", "administrator"]
```

Give the same three scopes to the client `ferrotask`, to each role in `roles`
and to the application the person signs in with. `roles` also names every role
that restricts a person at the CDR, and `roles_left_out` every other role
FerroSMART has.

With FerroSMART up to 0.27.1 the ceiling is `user/composition-*.r` and
`user/aql-*.s`, and any wider one is refused. Under it a person cannot finish a
task that writes an entry, load a plan or a module that names a template, or
deploy one that reads data.

The exchange happens when a request first reaches the CDR, at most once per request, so a route
that never reaches the CDR (the settings, their change requests, the halts
and the operator reads) answers without one. At first start the `cdr`
setting names no ceiling: a signed-in administrator reads and changes the
settings to set it, and until then every person's call to the CDR answers
`502` with `P-CDR` and reads nothing. A caller's token must come from that
authorization server, or a route that reaches the CDR answers `403`; a
refused exchange answers `502` with the authorization server's status in
`upstream_status`, and is never retried under the service identity.

Where the CDR has no feed, or no reader is set, FerroTASK polls with AQL
over `commit_audit/time_committed` through one stored query it registers,
named in `eu.ferrotask` by the SHA-256 of its text. The service identity's token then asks for
`system/aql-<name>.crs` for it and
`system/composition-<template>.r` for each template the deployments
watch, never `composition-*`, so register those templates on the client
at the authorization server.

A subscriber's events go to the `https` endpoint its subscription names.
Set `[credentials.outbound] trust_roots_file` to the PEM bundle of the roots
those endpoints' certificates chain to; without it `POST /subscription`
answers `503` and no event is delivered. A delivery that is not answered
`2xx` is tried again, waiting twice as long each time up to ten minutes.

## The first settings

A new server knows the administrator's role, which `[auth]
administrator_claim` names, and nothing else: no operator, no clinical
approver and no CDR. Changing either is a security change, which one
administrator proposes and another approves (`docs/architecture.md` section
25.11). So give the administrator's role to two people at your identity
provider before you start. No setting lets one person do both.

Each change takes two requests under `/ferrotask/rest/openehr/v1`, each with
the person's own token and the `ETag` of the read before it in `If-Match`:

1. The first administrator reads `GET /setting/roles` and sends
   `POST /change_request`:

   ```json
   {"group": "roles", "value": {"operator": "operator", "clinical_approver": "clinical_approver"}}
   ```

   The values are the roles your authorization server writes into a token.
2. The second reads the change request the `Location` names and sends
   `{"state": "approved"}` to its `/decision`.

Then the same for the group `cdr`, with its `base_url`, `scope_ceiling` and,
on the reference CDR, `change_feed_reader`. A role counts from the next
request after its approval. The quickstart's `demo` service runs exactly
these requests, in `compose.yaml` under `demo-sh`.

## External systems

FerroTASK dispatches a system task, and its cancellation, to the endpoint
the `systems` runtime setting gives its operation or organisation. The
engine dispatches a `logistics` operation that no patient data starts or
fills by itself, under the service identity, once the task is
`available`; a dispatch whose arguments read patient data waits for a
person's confirmation as a `dispatch` proposal; an operation of another
class waits for a person to start it from the worklist (`needs_person`);
and a refused one, such as an operation the setting does not declare as
the approval confirmed it, shows its code in the task's `dispatch_refusal`
until the setting changes. An external request is posted
when its performer commences it (or completes a non-blocking one), so its
organisation needs a `[[credentials.systems]]` entry as a system does. A
system's completing callback may carry `outputs`, its declared outputs by
name, which the call's `output_map` binds. A
dispatch is a `POST` of a `DISPATCH_REQUEST` with `correlation_id`,
`callback` (the callback route under `[auth] public_url`),
`task_execution`, and `service`, `operation` and `arguments` (the
evaluated `input_map`, by input name) for a system call or `request_kind`
for an external request; its cancellation is a `POST` of a
`DISPATCH_CANCELLATION` naming the `correlation_id` to the same endpoint.
A `2xx` answer delivers either. A cancellation a timeout, an exit or the
end of an execution records is owed on its dispatch in the same
transaction. Give each
one a `[[credentials.systems]]` entry: `service` (the name a
`SYSTEM_CALL.service` gives) or `organisation = { namespace, id }`, and an
`endpoint` table with the system's origin `url`, its `tls`, its
`credentials` (an OAuth 2.0 client credentials grant under `oauth`) and its
`retry`; the token endpoint is verified against the same `tls`. An
operation endpoint outside that origin is refused. Each dispatch
names its callback route under `[auth] public_url`, so set it. A
cancellation that does not reach its system is tried again, waiting twice as
long each time up to ten minutes, and the last failure stays on the
dispatch.

```toml
[[credentials.systems]]
service = "https://lab.example/orders"

[credentials.systems.endpoint]
url = "https://lab.example"

[credentials.systems.endpoint.tls]
trust_roots_file = "/etc/ferrotask/lab-roots.pem"

[credentials.systems.endpoint.credentials.oauth]
token_endpoint = "https://auth.lab.example/token"
client_id = "ferrotask"
client_auth = "private_key_jwt"
private_key_file = "/run/secrets/lab-client.pem"
```

## Who may call the API

The REST API under `{base}/ferrotask/rest/openehr/v1` is a SMART App Launch 2.2.0 resource
server. Every request carries an access token of an authorization server
that `[auth]` names, one `[auth.issuer.<name>]` table each, with the audience
`[auth] public_url` unless the table names its own. The token must verify
with ML-DSA-44, ML-DSA-65 or ML-DSA-87: `post_quantum_only` is on unless you
set it to `false`, for an authorization server that cannot sign ML-DSA, and
then the classical algorithms are admitted beside ML-DSA. A request without
a valid token gets `401` with the bearer challenge, a token without the
route's scope or role `403`, and a token whose issuer's key set cannot be
read `503`, each in ITS-REST's error body with its `openehr_proc` or
`openehr_cds` code. With no issuer configured, every API
route answers `401`, while the health routes stay open.

Each route needs a SMART on openEHR scope, `<compartment>/<family>-<id>.<permissions>`
(the `smart_app_launch` draft of openEHR ITS-REST, Scopes), with the
families the PROC 2.0.0 and CDS 3.0.0 drafts' chapters "REST binding (ITS)"
add: `plan-`, `execution-` and `task-` over a work plan's `DEFINITION_ID`,
`module-` and `evaluation-` over a `MODULE_ID`, and `admin-` over a
governance area. The id is a pattern as for templates, so
`user/task-org.example::*.u` moves the tasks of the `org.example`
definitions. A route checks the resource its path names at the guard, and
the record it touches, or the definition its body names, once the handler
has read it. A `patient/` scope counts only for a token of the issuer
`[credentials.onward]` exchanges at the CDR, and then only on a record of
its `ehrId`, never on one without an EHR; a bare `system/execution-*` or
`system/task-*` counts only for a client the `systems` runtime setting
names. Register the scopes on each client at the authorization server. A
route no row names is refused. The table gives the `user/` scope that grants
each route for every resource:

| Method | Route | Scope | Resource | Who, beside the scope |
|---|---|---|---|---|
| `OPTIONS` | `/` | `no token` | none: the ITS-REST conformance manifest holds no data of any person | anyone, with no token |
| `POST` | `/definition` | `user/plan-*.c` | the record: `plan-` for a work plan or task definition, `module-` for a decision module | any caller the scope admits |
| `GET` | `/definition` | `user/plan-*.s` | the record: `plan-` for a work plan or task definition, `module-` for a decision module | any caller the scope admits |
| `GET` | `/definition/{definition_id}` | `user/plan-*.r` | the record: `plan-` for a work plan or task definition, `module-` for a decision module | any caller the scope admits |
| `GET` | `/definition/{definition_id}/approval` | `user/plan-*.r` | the record: `plan-` for a work plan or task definition, `module-` for a decision module | any caller the scope admits |
| `POST` | `/definition/{definition_id}/approval` | `user/plan-*.u` | the record: `plan-` for a work plan or task definition, `module-` for a decision module | any caller the scope admits |
| `GET` | `/definition/{definition_id}/approval/{row}` | `user/plan-*.r` | the record: `plan-` for a work plan or task definition, `module-` for a decision module | any caller the scope admits |
| `POST` | `/definition/{definition_id}/retirement` | `user/plan-*.d` | the record: `plan-` for a work plan or task definition, `module-` for a decision module | any caller the scope admits |
| `PUT` | `/definition/{definition_id}/lifecycle_state` | `user/plan-*.u` | the record: `plan-` for a work plan or task definition, `module-` for a decision module | any caller the scope admits |
| `GET` | `/definition/{definition_id}/test_report` | `user/module-*.r` | the record or body | any caller the scope admits |
| `POST` | `/test_report` | `user/module-*.c` | the record or body | any caller the scope admits |
| `POST` | `/deployment` | `user/plan-*.u` | the record: `plan-` for a work plan, `module-` for a decision module | any caller the scope admits |
| `GET` | `/deployment/{deployment_id}` | `user/plan-*.r` | the record: `plan-` for a work plan, `module-` for a decision module | any caller the scope admits |
| `PUT` | `/deployment/{deployment_id}` | `user/plan-*.u` | the record: `plan-` for a work plan, `module-` for a decision module | any caller the scope admits |
| `DELETE` | `/deployment/{deployment_id}` | `user/plan-*.d` | the record: `plan-` for a work plan, `module-` for a decision module | any caller the scope admits |
| `GET` | `/deployment/{deployment_id}/history` | `user/plan-*.r` | the record: `plan-` for a work plan, `module-` for a decision module | any caller the scope admits |
| `POST` | `/work_plan_execution` | `user/execution-*.c` | the record or body | any caller the scope admits |
| `GET` | `/work_plan_execution/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `POST` | `/work_plan_execution/{uid}/status` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `GET` | `/work_plan_execution/{uid}/history` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `GET` | `/work_plan_execution/{uid}/history/{sequence}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `GET` | `/task_execution/{uid}` | `user/task-*.r` | the record or body | any caller the scope admits |
| `POST` | `/task_execution/{uid}/transition` | `user/task-*.u` | the record or body | any caller the scope admits |
| `PUT` | `/work_plan_execution/{uid}` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `POST` | `/work_plan_execution/{uid}/notification` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `GET` | `/work_plan_execution` | `user/execution-*.s` | every resource | any caller the scope admits |
| `GET` | `/task_plan_execution/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `GET` | `/group_execution/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `POST` | `/group_execution/{uid}/discretionary_item` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `POST` | `/group_execution/{uid}/branch_choice` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `GET` | `/proposal/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `POST` | `/proposal/{uid}/decision` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `POST` | `/change_set` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `GET` | `/change_set/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `POST` | `/task_execution/{uid}/allocation` | `user/task-*.u` | the record or body | any caller the scope admits |
| `POST` | `/task_execution` | `user/task-*.c` | the record or body | any caller the scope admits |
| `PATCH` | `/task_execution/{uid}` | `user/task-*.u` | the record or body | any caller the scope admits |
| `GET` | `/hold/{uid}` | `user/task-*.r` | the record or body | any caller the scope admits |
| `POST` | `/hold/{uid}/acknowledgement` | `user/task-*.u` | the record or body | any caller the scope admits |
| `GET` | `/worklist` | `user/task-*.s` | every resource | any caller the scope admits |
| `POST` | `/worklist` | `user/task-*.s` | every resource | any caller the scope admits |
| `POST` | `/callback_notification` | `user/task-*.u` | every resource | any caller the scope admits |
| `GET` | `/decision_record/{uid}` | `user/evaluation-*.r` | the record or body | any caller the scope admits |
| `POST` | `/evaluation` | `user/evaluation-*.c` | the record or body | any caller the scope admits |
| `GET` | `/evaluation/{uid}` | `user/evaluation-*.r` | the record or body | any caller the scope admits |
| `POST` | `/decision_record/{uid}/feedback` | `user/evaluation-*.c` | the record or body | any caller the scope admits |
| `GET` | `/deployment` | `user/evaluation-*.s` | every resource | any caller the scope admits |
| `GET` | `/unattended_act` | `user/evaluation-*.r` | the record or body | any caller the scope admits |
| `GET` | `/unattended_act/{uid}` | `user/evaluation-*.r` | the record or body | any caller the scope admits |
| `POST` | `/unattended_act/{uid}/contest` | `user/evaluation-*.u` | the record or body | the privacy officer |
| `POST` | `/unattended_act/{uid}/contest/{cid}/review` | `user/evaluation-*.u` | the record or body | the reviewing role |
| `GET` | `/setting` | `user/admin-setting.s` | the area `setting` | an administrator, a clinical approver or the privacy officer |
| `GET` | `/setting/{group}` | `user/admin-setting.r` | the area `setting` | an administrator, a clinical approver or the privacy officer |
| `POST` | `/change_request` | `user/admin-change_request.c` | the area `change_request` | an administrator, a clinical approver or the privacy officer; for the group `user_mapping` an administrator |
| `GET` | `/change_request` | `user/admin-change_request.s` | the area `change_request` | an administrator, a clinical approver or the privacy officer |
| `GET` | `/change_request/{id}` | `user/admin-change_request.r` | the area `change_request` | an administrator, a clinical approver or the privacy officer |
| `POST` | `/change_request/{id}/decision` | `user/admin-change_request.u` | the area `change_request` | an administrator, a clinical approver or the privacy officer |
| `DELETE` | `/change_request/{id}` | `user/admin-change_request.d` | the area `change_request` | an administrator, a clinical approver or the privacy officer |
| `GET` | `/halt` | `user/admin-halt.s` | the area `halt` | an administrator or a clinical approver |
| `POST` | `/halt` | `user/admin-halt.c` | the area `halt` | an administrator or a clinical approver |
| `GET` | `/halt/{id}` | `user/admin-halt.r` | the area `halt` | an administrator or a clinical approver |
| `DELETE` | `/halt/{id}` | `user/admin-halt.d` | the area `halt` | an administrator or a clinical approver |
| `POST` | `/held_commit/{commit_id}/decision` | `user/admin-halt.u` | the area `halt` | an administrator or a clinical approver |
| `POST` | `/pending_commit/{commit_id}/retry` | `user/admin-operator.u` | the area `operator` | an operator |
| `POST` | `/subscription` | `user/admin-subscription.c` | the area `subscription` | any caller the scope admits |
| `GET` | `/subscription/{uid}` | `user/admin-subscription.r` | the area `subscription` | any caller the scope admits |
| `DELETE` | `/subscription/{uid}` | `user/admin-subscription.d` | the area `subscription` | any caller the scope admits |

The operator API under `{base}/ferrotask/operator/v1` serves the operator
console (`docs/architecture.md` section 12), and its OpenAPI document is
`app/ferrotask-server/openapi-operator.json`. Each route needs
`admin-operator.r` and the operator role, with the operator's own token. Its
answers carry no patient identifier, clinical value, context value or CDR
error body. The execution counts, the deployments, the work queues with the
scheduler's state, the acceptance and override counts per decision module
and the operator actions of the signed journal show no instance and write
no access record. Every
view of an instance writes an access record naming the operator,
the patient summary category and each EHR it showed, at the CDR the `cdr`
runtime setting names, with FerroTASK at `[auth] public_url` as the origin.
Without `[auth] public_url`, or when the record cannot be stored, the view
answers `503` and shows nothing. `/commit_point` lists the commit points
in `commit pending` and `held` with the CDR status, the typed refusal class
and the request id of each one's last attempt, never an error body. The
settings (the `automation` group holds the deployment switch), halts, the
release or discard of a held commit point, the retry now of a commit
pending one, change requests and artefacts with their approvals, grants
and load reports stay at their one address in the REST API above, under
their own scopes and roles.

| Method | Route | Scope | Resource | Who, beside the scope |
|---|---|---|---|---|
| `GET` | `/work_plan_execution` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/work_plan_execution/{uid}` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/work_plan_execution/{uid}/history` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/execution_count` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/daily_count` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/deployment` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/queue` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/commit_point` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/acceptance_rate` | `user/admin-operator.r` | the area `operator` | an operator |
| `GET` | `/operator_action` | `user/admin-operator.r` | the area `operator` | an operator |

The roles come from the token's `roles`, `groups` or `entitlements` claim
(RFC 9068 §2.2.3.1). `[auth] administrator_claim` names the administrator's
role; the `roles` runtime setting names the clinical approver, the privacy
officer, the operator and the reviewing role, and a change to it applies
from the next request.

A CDS client calls the CDS Hooks service with its own signed JWT (CDS Hooks
2.0.1, Trusting CDS Clients). List each trusted client in the `cds_clients`
runtime setting by its `iss`, with its `jku` allow-list or the `jwks_uri` of
the key set it handed over, and set `[auth] public_url`, which every JWT's
`aud` names. A JWT is signed ES384, RS384 or ML-DSA, and each `jti` is
accepted once across every replica.

## Whose signatures the server trusts

A `published` work plan, task definition or decision module loads only when
one of its signatures verifies under a key you trust for its signer's
namespace. List each key in the bootstrap file, one `[[keys.artefact_trust]]`
entry per namespace and key, its `file` an ML-DSA public key as a JSON Web
Key of key type `AKP` (RFC 9964) or one RFC 9980 ML-DSA-65+Ed25519 OpenPGP
certificate, the same file `ferrotask artefact check --trust` reads. A file
that opens with `{` is read as a JSON Web Key, any other as a certificate,
and a classical key or certificate stops the start:

```toml
[[keys.artefact_trust]]
namespace = "org.example.hospital"
file = "/etc/ferrotask/trust/hospital-content.jwk.json"
```

A load the keys do not admit answers `422` with `L-SIGNATURE-SIGNER` (no
trusted key of the signer and key id), `L-SIGNATURE-FORM` (no signature of
its format) or `L-SIGNATURE` (a signature over another digest). The server
holds no publication key: the publisher signs outside it.

## Signing a release candidate

The signer makes a publication key once, on their own machine:

```sh
ferrotask keys publication-key --format openpgp --signer org.example.hospital \
  --secret signer.asc --public signer.cert.asc
```

It writes the secret key, readable by its owner alone, and the public file
the operator lists in `[[keys.artefact_trust]]`, refuses a file that exists,
and prints the key id. `--format openpgp` makes an ML-DSA-65+Ed25519 key
and its certificate; `--format jws` makes an ML-DSA-65 key in PKCS#8 PEM
and its `AKP` JSON Web Key, whose `kid` is the key id `--key-id` names.

The signer runs `ferrotask artefact sign` on their own machine. It reads no
configuration and writes the published artefact to standard output:

```sh
ferrotask artefact sign --format openpgp --key signer.asc \
  --signer org.example.hospital --approver "J. Approver" \
  --digest <the release candidate's digest the console shows> \
  --template stroke_risk.opt ward_round.work_plan.json > published.json
```

- `--format openpgp` takes an ASCII-armored ML-DSA-65+Ed25519 secret key,
  with `--password-file` when it is locked; its certificate is the trusted
  key file. `--format jws` takes an ML-DSA-44, ML-DSA-65 or ML-DSA-87
  private key in PKCS#8 PEM (RFC 9881) and `--key-id`, the `kid` of its
  trusted JSON Web Key.
- `--template` names each OPT the artefact binds, and `--depends` each
  artefact it calls or imports, loaded first; `--trust` trusts a key for a
  published dependency.
- It refuses an input that is not `release_candidate`, whose SHA-256
  canonical digest is not `--digest`, whose approver is an author its
  `description` names, and a decision module with no test case or a
  failing one. A key file that does not read, holds no such key or does
  not unlock is refused, and no error names its content.

The output carries the identifier with no `rc` modifier, the state
`published`, and an `authentication` with the digest of that form, one
signature over its canonical bytes and the approval of that digest. The
tool loads it once under the signing key before it writes it. Upload it in
the console's definitions area or by `POST /definition`; it loads when the
deployment trusts the key for `--signer`.

## The console

The console, `ferrotask-console`, is its own binary and a client of the
server's REST API and operator API only (`docs/architecture.md` section
12). A person signs in at the deployment's authorization server, and the
console calls FerroTASK with that person's access token. It has no identity
of its own at FerroTASK and holds no key of the server's.

**Client registration.** Register the console at the authorization server
as a confidential client of the authorization code flow with PKCE (`S256`)
and OpenID Connect. It authenticates at the token endpoint by
`private_key_jwt` (RFC 7523), registered with its public key, or with its
client secret by `client_secret_basic` (RFC 6749 §2.3.1). Its one redirect URI is the console's own address followed by
`/auth/callback`, as `[oidc] redirect_uri` names it, and its post-logout
redirect URI is the one `[oidc] post_logout_redirect_uri` names, where the
authorization server supports RP-Initiated Logout. The access token it is
issued must carry the server's `[auth] public_url` as its audience, which
is what the server's `[auth.issuer.<name>]` table checks (above).

**Launch.** The console signs in by SMART App Launch 2.2.0 alone, and
`[oidc.launch] audience` names the server's `[auth] public_url`, the `aud`
of every authorization request. A page that needs a session shows
`/sign-in`, whose sign-in starts at `/login`, the standalone launch an
operator bookmarks or a portal links to. An EHR or portal that supports
SMART registers the console's own address followed by `/launch` as its
launch URL and opens it with `iss` and `launch`. The console takes the
launch only when `iss` is `[auth] public_url` and that address's
`.well-known/smart-configuration` names the authorization server the
console is registered at (FerroTASK serves that document, "The discovery
document" below); it answers any other launch with `403`, and one
without `iss` or `launch` with `400`, before any authorization request.
The console asks for the `launch` scope in an EHR launch and keeps none of
the launch context the token answer carries.

**The discovery document.** FerroTASK serves `/.well-known/smart-configuration`
below `[auth] public_url` without a token (SMART App Launch 2.2.0,
Conformance, "Using Well-Known"; `app/ferrotask-server/openapi-discovery.json`).
Its endpoints are those of the authorization server `[auth]` trusts, read from
that server's metadata when the document is first asked for; it answers `503`
while they cannot be read. Its capabilities are FerroTASK's two scope families,
what the authorization server supports, and `[auth] capabilities`; set
`capabilities = ["launch-ehr"]` where an EHR launches apps against FerroTASK.
`[auth] scopes_supported` lists the scopes it names. With several
`[auth.issuer.<name>]` tables, `[auth] described_issuer` names the one the
document describes, and FerroTASK refuses to start without it. An issuer whose
key set is a `jwks_file` has no metadata to describe, so with no other issuer
the path answers `404` and the start logs a warning.

**Scopes.** `[oidc] scopes` lists `openid` and the scopes below, and the
client's registration admits the same, and `launch` where an EHR launches
the console. The console refuses a `patient/` scope, a `launch/` context
scope and the `launch` scope in `[oidc] scopes`, and shows no patient's
identity (`docs/architecture.md` section 12). Each page needs the scopes and the
role of the routes it calls, from the two tables above:

| Pages | Scopes | Role |
|---|---|---|
| instances, deployments, queues, commit points, acceptance rates and the operator audit | `user/admin-operator.r` | an operator |
| artefacts with their approvals and load reports | `user/plan-*.s` and `user/plan-*.r`, and `user/module-*.s` and `user/module-*.r` for decision modules | any caller the scope admits |
| settings and change requests | `user/admin-setting.s`, `user/admin-setting.r` and `user/admin-change_request.cruds` | an administrator, a clinical approver or the privacy officer |
| halts and held commit points | `user/admin-halt.cruds` | an administrator or a clinical approver |

Narrow the `*` of `plan-` and `module-` to the definitions a person
authors, as the section above describes. At first start only the bootstrap
administrator maps to a role, so the console refuses an operator until two
administrators named the operator role ("The first settings" above).

**Configuration.** The console is a Laravel for Rust app. `APP_KEY`, the
key it seals its cookies with (`base64:` and 32 random bytes), and
`APP_URL`, its own address, are required; `SERVER_HOST` and `SERVER_PORT`
name where it listens. It reads the file `FERROTASK_CONSOLE_CONFIG` names,
then every `FERROTASK_CONSOLE__<SECTION>__<KEY>` variable.
`ferrotask-console config check` validates them and `ferrotask-console`
runs it:

- `[server]`: `trusted_proxies`, the proxies whose `X-Forwarded-For`
  and `X-Forwarded-Proto` headers the console believes, none by default
  ([`https.md`](https.md));
- `[site]`: `organisation`, the name the sidebar shows, `profile_url`, the
  person's profile page at the authorization server, `time_zone` (default
  `UTC`) and `products`, the other FerroHEALTH consoles the site runs;
- `[ferrotask]`: `base_url`, the server's root (default
  `http://127.0.0.1:8080/`), and `timeout` of one call (default 30 s);
- `[oidc]`: `issuer`, `client_id`, the client authentication,
  `redirect_uri`, `post_logout_redirect_uri`, `scopes`, `offline_access`,
  `[oidc.tls]` and `algorithms`, which defaults to ML-DSA. Without `[oidc]`
  the console offers no sign-in. The console authenticates by
  `private_key_jwt` when `private_key_file` and `kid` name its key, which
  SMART App Launch 2.2.0 asks of a confidential client, or by
  `client_secret_file`, never both; with a key, the authorization server's
  metadata must list `private_key_jwt` and an algorithm the key signs with,
  or the console does not start. `[oidc.launch]` takes `audience` alone,
  which is required; the console sets the trusted `iss` to it;
- `[session]`: the sign-in session lifetimes. Sessions live in the console's
  memory, so run one replica, and a restart signs everyone out.
  `secure_cookie` may be off only for a plain-HTTP console on loopback.

**Image.** Each release publishes `ghcr.io/ferrohealth/ferrotask-console`
for `linux/amd64` and `linux/arm64` on distroless static, with the
provenance and SBOM attestations of the server's image
([`release.md`](release.md)). It holds the binary with its page bundle and
views under `/app`, runs as uid 65532, listens on `0.0.0.0:3000` and
probes itself with `ferrotask-console healthcheck` (`GET /up`); set
`APP_KEY` and `APP_URL`, and its configuration as
`FERROTASK_CONSOLE__<SECTION>__<KEY>` variables. The
quickstart `compose.yaml` runs it beside the server under the `family`
profile (`docker compose --profile family up --wait`), at
`http://localhost:3000`, beside FerroSMART 0.28.0 at
`https://localhost:8081` as the authorization server of the console, the
server and FerroEHR, the CDR. FerroSMART's own console, at
`http://localhost:8085`, draws the pages a person decides on, such as the
confirmation of a logout. The console is registered there as the
confidential client above, with the scopes above, and the server as the
client `ferrotask` of its service identity and token exchange. A person
signs in at Keycloak, FerroSMART's upstream login at
`http://localhost:8180`, as the invented user `operator`, whose realm roles
FerroSMART lets be granted the console's scopes. The quickstart's second
invented administrator, `approver`, approves what `operator` proposes, and its
`demo` service takes both through the first settings and an invented work
plan. A third invented person, `nurse`, is the one whom FerroSMART lets read and
write a patient's record, and the `setup` service makes `operator` and `nurse`
known to FerroEHR and grants the server its rights there (the header of
`compose.yaml`). [`https.md`](https.md) puts a proxy that ends TLS in front.

## What each piece of the server runs on

By the owner's direction of 2026-12-12, the server takes every piece of
infrastructure a family crate covers from that crate. Where a crate lacks
what FerroTASK needs, the gap is an issue on the crate's repository and the
FerroTASK piece waits for its release.

| Piece | Where it comes from |
|---|---|
| HTTP stack: request id, panic catch, request timeout, body limit, overload bound, compression, API security headers, request log | `ferrohealth-server` `stack::app` |
| Listener, TLS 1.3 with X25519MLKEM768 first, bounded drain, `serve`, `config check`, `healthcheck`, run path | `ferrohealth-server` `serve`, `tls`, `cli`, `run` |
| Configuration tree and `_file` secrets | `ferrohealth-config`, `ferrohealth-secret` |
| Health registry, lifecycle and health routes | `ferrohealth-health`, `ferrohealth-server` `health` |
| Console, request log by route template, OTLP export | `ferrohealth-telemetry`, `ferrohealth-server` `telemetry` |
| RFC 9457 problem details of the REST API and the CDS Service | `ferrohealth-server` `problem` (`docs/architecture.md` section 11.1), with the request id as each problem's `instance` |
| SMART resource server, CDS Hooks client JWT, client assertion, onward exchange | `ferrohealth-smart` |
| CDR client identities: OAuth client credentials and outbound TLS | `ferrohealth-smart` `config::credentials::OauthSection`, `ferrohealth-config` `tls::TlsClientSection` read by `ferrohealth-server` `tls_client::TlsClient` |
| Audit record repository endpoint | `ferrohealth-smart` `config::endpoint::EndpointSection`, `ehds-logging`, `ihe-atna` |
| FerroPULSE usage report | `ferrohealth-usage-report` |
| OpenPGP signatures of the journal and the anchors | `ferrohealth-openpgp-pq` |
| Per-client evaluation concurrency (`docs/architecture.md` section 25.6) | `ferrohealth-server` `caller_concurrency`, with the bounds FerroTASK's `limits` reads from the `limits` setting |
| Journal sink object store TLS | `[journal.sink.tls]`, `ferrohealth-config` `tls::TlsClientSection` built by `ferrohealth-smart` `config::ServerTls` over the family provider, with revocation clearance |
| Perf gate against the previous release (`docs/architecture.md` section 16) | `ferrohealth-perf gate` over `perf/plan.toml` and `scripts/perf/arm.sh`, on the release lane and on dispatch |

No CORS layer is mounted: no browser calls the API across origins.

## CDR compatibility

FerroTASK speaks ITS-REST 1.1.0 to its CDR. CI runs every end-to-end suite
against the reference CDR, FerroEHR. A second lane,
`.github/workflows/e2e-ehrbase.yml`, runs the same ITS-REST suites against
EHRbase at its newest release: 2.40.0 today, on the preconfigured
PostgreSQL its README names, pinned by digest in
[`VERSIONS.md`](VERSIONS.md) and moved by Dependabot when EHRbase
publishes a release. That lane is informational and gates no merge.

FerroTASK runs against EHRbase only once EHRbase resolves the deviations
below. Each is an upstream report on this tracker, and each test that meets
one runs under an expected-failure marker naming the report, which fails as
"now passes" once EHRbase resolves it.

- [#655](https://github.com/FerroHEALTH/FerroTASK/issues/655): a stored query's `ResultSet.name` carries the version, outside the `QueryName` format `[{namespace}::]{query-name}` (ITS-REST 1.1.0 Query API, `ResultSet`), so no stored query answer reads: no data requirement reads and no commit key is looked up.
- [#656](https://github.com/FerroHEALTH/FerroTASK/issues/656): a contribution whose `audit` is the `UPDATE_AUDIT` clients are asked to send is refused `400` (ITS-REST 1.1.0 EHR API, `contribution_create`), so no engine result is committed.
- [#657](https://github.com/FerroHEALTH/FerroTASK/issues/657): an `EHR` answer has no `ehr_access` (ITS-REST 1.1.0 EHR API, `Ehr`; RM 1.1.0 `EHR.ehr_access` 1..1), so no subject resolves to its EHR.
- [#654](https://github.com/FerroHEALTH/FerroTASK/issues/654): `v/commit_audit/time_committed/value` on a `VERSION` is refused in `WHERE` and `ORDER BY` (ITS-REST 1.1.0 Query API; AQL 1.1.0 sections 3.13.3 and 3.13.5), so the AQL change poll does not run.
- [#1501](https://github.com/FerroHEALTH/FerroTASK/issues/1501): a version of a versioned composition the EHR does not hold answers `500` (ITS-REST 1.1.0 EHR API, `versioned_composition_version_get_by_id`, `404`), so an unknown entry reads as a CDR that does not answer.
- [#1502](https://github.com/FerroHEALTH/FerroTASK/issues/1502): a stored query with `VERSION v[ALL_VERSIONS]` is stored and then refused `400` when it runs (AQL 1.1.0, `versionPredicate`), so no data requirement reads, the AQL change poll does not run, and no engine commit is written: each one stays in `commit pending`, since the commit key is looked up in every version first.
- [#1506](https://github.com/FerroHEALTH/FerroTASK/issues/1506): an incomplete version that lacks a mandatory attribute is refused `400` (RM 1.1.0 Common IM, 6.3.1), so a form saved half way does not reach the CDR.
- [#1511](https://github.com/FerroHEALTH/FerroTASK/issues/1511): a composition whose `openehr-version` header states an incomplete version is stored as a complete one (ITS-REST 1.1.0 Overview, "openehr-version and openehr-audit-details"; RM 1.1.0 Common IM, 6.3.1), so a draft reads as finished.
- [#651](https://github.com/FerroHEALTH/FerroTASK/issues/651): an operational template without a `description` is refused (ITS-REST 1.1.0 Definition API; BASE 1.2.0 `AUTHORED_RESOURCE.description` 0..1).
- [#652](https://github.com/FerroHEALTH/FerroTASK/issues/652): a subject namespace with a `.` or `=` is refused (ITS-REST 1.1.0 EHR API, `ehr_create`; BASE 1.2.0 `OBJECT_REF.namespace`).
- [#653](https://github.com/FerroHEALTH/FerroTASK/issues/653): concurrent first `POST /ehr` calls for distinct subjects answer `409` (ITS-REST 1.1.0 EHR API, `409_EHR`).

What works against EHRbase 2.40.0 today: uploading and fetching an ADL 1.4
operational template that has a description, compiling a data requirement
against the template the CDR serves, creating an EHR, and committing a
composition in canonical JSON and reading it back at its version with its
RM release unchanged.

What degrades by design on any CDR without the reference CDR's extensions:
there is no change feed, so the change lane polls with AQL; there is no
`ferroehr-restriction-binds-system` declaration, so A2b stays suspended and
the health document's `cdr_declaration` indicator says why; and there is no
EHR existence check, so `ferrotask erasure reconcile` reports that the CDR
has none and raises no candidate.

EHDS Art 8: EHRbase's documentation, its
[Security page](https://docs.ehrbase.org/docs/EHRbase/Explore/Security) and
the "Authentication Types" section of its
[README at v2.40.0](https://github.com/ehrbase/ehrbase/blob/v2.40.0/README.md),
describes authentication (none, HTTP Basic or OAuth 2.0) and a role per API
group (openEHR, admin, management). It names no per-EHR access restriction
and is silent on whether a system or service client is bound by one.
EHRbase therefore declares no binding of a system caller, FerroTASK's
background reads on it cannot be held to Art 8, and A2b stays suspended
against it.
